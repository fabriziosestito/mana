//! The hash that places a key in a large map. It is `make_internal_hash` of BEAM
//! with the salt 0, because the order of the entries of a large map shows it.
//!
//! An atom, a pid, a reference, a fun or a map hashes to another value than on
//! BEAM, where the address or the index in a table decides.

use super::*;

const IMMEDIATE: u64 = 1;
const ARRAY_ELEMENT: u64 = 2;
const CAR: u64 = 3;
const CDR: u64 = 4;
const STRING: u64 = 5;
const TUPLE: u64 = 6;
const FLATMAP: u64 = 7;
const HASHMAP: u64 = 8;
const BINARY: u64 = 11;
const LOCAL_FUN: u64 = 12;
const EXTERNAL_FUN: u64 = 13;
const NEG_BIGNUM: u64 = 14;
const POS_BIGNUM: u64 = 15;
const FLOAT: u64 = 20;

const C1: u64 = 0x87C3_7B91_1142_53D5;
const C2: u64 = 0x4CF5_AD43_2745_937F;

/// The word of the empty list on BEAM.
const BEAM_NIL: u64 = 0x3B;

fn mix64(mut h: u64) -> u64 {
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^ h >> 33
}

/// The word of an immediate term on BEAM. An integer of more than 60 bits is a
/// bignum there.
#[inline]
fn immediate_word(t: u64) -> Option<u64> {
    match t & TAG_MASK {
        TAG_SMALL => {
            let i = t as i64 >> 3;
            (-(1 << 59)..1 << 59)
                .contains(&i)
                .then_some((i << 4) as u64 | 0xF)
        }
        TAG_ATOM => Some(atom_word(atom_bytes(t))),
        TAG_PID => Some(t),
        _ if t == NIL => Some(BEAM_NIL),
        _ => None,
    }
}

/// The name and not the address, which is another one in each run.
fn atom_word(name: &[u8]) -> u64 {
    let mut words = name.chunks_exact(8);
    let mut h = name.len() as u64;
    for w in &mut words {
        h = (h.rotate_left(5) ^ u64::from_le_bytes(w.try_into().unwrap())).wrapping_mul(C1);
    }
    let rest = words.remainder();
    (h.rotate_left(5) ^ little_endian(rest)).wrapping_mul(C1)
}

/// Up to eight bytes.
#[inline]
fn little_endian(bytes: &[u8]) -> u64 {
    (bytes.iter().rev()).fold(0, |word, &b| word << 8 | b as u64)
}

#[derive(Default)]
struct Mixer {
    alpha: u64,
    beta: u64,
    ticks: u64,
}

impl Mixer {
    #[inline]
    fn xor_alpha(&mut self, e: u64) {
        self.alpha ^= e.wrapping_mul(C1).rotate_left(31).wrapping_mul(C2);
    }

    #[inline]
    fn xor_beta(&mut self, e: u64) {
        self.beta ^= e.wrapping_mul(C2).rotate_left(33).wrapping_mul(C1);
    }

    #[inline]
    fn alpha(&mut self, e: u64) {
        self.xor_alpha(e);
        let a = self.alpha.rotate_left(27).wrapping_add(self.beta);
        self.alpha = a.wrapping_mul(5).wrapping_add(0x52DC_E729);
        self.ticks += 1;
    }

    #[inline]
    fn beta(&mut self, e: u64) {
        self.xor_beta(e);
        let b = self.beta.rotate_left(31).wrapping_add(self.alpha);
        self.beta = b.wrapping_mul(5).wrapping_add(0x3849_5AB5);
        self.ticks += 1;
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.alpha(BINARY);
        self.beta(bytes.len() as u64 * 8);
        let mut blocks = bytes.chunks_exact(16);
        for block in &mut blocks {
            self.alpha(u64::from_le_bytes(block[..8].try_into().unwrap()));
            self.beta(u64::from_le_bytes(block[8..].try_into().unwrap()));
        }
        let rest = blocks.remainder();
        if rest.len() > 8 {
            self.xor_beta(little_endian(&rest[8..]));
        }
        if !rest.is_empty() {
            self.xor_alpha(little_endian(&rest[..rest.len().min(8)]));
        }
    }

    fn integer(&mut self, negative: bool, digits: &[u64]) {
        let kind = if negative { NEG_BIGNUM } else { POS_BIGNUM };
        self.alpha(kind | (digits.len() as u64) << 32);
        let mut pairs = digits.chunks_exact(2);
        for pair in &mut pairs {
            self.alpha(pair[0]);
            self.beta(pair[1]);
        }
        if let [last] = pairs.remainder() {
            self.beta(*last);
        }
    }

    fn finish(self) -> u64 {
        let a = self.alpha ^ self.ticks;
        let b = self.beta ^ self.ticks;
        let a = a.wrapping_add(b);
        let b = b.wrapping_add(a);
        let (a, b) = (mix64(a), mix64(b));
        let a = a.wrapping_add(b);
        a ^ b.wrapping_add(a)
    }
}

/// What the hash still has to visit. The last one is the next.
enum Work {
    Term(u64),
    /// The tail of a cell, if it is no cell.
    Tail(u64),
}

struct Hasher {
    mixer: Mixer,
    work: smallvec::SmallVec<[Work; 8]>,
}

impl Hasher {
    /// An element of a term with several.
    #[inline]
    fn element(&mut self, t: u64) {
        if let Some(word) = immediate_word(t) {
            self.mixer.alpha(IMMEDIATE);
            self.mixer.beta(word);
        } else {
            self.mixer.alpha(ARRAY_ELEMENT);
            self.work.push(Work::Term(t));
        }
    }

    /// All but the last of them are elements. It is the next term.
    fn elements(&mut self, terms: &[u64]) {
        if let Some((&last, init)) = terms.split_last() {
            init.iter().for_each(|&t| self.element(t));
            self.work.push(Work::Term(last));
        }
    }

    fn term(&mut self, t: u64) {
        if let Some(word) = immediate_word(t) {
            self.mixer.alpha(IMMEDIATE);
            self.mixer.beta(word);
        } else if t & TAG_MASK == TAG_CONS {
            self.list(t);
        } else {
            self.boxed(t);
        }
    }

    fn list(&mut self, t: u64) {
        let cell = |t: u64| {
            let p = (t & !TAG_MASK) as *const u64;
            unsafe { (*p, *p.add(1)) }
        };
        let mut rest = t;
        // Four bytes at a time.
        let (mut word, mut count) = (0u64, 0u64);
        while rest & TAG_MASK == TAG_CONS {
            let (head, tail) = cell(rest);
            let Some(byte) = small_int(head).and_then(|i| u8::try_from(i).ok()) else {
                break;
            };
            word = word << 8 | byte as u64;
            count += 1;
            if count == 4 {
                self.mixer.alpha(STRING | count << 8 | word << 32);
                (word, count) = (0, 0);
            }
            rest = tail;
        }
        if count > 0 {
            self.mixer.alpha(STRING | count << 8 | word << 32);
        }
        if rest & TAG_MASK != TAG_CONS {
            self.work.push(Work::Term(rest));
            return;
        }
        let (head, tail) = cell(rest);
        let ends = tail & TAG_MASK != TAG_CONS;
        if let Some(word) = immediate_word(head) {
            self.mixer.alpha(IMMEDIATE | CAR << 32);
            self.mixer.beta(word);
            if ends {
                self.mixer.alpha(CDR);
            }
            self.work.push(Work::Term(tail));
        } else {
            self.work.push(if ends {
                Work::Tail(tail)
            } else {
                Work::Term(tail)
            });
            self.mixer.alpha(CAR);
            self.work.push(Work::Term(head));
        }
    }

    fn boxed(&mut self, t: u64) {
        let p = t as *const u64;
        let header = unsafe { *p };
        let words = |first: usize, n: usize| unsafe { std::slice::from_raw_parts(p.add(first), n) };
        match header & 0xff {
            KIND_TUPLE => {
                let elems = words(1, (header >> 8) as usize);
                self.mixer.alpha(TUPLE);
                self.mixer.beta(elems.len() as u64);
                self.elements(elems);
            }
            KIND_BIN | KIND_SUBBIN => self.mixer.bytes(unsafe { bin_bytes_unguarded(t) }),
            KIND_BIGNUM => {
                let (negative, digits) = bignum_parts(t).expect("a bignum");
                self.mixer.integer(negative, digits);
            }
            KIND_FLOAT => {
                self.mixer.alpha(FLOAT);
                self.mixer.beta(unsafe { *p.add(1) });
            }
            // Equal maps have equal words in the same order.
            KIND_MAP => {
                self.mixer.alpha(FLATMAP);
                self.mixer.beta(header >> 8);
                self.elements(words(1, payload_words(header)));
            }
            KIND_MAP_TREE | KIND_MAP_NODE => {
                self.mixer.alpha(HASHMAP);
                self.mixer.beta(header);
                self.elements(words(1, payload_words(header)));
            }
            KIND_FUN => match external_fun(t) {
                Some((module, name)) => {
                    self.mixer.alpha(EXTERNAL_FUN);
                    self.mixer.beta(header >> 8 & 0xff);
                    self.elements(&[module, name]);
                }
                None => {
                    self.mixer.alpha(LOCAL_FUN | (header >> 8) << 32);
                    self.mixer.beta(unsafe { *p.add(1) });
                    self.elements(words(2, fun_captures(header)));
                }
            },
            // An integer of 61 bits, which `immediate_word` refused.
            kind => unreachable!("a key of kind {kind}"),
        }
    }
}

/// `erts_internal_hash/1`, for a term of any depth.
pub(crate) fn internal_hash(t: u64) -> u64 {
    if let Some(word) = immediate_word(t) {
        return mix64(word);
    }
    let mut mixer = Mixer::default();
    if t & TAG_MASK == TAG_SMALL {
        let i = t as i64 >> 3;
        mixer.integer(i < 0, &[i.unsigned_abs()]);
        return mixer.finish();
    }
    if let Some((p, len)) = bin_parts(t) {
        mixer.bytes(unsafe { std::slice::from_raw_parts(p, len) });
        return mixer.finish();
    }
    let mut hasher = Hasher {
        mixer,
        work: smallvec::smallvec![Work::Term(t)],
    };
    while let Some(work) = hasher.work.pop() {
        let t = match work {
            Work::Term(t) => t,
            Work::Tail(t) => {
                hasher.mixer.beta(CDR);
                t
            }
        };
        match small_int(t) {
            Some(i) if immediate_word(t).is_none() => {
                hasher.mixer.integer(i < 0, &[i.unsigned_abs()])
            }
            _ => hasher.term(t),
        }
    }
    hasher.mixer.finish()
}
