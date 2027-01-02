//! The external term format. A pid is valid only in the program that encoded it.
//! A reference of another program keeps its identity. A fun with an environment
//! has no encoding: the program cannot find its code by name.

use std::collections::HashMap;
use std::sync::LazyLock;

use parking_lot::Mutex;

use super::apply::exports;
use super::atomics::ARRAY_REF;
use super::bigint::mag_from_bytes_le;
use super::heap::{Arg, Ctx, Heap, Map, Mark, Ret, Root, Term, View};
use super::term::{atom_exists, ATOM_MAX_CHARS};
use super::{MAX_ARITY, REF_TAG4};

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
enum Rest<'h> {
    /// The rest of a list. The tail that ends it is a term.
    List(Term<'h>),
    Items(&'h [Term<'h>]),
    /// The keys and the values. With one key less, the next term is a value.
    Pairs(&'h [Term<'h>], &'h [Term<'h>]),
    /// The keys and the values of a large map in turn.
    Tree(std::vec::IntoIter<Term<'h>>),
}

fn encode_atom(name: &[u8], out: &mut Vec<u8>) {
    if name.len() <= 255 {
        out.extend_from_slice(&[SMALL_ATOM_UTF8_EXT, name.len() as u8]);
    } else {
        out.push(ATOM_UTF8_EXT);
        out.extend_from_slice(&(name.len() as u16).to_be_bytes());
    }
    out.extend_from_slice(name);
}

fn encode_small(v: i64, out: &mut Vec<u8>) {
    if (0..=255).contains(&v) {
        out.extend_from_slice(&[SMALL_INTEGER_EXT, v as u8]);
    } else if let Ok(v) = i32::try_from(v) {
        out.push(INTEGER_EXT);
        out.extend_from_slice(&v.to_be_bytes());
    } else {
        let bytes = v.unsigned_abs().to_le_bytes();
        let n = bytes.iter().rposition(|&b| b != 0).map_or(1, |i| i + 1);
        out.extend_from_slice(&[SMALL_BIG_EXT, n as u8, (v < 0) as u8]);
        out.extend_from_slice(&bytes[..n]);
    }
}

fn encode_node(out: &mut Vec<u8>) {
    encode_atom(Term::this_node().as_atom().expect("an atom"), out);
}

impl<'h> Rest<'h> {
    #[inline(always)]
    fn next(&mut self) -> Option<Term<'h>> {
        match self {
            Rest::List(list) => {
                let t = *list;
                match t.as_cons() {
                    Some((head, tail)) => {
                        *list = tail;
                        Some(head)
                    }
                    None => {
                        *self = Rest::Items(&[]);
                        Some(t)
                    }
                }
            }
            Rest::Items(items) => {
                let (first, others) = items.split_first()?;
                *items = others;
                Some(*first)
            }
            Rest::Pairs(keys, values) => {
                let next = if keys.len() == values.len() {
                    keys
                } else {
                    values
                };
                let (first, others) = next.split_first()?;
                *next = others;
                Some(*first)
            }
            Rest::Tree(items) => items.next(),
        }
    }
}

/// The error is the local fun that has no encoding.
///
/// BEAM writes a large map in the order of its slots, downwards. `sorted` is the
/// option `deterministic`: the order of the keys.
fn etf_encode<'h>(t: Term<'h>, sorted: bool, out: &mut Vec<u8>) -> Result<(), Term<'h>> {
    let mut outer = Vec::new();
    let mut rest = Rest::Items(&[]);
    let mut next = Some(t);
    loop {
        if let Some(t) = next {
            if let Some(inner) = encode_one(t, sorted, out)? {
                outer.push(std::mem::replace(&mut rest, inner));
            }
        } else if let Some(last) = outer.pop() {
            rest = last;
        } else {
            return Ok(());
        }
        next = rest.next();
    }
}

#[inline(never)]
fn tree_items(map: Map, sorted: bool) -> Rest {
    let mut pairs: Vec<_> = map.pairs().collect();
    if sorted {
        pairs.sort_unstable_by(|a, b| a.0.compare_keys(b.0));
    }
    let items: Vec<_> = pairs.into_iter().flat_map(|(k, v)| [k, v]).collect();
    Rest::Tree(items.into_iter())
}

/// Writes `t` without the terms in it, and returns them.
#[inline(always)] // The call costs more than most terms.
fn encode_one<'h>(
    t: Term<'h>,
    sorted: bool,
    out: &mut Vec<u8>,
) -> Result<Option<Rest<'h>>, Term<'h>> {
    match t.view() {
        View::Small(v) => encode_small(v, out),
        View::Atom(name) => encode_atom(name, out),
        View::Nil => out.push(NIL_EXT),
        View::Cons(..) => {
            // A proper byte list of length ≤ 65535 encodes as STRING_EXT, as on
            // the BEAM. The bytes go to the output at once, and another list takes
            // them back.
            let start = out.len();
            out.extend_from_slice(&[STRING_EXT, 0, 0]);
            let mut cur = t;
            let mut is_string = true;
            let mut len = 0usize;
            while let Some((head, tail)) = cur.as_cons() {
                len += 1;
                match head.as_small().map(u8::try_from) {
                    Some(Ok(byte)) if is_string => out.push(byte),
                    _ => is_string = false,
                }
                cur = tail;
            }
            if is_string && cur.is_nil() && len <= 65535 {
                out[start + 1..start + 3].copy_from_slice(&(len as u16).to_be_bytes());
                return Ok(None);
            }
            out.truncate(start);
            out.push(LIST_EXT);
            out.extend_from_slice(&(len as u32).to_be_bytes());
            return Ok(Some(Rest::List(t)));
        }
        View::Tuple(fields) => {
            if fields.len() <= 255 {
                out.extend_from_slice(&[SMALL_TUPLE_EXT, fields.len() as u8]);
            } else {
                out.push(LARGE_TUPLE_EXT);
                out.extend_from_slice(&(fields.len() as u32).to_be_bytes());
            }
            return Ok(Some(Rest::Items(fields)));
        }
        View::Map(map) => {
            out.push(MAP_EXT);
            out.extend_from_slice(&(map.size() as u32).to_be_bytes());
            return Ok(Some(match map.as_flat() {
                Some((keys, values)) => Rest::Pairs(keys, values),
                None => tree_items(map, sorted),
            }));
        }
        View::Float(value) => {
            out.push(NEW_FLOAT_EXT);
            out.extend_from_slice(&value.to_bits().to_be_bytes());
        }
        View::Big(negative, limbs) => {
            // The limbs are normalized, so the last one is not 0.
            let zeros = limbs.last().map_or(0, |limb| limb.leading_zeros() / 8);
            let len = limbs.len() * 8 - zeros as usize;
            if len <= 255 {
                out.extend_from_slice(&[SMALL_BIG_EXT, len as u8]);
            } else {
                out.push(LARGE_BIG_EXT);
                out.extend_from_slice(&(len as u32).to_be_bytes());
            }
            out.push(negative as u8);
            let end = out.len() + len;
            for limb in limbs {
                out.extend_from_slice(&limb.to_le_bytes());
            }
            out.truncate(end);
        }
        View::Binary(bytes) => {
            out.push(BINARY_EXT);
            out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
            out.extend_from_slice(bytes);
        }
        View::Fun(arity) => {
            let (module, name) = t.external_fun().ok_or(t)?;
            out.push(EXPORT_EXT);
            for atom in [module, name] {
                encode_atom(atom.as_atom().expect("an atom"), out);
            }
            out.push(SMALL_INTEGER_EXT);
            out.push(arity);
        }
        View::Pid(id) => {
            out.push(NEW_PID_EXT);
            encode_node(out);
            for word in [id as u32, (id >> 32) as u32, CREATION] {
                out.extend_from_slice(&word.to_be_bytes());
            }
        }
        View::Reference(t) => {
            let (creation, words) = reference_words(t);
            out.push(NEWER_REFERENCE_EXT);
            out.extend_from_slice(&(words.len() as u16).to_be_bytes());
            encode_node(out);
            for word in [creation].iter().chain(&words) {
                out.extend_from_slice(&word.to_be_bytes());
            }
        }
    }
    Ok(None)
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
    first: Mark,
    items: usize,
}

impl Open {
    /// `None` for a term without other terms in it. An empty list has a tail.
    fn read(d: &mut EtfDec, first: Mark) -> Result<Option<Open>, ()> {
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

    /// Replaces the items with the term. The error is a map that has a key twice.
    fn close(&self, heap: &mut Heap) -> Result<Root, ()> {
        Ok(match self.kind {
            LIST_EXT => heap.list_onto(self.first),
            MAP_EXT => {
                let map = heap.map_from(self.first);
                let size = heap.get(map).as_map().ok_or(())?.size();
                if size * 2 != self.items {
                    return Err(());
                }
                map
            }
            _ => heap.tuple_from(self.first),
        })
    }
}

/// The input decides how deep the term is, so the stack of the process must not.
pub(crate) fn etf_decode(heap: &mut Heap, d: &mut EtfDec, safe: bool) -> Result<Root, ()> {
    let mut open: Vec<Open> = Vec::new();
    loop {
        let mut term = None;
        match Open::read(d, heap.mark())? {
            Some(new) => open.push(new),
            None => term = Some(decode_flat(heap, d, safe)?),
        }
        while let Some(last) = open.pop_if(|o| heap.count(o.first) == o.items) {
            term = Some(last.close(heap)?);
        }
        if let (true, Some(term)) = (open.is_empty(), term) {
            return Ok(term);
        }
    }
}

fn decode_atom(d: &mut EtfDec, tag: u8, safe: bool) -> Result<Term<'static>, ()> {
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
    Ok(Term::atom(name.as_bytes()))
}

/// A term without other terms in it.
fn decode_flat(heap: &mut Heap, d: &mut EtfDec, safe: bool) -> Result<Root, ()> {
    let tag = d.u8()?;
    let term = match tag {
        SMALL_INTEGER_EXT => Term::small(d.u8()? as i64),
        INTEGER_EXT => Term::small(d.u32()? as i32 as i64),
        SMALL_BIG_EXT | LARGE_BIG_EXT => {
            let n = if tag == SMALL_BIG_EXT {
                d.u8()? as usize
            } else {
                d.u32()? as usize
            };
            let sign = d.u8()?;
            let mag = mag_from_bytes_le(d.take(n)?);
            heap.integer(sign != 0 && !mag.is_empty(), &mag)
        }
        ATOM_UTF8_EXT | SMALL_ATOM_UTF8_EXT | ATOM_EXT | SMALL_ATOM_EXT => {
            decode_atom(d, tag, safe)?
        }
        NIL_EXT => Term::NIL,
        STRING_EXT => {
            let n = d.u16()? as usize;
            return Ok(heap.byte_list(d.take(n)?));
        }
        NEW_FLOAT_EXT => {
            let bits = u64::from_be_bytes(d.take(8)?.try_into().unwrap());
            let f = f64::from_bits(bits);
            if !f.is_finite() {
                return Err(());
            }
            heap.float(f)
        }
        BINARY_EXT => {
            let n = d.u32()? as usize;
            return Ok(heap.binary(d.take(n)?));
        }
        NEW_PID_EXT => {
            local_node(d)?;
            let (id, high) = (d.u32()?, d.u32()?);
            if d.u32()? != CREATION || high >> 28 != 0 {
                return Err(());
            }
            Term::pid(((high as usize) << 32) | id as usize)
        }
        NEWER_REFERENCE_EXT => {
            let words = d.u16()? as usize;
            local_node(d)?;
            let creation = d.u32()?;
            if !(1..=5).contains(&words) {
                return Err(());
            }
            let words = (0..words).map(|_| d.u32()).collect::<Result<_, _>>()?;
            reference(creation, words)?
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
            let export = (module.word(), name.word(), arity as u64);
            if arity as usize > MAX_ARITY || safe && !exports().contains_key(&export) {
                return Err(());
            }
            return Ok(heap.external_fun(module, name, arity as usize));
        }
        _ => return Err(()),
    };
    Ok(heap.root(term))
}

/// There is no distribution, so a pid of another node has no meaning here.
fn local_node(d: &mut EtfDec) -> Result<(), ()> {
    let tag = d.u8()?;
    if decode_atom(d, tag, false)?.is(Term::this_node()) {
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
pub(crate) fn reference_words(t: Term<'static>) -> Reference {
    let t = t.word();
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

fn reference(creation: u32, words: Vec<u32>) -> Result<Term<'static>, ()> {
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
            return Ok(Term::reference(t));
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
    Ok(Term::reference(
        FOREIGN_REF | ((place as u64) << 4) | REF_TAG4,
    ))
}

/// `t` in the external format, or an error if it has a local fun.
fn external_format<'h>(heap: &'h Heap, t: Root, sorted: bool) -> Result<Vec<u8>, Term<'h>> {
    let mut out = vec![VERSION_MAGIC];
    etf_encode(heap.get(t), sorted, &mut out)?;
    Ok(out)
}

fn to_binary(heap: &mut Heap, t: Root, sorted: bool) -> Result<Root, Ret<'static>> {
    let bytes = external_format(heap, t, sorted)
        .map_err(|fun| heap.raise_pair(b"unsupported_local_fun", fun))?;
    Ok(heap.binary(&bytes))
}

/// True if the options of `term_to_binary/2` ask for sorted keys. `None` if one of them
/// is invalid.
fn encode_options(mut opts: Term) -> Option<bool> {
    let (mut sorted, mut local) = (false, false);
    while let Some((option, rest)) = opts.as_cons() {
        // TODO(etf-options): `compressed`, `local` and `minor_version` have no effect.
        match (option.as_atom(), option.as_option()) {
            (Some(b"deterministic"), _) => sorted = true,
            (Some(b"local"), _) => local = true,
            (Some(b"compressed"), _) => {}
            (_, Some((b"compressed", level))) if matches!(level.as_small(), Some(0..=9)) => {}
            (_, Some((b"minor_version", n))) if matches!(n.as_small(), Some(0..=2)) => {}
            _ => return None,
        }
        opts = rest;
    }
    (opts.is_nil() && !(sorted && local)).then_some(sorted)
}

#[no_mangle]
pub extern "C" fn mana_rt_term_to_binary(ctx: Ctx, t: Arg, opts: Arg) -> Ret {
    let (mut heap, [t, opts]) = Heap::enter(ctx, [t, opts]);
    let Some(sorted) = encode_options(heap.get(opts)) else {
        return heap.badarg();
    };
    match to_binary(&mut heap, t, sorted) {
        Ok(bin) => heap.ret(bin),
        Err(raised) => raised,
    }
}

/// BEAM puts each large binary in an element of its own.
#[no_mangle]
pub extern "C" fn mana_rt_term_to_iovec(ctx: Ctx, t: Arg) -> Ret {
    let (mut heap, [t]) = Heap::enter(ctx, [t]);
    let list = heap.root(Term::NIL);
    match to_binary(&mut heap, t, false) {
        Ok(bin) => heap.prepend(list, bin),
        Err(raised) => return raised,
    }
    heap.ret(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_external_size(ctx: Ctx, t: Arg, opts: Arg) -> Ret {
    let (heap, [t, opts]) = Heap::enter(ctx, [t, opts]);
    if encode_options(heap.get(opts)).is_none() {
        return heap.badarg();
    }
    let size = external_format(&heap, t, false).map(|bytes| bytes.len());
    match size {
        Ok(size) => Term::size(size).into(),
        Err(_) => heap.badarg(),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_to_term(ctx: Ctx, bin: Arg, opts: Arg) -> Ret {
    let (mut heap, [bin, opts]) = Heap::enter(ctx, [bin, opts]);
    // A copy, because a collection can move the binary.
    let bytes = heap.get(bin).as_bytes().map(<[u8]>::to_vec);
    let Some(bytes) = bytes.filter(|bytes| bytes.first() == Some(&VERSION_MAGIC)) else {
        return heap.badarg();
    };
    let mut safe = false;
    let mut used = false;
    let mut cur = heap.get(opts);
    while let Some((option, rest)) = cur.as_cons() {
        match option.as_atom() {
            Some(b"safe") => safe = true,
            Some(b"used") => used = true,
            _ => return heap.badarg(),
        }
        cur = rest;
    }
    if !cur.is_nil() {
        return heap.badarg();
    }
    let mut d = EtfDec {
        buf: &bytes,
        pos: 1,
    };
    let Ok(mut term) = etf_decode(&mut heap, &mut d, safe) else {
        return heap.badarg();
    };
    if used {
        term = heap.tuple(&[term.into(), Term::size(d.pos).into()]);
    }
    heap.ret(term)
}
