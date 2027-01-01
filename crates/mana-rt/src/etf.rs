//! The external term format. A pid is valid only in the program that encoded it.
//! A reference of another program keeps its identity. A fun with an environment
//! has no encoding: the program cannot find its code by name.

use std::collections::HashMap;
use std::sync::LazyLock;

use super::*;

// Names from the "External Term Format" chapter of the ERTS manual.
const VERSION_MAGIC: u8 = 131;
const NEW_FLOAT_EXT: u8 = 70;
const NEW_PID_EXT: u8 = 88;
const NEWER_REFERENCE_EXT: u8 = 90;
const SMALL_INTEGER_EXT: u8 = 97;
const INTEGER_EXT: u8 = 98;
const ATOM_EXT: u8 = 100;
const SMALL_TUPLE_EXT: u8 = 104;
const LARGE_TUPLE_EXT: u8 = 105;
const NIL_EXT: u8 = 106;
const STRING_EXT: u8 = 107;
const LIST_EXT: u8 = 108;
const BINARY_EXT: u8 = 109;
const SMALL_BIG_EXT: u8 = 110;
const LARGE_BIG_EXT: u8 = 111;
const EXPORT_EXT: u8 = 113;
const SMALL_ATOM_EXT: u8 = 115;
const MAP_EXT: u8 = 116;
const ATOM_UTF8_EXT: u8 = 118;
const SMALL_ATOM_UTF8_EXT: u8 = 119;

/// The creation of a node without distribution.
const CREATION: u32 = 0;

/// The terms that the encoder still has to write.
enum Rest {
    Term(u64),
    /// The rest of a list. The tail that ends it is a term.
    List(u64),
    Words(*const u64, usize),
    /// The words of the keys, the number of pairs, and the next pair.
    Pairs(*const u64, usize, usize),
}

fn encode_atom(t: u64, out: &mut Vec<u8>) {
    let b = atom_bytes(t);
    if b.len() <= 255 {
        out.push(SMALL_ATOM_UTF8_EXT);
        out.push(b.len() as u8);
    } else {
        out.push(ATOM_UTF8_EXT);
        out.extend_from_slice(&(b.len() as u16).to_be_bytes());
    }
    out.extend_from_slice(b);
}

/// The error is the local fun that has no encoding.
///
/// BEAM writes a large map in the order of its slots, downwards. `sorted` is the
/// option `deterministic`: the order of the keys.
pub(crate) fn etf_encode(
    ctx: &ProcCtx,
    t: u64,
    sorted: bool,
    out: &mut Vec<u8>,
) -> Result<(), u64> {
    let mut rest = vec![Rest::Term(t)];
    while let Some(next) = rest.pop() {
        let t = match next {
            Rest::Term(t) => t,
            Rest::List(cell) if cell & TAG_MASK == TAG_CONS => {
                let p = (cell & !TAG_MASK) as *const u64;
                rest.push(Rest::List(unsafe { *p.add(1) }));
                unsafe { *p }
            }
            Rest::List(tail) => tail,
            Rest::Words(_, 0) => continue,
            Rest::Words(p, n) => {
                rest.push(Rest::Words(unsafe { p.add(1) }, n - 1));
                unsafe { *p }
            }
            Rest::Pairs(_, n, i) if i == n => continue,
            Rest::Pairs(p, n, i) => {
                rest.push(Rest::Pairs(p, n, i + 1));
                rest.push(Rest::Term(unsafe { *p.add(n + i) }));
                unsafe { *p.add(i) }
            }
        };
        match MapRef::of(t) {
            Some(map @ MapRef::Tree(_)) => encode_tree(map, sorted, out, &mut rest),
            _ => encode_one(ctx, t, out, &mut rest)?,
        }
    }
    Ok(())
}

fn encode_tree(map: MapRef, sorted: bool, out: &mut Vec<u8>, rest: &mut Vec<Rest>) {
    out.push(MAP_EXT);
    out.extend_from_slice(&(map.size() as u32).to_be_bytes());
    // The last one that goes to `rest` is the first one in the output.
    let mut pairs: Vec<_> = map.entries(SlotOrder::Up).collect();
    if sorted {
        pairs.sort_unstable_by(|a, b| map_key_cmp(b.0, a.0));
    }
    rest.extend((pairs.iter()).flat_map(|&(k, v)| [Rest::Term(v), Rest::Term(k)]));
}

/// Writes `t` without the terms in it, which go to `rest`. `t` is no large map.
fn encode_one(ctx: &ProcCtx, t: u64, out: &mut Vec<u8>, rest: &mut Vec<Rest>) -> Result<(), u64> {
    match t & TAG_MASK {
        TAG_SMALL => {
            let v = t as i64 >> 3;
            if (0..=255).contains(&v) {
                out.push(SMALL_INTEGER_EXT);
                out.push(v as u8);
            } else if (i32::MIN as i64..=i32::MAX as i64).contains(&v) {
                out.push(INTEGER_EXT);
                out.extend_from_slice(&(v as i32).to_be_bytes());
            } else {
                let (sign, mag) = if v < 0 {
                    (1u8, (-(v as i128)) as u64)
                } else {
                    (0, v as u64)
                };
                let bytes = mag.to_le_bytes();
                let n = bytes.iter().rposition(|&b| b != 0).map_or(1, |i| i + 1);
                out.push(SMALL_BIG_EXT);
                out.push(n as u8);
                out.push(sign);
                out.extend_from_slice(&bytes[..n]);
            }
        }
        TAG_ATOM => encode_atom(t, out),
        _ if t == NIL => out.push(NIL_EXT),
        TAG_CONS => {
            // A proper byte list of length ≤ 65535 encodes as STRING_EXT, as on
            // the BEAM.
            let mut bytes: Vec<u8> = Vec::new();
            let mut cur = t;
            let mut is_string = true;
            let mut len = 0usize;
            while cur & TAG_MASK == TAG_CONS {
                let p = (cur & !TAG_MASK) as *const u64;
                let h = unsafe { *p };
                len += 1;
                if is_string && h & TAG_MASK == TAG_SMALL && (0..=255).contains(&(h as i64 >> 3)) {
                    bytes.push((h as i64 >> 3) as u8);
                } else {
                    is_string = false;
                }
                cur = unsafe { *p.add(1) };
            }
            if is_string && cur == NIL && len <= 65535 {
                out.push(STRING_EXT);
                out.extend_from_slice(&(len as u16).to_be_bytes());
                out.extend_from_slice(&bytes);
                return Ok(());
            }
            out.push(LIST_EXT);
            out.extend_from_slice(&(len as u32).to_be_bytes());
            rest.push(Rest::List(t));
        }
        TAG_BOXED if t != 0 => unsafe {
            let p = t as *const u64;
            match *p & 0xff {
                KIND_TUPLE => {
                    let n = (*p >> 8) as usize;
                    if n <= 255 {
                        out.push(SMALL_TUPLE_EXT);
                        out.push(n as u8);
                    } else {
                        out.push(LARGE_TUPLE_EXT);
                        out.extend_from_slice(&(n as u32).to_be_bytes());
                    }
                    rest.push(Rest::Words(p.add(1), n));
                }
                KIND_MAP => {
                    let n = (*p >> 8) as usize;
                    out.push(MAP_EXT);
                    out.extend_from_slice(&(n as u32).to_be_bytes());
                    rest.push(Rest::Pairs(p.add(1), n, 0));
                }
                KIND_FLOAT => {
                    out.push(NEW_FLOAT_EXT);
                    let bits = *p.add(1);
                    out.extend_from_slice(&bits.to_be_bytes());
                }
                KIND_BIGNUM => {
                    let (neg, mag) = bignum_parts(t).unwrap();
                    let bytes = bigint::mag_to_bytes_le(mag);
                    if bytes.len() <= 255 {
                        out.push(SMALL_BIG_EXT);
                        out.push(bytes.len() as u8);
                    } else {
                        out.push(LARGE_BIG_EXT);
                        out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                    }
                    out.push(neg as u8);
                    out.extend_from_slice(&bytes);
                }
                KIND_BIN | KIND_SUBBIN => {
                    let bytes = bin_bytes(ctx, t);
                    out.push(BINARY_EXT);
                    out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                    out.extend_from_slice(bytes);
                }
                KIND_FUN => {
                    let (module, name) = external_fun(t).ok_or(t)?;
                    out.push(EXPORT_EXT);
                    encode_atom(module, out);
                    encode_atom(name, out);
                    out.push(SMALL_INTEGER_EXT);
                    out.push((*p >> 8) as u8);
                }
                kind => unreachable!("heap object of kind {kind}"),
            }
        },
        _ => {
            let (id, high) = ((t >> 4) as u32, (t >> 36) as u32);
            if t & 0xF == PID_TAG4 {
                out.push(NEW_PID_EXT);
                encode_atom(node_name(), out);
                for word in [id, high, CREATION] {
                    out.extend_from_slice(&word.to_be_bytes());
                }
            } else {
                let (creation, words) = reference_words(t);
                out.push(NEWER_REFERENCE_EXT);
                out.extend_from_slice(&(words.len() as u16).to_be_bytes());
                encode_atom(node_name(), out);
                for word in [creation].iter().chain(&words) {
                    out.extend_from_slice(&word.to_be_bytes());
                }
            }
        }
    }
    Ok(())
}

pub(crate) struct EtfDec<'a> {
    pub(crate) buf: &'a [u8],
    pub(crate) pos: usize,
}

impl<'a> EtfDec<'a> {
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], ()> {
        if self.pos + n > self.buf.len() {
            return Err(());
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }
    pub(crate) fn u8(&mut self) -> Result<u8, ()> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn u16(&mut self) -> Result<u16, ()> {
        Ok(u16::from_be_bytes(self.take(2)?.try_into().unwrap()))
    }
    pub(crate) fn u32(&mut self) -> Result<u32, ()> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }
}

/// A term whose items are not complete. They are the last terms of the roots.
struct Open {
    kind: u8,
    first: usize,
    items: usize,
}

impl Open {
    /// `None` for a term without other terms in it. An empty list has a tail.
    fn read(d: &mut EtfDec, first: usize) -> Result<Option<Open>, ()> {
        let kind = d.u8()?;
        let items = match kind {
            LIST_EXT => d.u32()? as usize + 1,
            SMALL_TUPLE_EXT => d.u8()? as usize,
            LARGE_TUPLE_EXT => d.u32()? as usize,
            MAP_EXT => d.u32()? as usize * 2,
            _ => {
                d.pos -= 1;
                return Ok(None);
            }
        };
        Ok(Some(Open { kind, first, items }))
    }

    /// Takes the items out of the roots.
    fn close(&self, roots: &mut Roots) -> u64 {
        let (first, n) = (self.first, self.items);
        if self.kind == LIST_EXT {
            let list = first + n - 1;
            for i in (first..list).rev() {
                let cell = roots.cons(i, list);
                roots.set(list, cell);
            }
            let out = roots.get(list);
            roots.truncate(first);
            return out;
        }
        let p = alloc_nursery(roots.ctx, 1 + n);
        let is_map = self.kind == MAP_EXT;
        unsafe {
            if is_map {
                let pairs = n / 2;
                *p = ((pairs as u64) << 8) | KIND_MAP;
                for i in 0..pairs {
                    *p.add(1 + i) = roots.get(first + 2 * i);
                    *p.add(1 + pairs + i) = roots.get(first + 2 * i + 1);
                }
            } else {
                *p = ((n as u64) << 8) | KIND_TUPLE;
                for i in 0..n {
                    *p.add(1 + i) = roots.get(first + i);
                }
            }
        }
        roots.truncate(first);
        if is_map {
            mana_rt_map_norm(roots.ctx, p as u64)
        } else {
            p as u64
        }
    }
}

/// The input decides how deep the term is, so the stack of the process must not.
pub(crate) fn etf_decode(ctx: &mut ProcCtx, d: &mut EtfDec, safe: bool) -> Result<u64, ()> {
    let mut roots = Roots::new(ctx);
    let mut open: Vec<Open> = Vec::new();
    loop {
        match Open::read(d, roots.len())? {
            Some(term) => open.push(term),
            None => {
                let term = decode_flat(roots.ctx, d, safe)?;
                roots.push(term);
            }
        }
        while let Some(last) = open.pop_if(|o| roots.len() == o.first + o.items) {
            let term = last.close(&mut roots);
            roots.push(term);
        }
        if open.is_empty() {
            return Ok(roots.get(0));
        }
    }
}

fn decode_atom(d: &mut EtfDec, tag: u8, safe: bool) -> Result<u64, ()> {
    let n = match tag {
        SMALL_ATOM_UTF8_EXT | SMALL_ATOM_EXT => d.u8()? as usize,
        ATOM_UTF8_EXT | ATOM_EXT => d.u16()? as usize,
        _ => return Err(()),
    };
    let name = d.take(n)?;
    let name: String = if matches!(tag, ATOM_UTF8_EXT | SMALL_ATOM_UTF8_EXT) {
        std::str::from_utf8(name).map_err(|_| ())?.to_owned()
    } else {
        name.iter().map(|&b| b as char).collect()
    };
    if name.chars().count() > ATOM_MAX_CHARS || safe && !atom_exists(name.as_bytes()) {
        return Err(());
    }
    Ok(atom_intern(name.as_bytes()))
}

/// A term without other terms in it.
fn decode_flat(ctx: &mut ProcCtx, d: &mut EtfDec, safe: bool) -> Result<u64, ()> {
    let tag = d.u8()?;
    match tag {
        SMALL_INTEGER_EXT => Ok(((d.u8()? as i64) << 3) as u64 | TAG_SMALL),
        INTEGER_EXT => {
            let v = i32::from_be_bytes(d.take(4)?.try_into().unwrap()) as i64;
            Ok(((v << 3) as u64) | TAG_SMALL)
        }
        SMALL_BIG_EXT | LARGE_BIG_EXT => {
            let n = if tag == SMALL_BIG_EXT {
                d.u8()? as usize
            } else {
                u32::from_be_bytes(d.take(4)?.try_into().unwrap()) as usize
            };
            let sign = d.u8()?;
            let mag_bytes = d.take(n)?.to_vec();
            let mag = bigint::mag_from_bytes_le(&mag_bytes);
            Ok(make_int_mag(ctx, sign != 0 && !mag.is_empty(), &mag))
        }
        ATOM_UTF8_EXT | SMALL_ATOM_UTF8_EXT | ATOM_EXT | SMALL_ATOM_EXT => {
            decode_atom(d, tag, safe)
        }
        NIL_EXT => Ok(NIL),
        STRING_EXT => {
            let n = d.u16()? as usize;
            let bytes = d.take(n)?.to_vec();
            Ok(bytes_to_byte_list(ctx, &bytes))
        }
        NEW_FLOAT_EXT => {
            let bits = u64::from_be_bytes(d.take(8)?.try_into().unwrap());
            let f = f64::from_bits(bits);
            if !f.is_finite() {
                return Err(());
            }
            Ok(box_float(ctx, f))
        }
        BINARY_EXT => {
            let n = d.u32()? as usize;
            let bytes = d.take(n)?.to_vec();
            Ok(bytes_to_new_bin(ctx, &bytes))
        }
        NEW_PID_EXT => {
            local_node(d)?;
            let (id, high) = (d.u32()?, d.u32()?);
            if d.u32()? != CREATION || high >> 28 != 0 {
                return Err(());
            }
            Ok(((high as u64) << 36) | ((id as u64) << 4) | PID_TAG4)
        }
        NEWER_REFERENCE_EXT => {
            let words = d.u16()? as usize;
            local_node(d)?;
            let creation = d.u32()?;
            if !(1..=5).contains(&words) {
                return Err(());
            }
            let words = (0..words).map(|_| d.u32()).collect::<Result<_, _>>()?;
            reference(creation, words)
        }
        EXPORT_EXT => {
            let mut atom = || {
                let tag = d.u8()?;
                decode_atom(d, tag, safe)
            };
            let (module, name) = (atom()?, atom()?);
            let arity = match d.u8()? {
                SMALL_INTEGER_EXT => d.u8()? as u32,
                INTEGER_EXT => d.u32()?,
                _ => return Err(()),
            };
            let arity = ((arity as u64) << 3) | TAG_SMALL;
            if arity >> 3 > MAX_ARITY as u64
                || safe && !exports().contains_key(&(module, name, arity >> 3))
            {
                return Err(());
            }
            Ok(mana_rt_make_fun(ctx, module, name, arity))
        }
        _ => Err(()),
    }
}

/// There is no distribution, so a pid of another node has no meaning here.
fn local_node(d: &mut EtfDec) -> Result<(), ()> {
    let tag = d.u8()?;
    if decode_atom(d, tag, false)? == node_name() {
        Ok(())
    } else {
        Err(())
    }
}

/// BEAM rejects a reference with more bits than this in the first word.
const FIRST_WORD_BITS: u32 = 18;

/// A reference with this bit is one that this program cannot hold in a word. The
/// rest is its place in `FOREIGN_REFS`.
const FOREIGN_REF: u64 = 1 << 62;

type Reference = (u32, Vec<u32>);

/// Like an atom, an entry stays for the life of the program.
static FOREIGN_REFS: LazyLock<Mutex<(Vec<Reference>, HashMap<Reference, usize>)>> =
    LazyLock::new(Default::default);

/// The creation and the words of a reference in the external format.
pub(crate) fn reference_words(t: u64) -> Reference {
    let id = t >> 4;
    if t & FOREIGN_REF != 0 && t & ARRAY_REF == 0 {
        return FOREIGN_REFS.lock().0[(id & u32::MAX as u64) as usize].clone();
    }
    let first = id as u32 & ((1 << FIRST_WORD_BITS) - 1);
    let rest = id >> FIRST_WORD_BITS;
    let run = if t & ARRAY_REF != 0 { *RUN } else { 0 };
    let third = (rest >> 32) as u32 | (run << THIRD_WORD_BITS);
    (CREATION, vec![first, rest as u32, third])
}

/// The bits of the third word that a reference of this program uses.
const THIRD_WORD_BITS: u32 = 60 - 32 - FIRST_WORD_BITS;

/// The rest of the third word of an array of atomics. The arrays have the same
/// numbers in each run, and a reference from an earlier run must not name one.
static RUN: LazyLock<u32> = LazyLock::new(|| {
    let mut bytes = [0; 4];
    getrandom::getrandom(&mut bytes).expect("the system has random bytes");
    (u32::from_ne_bytes(bytes) >> THIRD_WORD_BITS).max(1)
});

fn reference(creation: u32, words: Vec<u32>) -> Result<u64, ()> {
    if words[0] >> FIRST_WORD_BITS != 0 {
        return Err(());
    }
    if let (CREATION, &[first, second, third]) = (creation, &words[..]) {
        let run = third >> THIRD_WORD_BITS;
        let third = third & ((1 << THIRD_WORD_BITS) - 1);
        let rest = ((third as u64) << 32) | second as u64;
        let t = (rest << (FIRST_WORD_BITS + 4)) | ((first as u64) << 4) | REF_TAG4;
        let ours = match t & ARRAY_REF {
            0 => run == 0 && t & FOREIGN_REF == 0,
            _ => run == *RUN,
        };
        if ours {
            return Ok(t);
        }
    }
    let mut refs = FOREIGN_REFS.lock();
    let (list, places) = &mut *refs;
    let key = (creation, words);
    let place = *places.entry(key).or_insert_with_key(|key| {
        list.push(key.clone());
        list.len() - 1
    });
    let place = u32::try_from(place).map_err(|_| ())?;
    Ok(FOREIGN_REF | ((place as u64) << 4) | REF_TAG4)
}

#[no_mangle]
pub extern "C" fn mana_rt_term_to_binary(ctx: *mut ProcCtx, t: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let sorted = (list_elems(opts).iter().flatten())
        .any(|&o| o & TAG_MASK == TAG_ATOM && atom_bytes(o) == b"deterministic");
    let mut out = vec![VERSION_MAGIC];
    if let Err(fun) = etf_encode(ctx, t, sorted, &mut out) {
        return raise_pair(ctx, atom_intern(b"unsupported_local_fun"), fun);
    }
    bytes_to_new_bin(ctx, &out)
}

/// BEAM puts each large binary in an element of its own.
#[no_mangle]
pub extern "C" fn mana_rt_term_to_iovec(ctx: *mut ProcCtx, t: u64) -> u64 {
    let bin = mana_rt_term_to_binary(ctx, t, NIL);
    if bin == EXC_SENTINEL {
        return bin;
    }
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let list = roots.push(NIL);
    roots.prepend(list, bin);
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_external_size(ctx: *mut ProcCtx, t: u64, _opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut out = vec![VERSION_MAGIC];
    if etf_encode(ctx, t, false, &mut out).is_err() {
        return raise_badarg(ctx);
    }
    ((out.len() as u64) << 3) | TAG_SMALL
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_to_term(ctx: *mut ProcCtx, bin: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((bp, blen)) = bin_parts(bin) else {
        return raise_badarg(ctx);
    };
    let bytes: Vec<u8> = unsafe { std::slice::from_raw_parts(bp, blen) }.to_vec();
    let mut safe = false;
    let mut used = false;
    let mut cur = opts;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let o = unsafe { *p };
        if o & TAG_MASK == TAG_ATOM {
            match atom_bytes(o) {
                b"safe" => safe = true,
                b"used" => used = true,
                _ => {}
            }
        }
        cur = unsafe { *p.add(1) };
    }
    if bytes.first() != Some(&VERSION_MAGIC) {
        return raise_badarg(ctx);
    }
    let mut d = EtfDec {
        buf: &bytes,
        pos: 1,
    };
    let r = etf_decode(ctx, &mut d, safe);
    let Ok(term) = r else {
        return raise_badarg(ctx);
    };
    if used {
        let saved = ctx.roots_head;
        let mut fr = [0u64, 1, term];
        fr[0] = saved;
        ctx.roots_head = fr.as_mut_ptr() as u64;
        let t = alloc_nursery(ctx, 3);
        unsafe {
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = fr[2];
            *t.add(2) = ((d.pos as i64) << 3) as u64 | TAG_SMALL;
        }
        ctx.roots_head = saved;
        return t as u64;
    }
    term
}
