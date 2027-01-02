//! `erlang:phash2/1,2`, which gives the same value on every BEAM. The files of
//! `dets` depend on it. This is `make_hash2` of the emulator, on top of the hash
//! function of Bob Jenkins.

use std::cell::Cell;

use super::*;

/// The emulator adds a multiple of the golden ratio for each kind of term.
const fn kind_constant(n: u32) -> u32 {
    0x9e37_79b9u32.wrapping_mul(n)
}

fn mix([a, b, c]: &mut [u32; 3]) {
    for [x, y, z] in [[13, 8, 13], [12, 16, 5], [3, 10, 15]] {
        *a = a.wrapping_sub(*b).wrapping_sub(*c) ^ (*c >> x);
        *b = b.wrapping_sub(*c).wrapping_sub(*a) ^ (*a << y);
        *c = c.wrapping_sub(*a).wrapping_sub(*b) ^ (*b >> z);
    }
}

fn step(hash: &mut u32, x: u32, y: u32, kind: u32) {
    let kind = kind_constant(kind);
    let mut state = [kind.wrapping_add(x), kind.wrapping_add(y), *hash];
    mix(&mut state);
    *hash = state[2];
}

fn hash_bytes(bytes: &[u8], start: u32) -> u32 {
    let word = |b: &[u8]| {
        let mut word = [0; 4];
        word[..b.len()].copy_from_slice(b);
        u32::from_le_bytes(word)
    };
    let mut state = [kind_constant(1), kind_constant(1), start];
    let mut add = |x: u32, y: u32, z: u32| {
        for (s, v) in state.iter_mut().zip([x, y, z]) {
            *s = s.wrapping_add(v);
        }
        mix(&mut state);
    };
    let mut blocks = bytes.chunks_exact(12);
    for block in &mut blocks {
        add(word(&block[..4]), word(&block[4..8]), word(&block[8..]));
    }
    let mut last = [0; 12];
    last[..blocks.remainder().len()].copy_from_slice(blocks.remainder());
    // The low byte of the last word holds the length.
    let length = word(&last[8..]) << 8;
    let length = length.wrapping_add(bytes.len() as u32);
    add(word(&last[..4]), word(&last[4..8]), length);
    state[2]
}

/// What is left to hash. The stack is explicit, because a term can be deep.
enum Work {
    Term(u64),
    /// The hash of a pair of a map is complete.
    EndPair,
    /// The map is complete. The two hashes are those around it.
    EndMap {
        hash: u32,
        pairs: u32,
    },
}

fn small_hash(hash: &mut u32, v: i64) {
    if (-(1 << 27)..1 << 27).contains(&v) {
        // The emulator mixes a negative number twice.
        if v < 0 {
            step(hash, -v as u32, 0, 1);
        }
        return step(hash, v as u32, 0, 1);
    }
    let magnitude = v.unsigned_abs();
    let kind = if v < 0 { 10 } else { 11 };
    step(hash, magnitude as u32, (magnitude >> 32) as u32, kind);
}

thread_local! {
    static STACK: Cell<Vec<Work>> = const { Cell::new(Vec::new()) };
}

/// A deep term must not keep its stack for the life of the thread.
const MAX_KEPT_STACK: usize = 1024;

pub(crate) fn phash2_term(t: u64) -> u32 {
    let mut hash = 0;
    // The order of the pairs of a map must not matter.
    let mut pairs = 0;
    let mut work = STACK.take();
    hash_term(t, &mut hash, &mut pairs, &mut work);
    while let Some(next) = work.pop() {
        match next {
            Work::Term(t) => hash_term(t, &mut hash, &mut pairs, &mut work),
            Work::EndPair => {
                pairs ^= hash;
                hash = 0;
            }
            Work::EndMap {
                hash: outer,
                pairs: outer_pairs,
            } => {
                hash = outer;
                step(&mut hash, pairs, 0, 19);
                pairs = outer_pairs;
            }
        }
    }
    if work.capacity() <= MAX_KEPT_STACK {
        STACK.set(work);
    }
    hash
}

fn hash_term(t: u64, hash: &mut u32, pairs: &mut u32, work: &mut Vec<Work>) {
    match t & TAG_MASK {
        TAG_SMALL => small_hash(hash, t as i64 >> 3),
        TAG_ATOM => {
            let atom = atom_hash(atom_bytes(t));
            match *hash {
                0 => *hash = atom,
                _ => step(hash, atom, 0, 3),
            }
        }
        _ if t == NIL => match *hash {
            0 => *hash = 3_468_870_702,
            _ => step(hash, 2, 0, 2),
        },
        TAG_CONS => {
            let byte = |t: u64| small_int(t).and_then(|v| u8::try_from(v).ok());
            let cell = |t: u64| {
                let p = (t & !TAG_MASK) as *const u64;
                unsafe { (*p, *p.add(1)) }
            };
            // Four bytes at a time.
            let mut rest = t;
            let (mut word, mut count) = (0u32, 0);
            while rest & TAG_MASK == TAG_CONS {
                let (head, tail) = cell(rest);
                let Some(b) = byte(head) else {
                    break;
                };
                word = (word << 8) + b as u32;
                count += 1;
                if count == 4 {
                    step(hash, word, 0, 4);
                    (word, count) = (0, 0);
                }
                rest = tail;
            }
            if count > 0 {
                step(hash, word, 0, 4);
            }
            if rest & TAG_MASK == TAG_CONS {
                let (head, tail) = cell(rest);
                work.push(Work::Term(tail));
                work.push(Work::Term(head));
            } else {
                work.push(Work::Term(rest));
            }
        }
        TAG_BOXED if t != 0 => hash_boxed(t, hash, pairs, work),
        _ if t & 0xF == PID_TAG4 => step(hash, (t >> 4) as u32, 0, 5),
        _ => step(hash, etf::reference_words(Term::reference(t)).1[0], 0, 7),
    }
}

fn hash_boxed(t: u64, hash: &mut u32, pairs: &mut u32, work: &mut Vec<Work>) {
    let p = t as *const u64;
    let header = unsafe { *p };
    match header & 0xff {
        KIND_TUPLE => {
            let elems = tuple_elems(t).unwrap_or_default();
            step(hash, elems.len() as u32, 0, 9);
            work.extend(elems.iter().rev().map(|&e| Work::Term(e)));
        }
        KIND_MAP | KIND_MAP_TREE => {
            let map = MapRef::of(t).expect("a map");
            step(hash, map.size() as u32, 0, 16);
            if map.size() == 0 {
                return;
            }
            work.push(Work::EndMap {
                hash: *hash,
                pairs: *pairs,
            });
            (*hash, *pairs) = (0, 0);
            for (key, value) in map.entries(SlotOrder::Up) {
                work.extend([Work::EndPair, Work::Term(value), Work::Term(key)]);
            }
        }
        KIND_FLOAT => {
            let v = f64::from_bits(unsafe { *p.add(1) });
            let bits = if v == 0.0 { 0 } else { v.to_bits() };
            step(hash, (bits >> 32) as u32, bits as u32, 12);
        }
        KIND_BIN | KIND_SUBBIN => {
            *hash = kind_constant(13).wrapping_add(*hash);
            // Nothing here allocates.
            let bytes = unsafe { bin_bytes_unguarded(t) };
            if !bytes.is_empty() {
                *hash = hash_bytes(bytes, *hash);
            }
        }
        KIND_BIGNUM => {
            let (negative, limbs) = bignum_parts(t).expect("a bignum");
            for &limb in limbs {
                let kind = if negative { 10 } else { 11 };
                step(hash, limb as u32, (limb >> 32) as u32, kind);
            }
        }
        _ => match external_fun(t) {
            Some((module, name)) => {
                let arity = (header >> 8) as u32 & 0xff;
                step(hash, arity, atom_hash(atom_bytes(module)), 1);
                step(hash, atom_hash(atom_bytes(name)), 0, 14);
            }
            None => step(hash, header as u32, unsafe { *p.add(1) } as u32, 1),
        },
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_phash2(ctx: *mut ProcCtx, t: u64, range: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let range = match range {
        0 => 1 << 27,
        _ => match small_int(range) {
            Some(range @ 1..=0x1_0000_0000) => range as u64,
            _ => return raise_badarg(ctx),
        },
    };
    ((phash2_term(t) as u64 % range) << 3) | TAG_SMALL
}
