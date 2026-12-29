//! `unicode:characters_to_binary/1,2,3` and `characters_to_list/1,2`.

use super::*;
use std::ops::ControlFlow;

#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Latin1,
    Utf8,
    Utf16 { little: bool },
    Utf32 { little: bool },
}

impl Encoding {
    fn parse(t: u64) -> Option<Encoding> {
        let (name, little) = if t & TAG_MASK == TAG_ATOM {
            (t, false)
        } else if t & TAG_MASK == TAG_BOXED && t != 0 {
            let p = t as *const u64;
            let (name, endian) = unsafe {
                if *p != (2 << 8) | KIND_TUPLE {
                    return None;
                }
                (*p.add(1), *p.add(2))
            };
            if (name | endian) & TAG_MASK != TAG_ATOM {
                return None;
            }
            let little = match atom_bytes(endian) {
                b"big" => false,
                b"little" => true,
                _ => return None,
            };
            if !matches!(atom_bytes(name), b"utf16" | b"utf32") {
                return None;
            }
            (name, little)
        } else {
            return None;
        };
        match atom_bytes(name) {
            b"latin1" => Some(Encoding::Latin1),
            b"unicode" | b"utf8" => Some(Encoding::Utf8),
            b"utf16" => Some(Encoding::Utf16 { little }),
            b"utf32" => Some(Encoding::Utf32 { little }),
            _ => None,
        }
    }

    /// The first character of `bytes`, which is not empty, and its length.
    fn first(self, bytes: &[u8]) -> Result<(char, usize), Bad> {
        let unit = |i: usize, little: bool| {
            let pair = bytes.get(i..i + 2).ok_or(Bad::Incomplete)?;
            let pair = [pair[0], pair[1]];
            Ok(if little {
                u16::from_le_bytes(pair)
            } else {
                u16::from_be_bytes(pair)
            })
        };
        match self {
            Encoding::Latin1 => Ok((bytes[0] as char, 1)),
            Encoding::Utf8 => {
                let len = match bytes[0] {
                    0..=0x7f => 1,
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => return Err(Bad::Invalid),
                };
                let char_bytes = &bytes[..len.min(bytes.len())];
                if char_bytes[1..].iter().any(|b| b & 0xc0 != 0x80) {
                    return Err(Bad::Invalid);
                }
                if char_bytes.len() < len {
                    return Err(Bad::Incomplete);
                }
                let text = std::str::from_utf8(char_bytes).map_err(|_| Bad::Invalid)?;
                Ok((text.chars().next().ok_or(Bad::Invalid)?, len))
            }
            Encoding::Utf16 { little } => {
                let high = unit(0, little)?;
                if let Some(c) = char::from_u32(high as u32) {
                    return Ok((c, 2));
                }
                if high >= 0xdc00 {
                    return Err(Bad::Invalid);
                }
                let mut pair = char::decode_utf16([high, unit(2, little)?]);
                match pair.next() {
                    Some(Ok(c)) => Ok((c, 4)),
                    _ => Err(Bad::Invalid),
                }
            }
            Encoding::Utf32 { little } => {
                let word: [u8; 4] = bytes
                    .get(..4)
                    .and_then(|w| w.try_into().ok())
                    .ok_or(Bad::Incomplete)?;
                let c = if little {
                    u32::from_le_bytes(word)
                } else {
                    u32::from_be_bytes(word)
                };
                Ok((char::from_u32(c).ok_or(Bad::Invalid)?, 4))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Bad {
    Invalid,
    Incomplete,
}

enum Output {
    Binary(Encoding, Vec<u8>),
    List(Vec<char>),
}

impl Output {
    /// False if the encoding has no such character.
    fn push(&mut self, c: char) -> bool {
        let (encoding, bytes) = match self {
            Output::List(chars) => {
                chars.push(c);
                return true;
            }
            Output::Binary(encoding, bytes) => (*encoding, bytes),
        };
        match encoding {
            Encoding::Latin1 => match u8::try_from(c) {
                Ok(b) => bytes.push(b),
                Err(_) => return false,
            },
            Encoding::Utf8 => bytes.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
            Encoding::Utf16 { little } => {
                for unit in c.encode_utf16(&mut [0; 2]) {
                    bytes.extend_from_slice(&if little {
                        unit.to_le_bytes()
                    } else {
                        unit.to_be_bytes()
                    });
                }
            }
            Encoding::Utf32 { little } => bytes.extend_from_slice(&if little {
                (c as u32).to_le_bytes()
            } else {
                (c as u32).to_be_bytes()
            }),
        }
        true
    }

    fn into_term(self, ctx: &mut ProcCtx) -> u64 {
        match self {
            Output::Binary(_, bytes) => bytes_to_new_bin(ctx, &bytes),
            Output::List(chars) => {
                let mut roots = Roots::new(ctx);
                let list = roots.push(NIL);
                for &c in chars.iter().rev() {
                    roots.prepend(list, ((c as u64) << 3) | TAG_SMALL);
                }
                roots.get(list)
            }
        }
    }
}

/// The input from the first character that does not convert.
enum Rest {
    /// The bytes at the end of a binary, then the tail of its list.
    Bytes(Vec<u8>, Option<u64>),
    /// Bytes at the end of an earlier binary, then the rest of the input.
    Split(Vec<u8>, u64),
    /// A valid character that the output encoding does not have, then the tail.
    Char(u64, u64),
    /// This term.
    Term(u64),
}

struct Failure {
    rest: Rest,
    /// The tails of the enclosing lists, outermost first.
    tails: Vec<u64>,
}

enum Stop {
    Badarg,
    Failed(Failure),
    Incomplete(Vec<u8>),
}

/// Converts `bytes`, which follow the `split` bytes of an earlier binary.
/// Breaks with the offset in `split` and `bytes` of the first bad character.
fn convert_bytes(
    input: Encoding,
    split: &mut Vec<u8>,
    bytes: &[u8],
    out: &mut Output,
) -> ControlFlow<usize> {
    let joined;
    let mut rest = bytes;
    if !split.is_empty() {
        joined = [split.as_slice(), bytes].concat();
        rest = &joined;
    }
    let len = rest.len();
    if let (Encoding::Utf8, Output::Binary(Encoding::Utf8, text)) = (input, &mut *out) {
        let valid = match std::str::from_utf8(rest) {
            Ok(_) => rest.len(),
            Err(e) => e.valid_up_to(),
        };
        text.extend_from_slice(&rest[..valid]);
        rest = &rest[valid..];
    }
    while !rest.is_empty() {
        match input.first(rest) {
            Ok((c, n)) if out.push(c) => rest = &rest[n..],
            Err(Bad::Incomplete) => break,
            Ok(_) | Err(Bad::Invalid) => return ControlFlow::Break(len - rest.len()),
        }
    }
    *split = rest.to_vec();
    ControlFlow::Continue(())
}

fn convert(ctx: &ProcCtx, data: u64, input: Encoding, out: &mut Output) -> Result<(), Stop> {
    let mut split = Vec::new();
    let mut tails = Vec::new();
    let mut cur = data;
    loop {
        if cur == NIL {
            match tails.pop() {
                Some(tail) => cur = tail,
                None if split.is_empty() => return Ok(()),
                None => return Err(Stop::Incomplete(split)),
            }
            continue;
        }
        let (item, tail) = if cur & TAG_MASK == TAG_CONS {
            let p = (cur & !TAG_MASK) as *const u64;
            unsafe { (*p, Some(*p.add(1))) }
        } else {
            (cur, None)
        };
        let fail = |rest, tails| Err(Stop::Failed(Failure { rest, tails }));
        if bin_parts(item).is_some() {
            let bytes = bin_bytes(ctx, item);
            let before = split.len();
            if let ControlFlow::Break(at) = convert_bytes(input, &mut split, bytes, out) {
                let rest = match at.checked_sub(before) {
                    Some(at) => Rest::Bytes(bytes[at..].to_vec(), tail),
                    None => Rest::Split(split, cur),
                };
                return fail(rest, tails);
            }
            cur = tail.unwrap_or(NIL);
            continue;
        }
        let Some(tail) = tail else {
            return Err(Stop::Badarg);
        };
        if item == NIL || item & TAG_MASK == TAG_CONS {
            tails.push(tail);
            cur = item;
            continue;
        }
        let small = item & TAG_MASK == TAG_SMALL;
        if !small && !is_bignum(item) {
            return Err(Stop::Badarg);
        }
        if !split.is_empty() {
            return fail(Rest::Split(split, cur), tails);
        }
        let c = u32::try_from(item as i64 >> 3)
            .ok()
            .filter(|&c| small && (input != Encoding::Latin1 || c < 256))
            .and_then(char::from_u32);
        match c {
            None => return fail(Rest::Term(cur), tails),
            Some(c) if !out.push(c) => return fail(Rest::Char(item, tail), tails),
            Some(_) => cur = tail,
        }
    }
}

fn is_bignum(t: u64) -> bool {
    t & TAG_MASK == TAG_BOXED && t != 0 && unsafe { *(t as *const u64) } & 0xff == KIND_BIGNUM
}

fn rest_term(ctx: &mut ProcCtx, input: Encoding, failure: Failure) -> u64 {
    let mut roots = Roots::new(ctx);
    let first_tail = roots.len();
    for &tail in &failure.tails {
        roots.push(tail);
    }
    let (bytes, term, tail) = match failure.rest {
        Rest::Bytes(bytes, tail) => (Some((bytes, false)), NIL, tail),
        Rest::Split(bytes, rest) => (Some((bytes, true)), rest, None),
        Rest::Char(c, tail) => (None, c, Some(tail)),
        Rest::Term(rest) => (None, rest, None),
    };
    let is_char = bytes.is_none() && tail.is_some();
    let rest = roots.push(term);
    let tail_at = tail.map(|t| roots.push(t));
    let nil = roots.push(NIL);
    let split = match bytes {
        Some((bytes, split)) => {
            let bin = bytes_to_new_bin(roots.ctx, &bytes);
            let bin = roots.push(bin);
            if !split {
                roots.set(rest, roots.get(bin));
            }
            split.then_some(bin)
        }
        None => None,
    };
    if is_char {
        let list = roots.cons(rest, nil);
        roots.set(rest, list);
    }
    if let Some(tail) = tail_at {
        let list = roots.cons(rest, tail);
        roots.set(rest, list);
    }
    for i in (0..failure.tails.len()).rev() {
        let list = roots.cons(rest, first_tail + i);
        roots.set(rest, list);
    }
    if let Some(bin) = split {
        // BEAM converts UTF-8 in C code, which nests the rest once more.
        if input == Encoding::Utf8 {
            let list = roots.cons(rest, nil);
            roots.set(rest, list);
        }
        let list = roots.cons(bin, rest);
        roots.set(rest, list);
    }
    roots.get(rest)
}

fn characters(ctx: &mut ProcCtx, data: u64, input: Encoding, mut out: Output) -> u64 {
    let stop = match convert(ctx, data, input, &mut out) {
        Ok(()) => return out.into_term(ctx),
        Err(Stop::Badarg) => return raise_badarg(ctx),
        Err(stop) => stop,
    };
    let (tag, rest) = match stop {
        Stop::Failed(failure) => (atom_error(), rest_term(ctx, input, failure)),
        Stop::Incomplete(bytes) => (atom_intern(b"incomplete"), bytes_to_new_bin(ctx, &bytes)),
        Stop::Badarg => unreachable!(),
    };
    let mut roots = Roots::new(ctx);
    let rest = roots.push(rest);
    let encoded = out.into_term(roots.ctx);
    let encoded = roots.push(encoded);
    let p = alloc_nursery(roots.ctx, 4);
    unsafe {
        *p = (3 << 8) | KIND_TUPLE;
        *p.add(1) = tag;
        *p.add(2) = roots.get(encoded);
        *p.add(3) = roots.get(rest);
    }
    p as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_unicode_to_binary(
    ctx: *mut ProcCtx,
    data: u64,
    input: u64,
    output: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (Some(input), Some(output)) = (Encoding::parse(input), Encoding::parse(output)) else {
        return raise_badarg(ctx);
    };
    characters(ctx, data, input, Output::Binary(output, Vec::new()))
}

#[no_mangle]
pub extern "C" fn mana_rt_unicode_to_list(ctx: *mut ProcCtx, data: u64, input: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(input) = Encoding::parse(input) else {
        return raise_badarg(ctx);
    };
    characters(ctx, data, input, Output::List(Vec::new()))
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_is_7bit(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if bin_parts(t).is_none() {
        return raise_badarg(ctx);
    }
    bool_term(bin_bytes(ctx, t).is_ascii())
}
