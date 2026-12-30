//! `atomics` and `counters`.

use super::*;
use std::sync::atomic::AtomicI64;
use std::sync::OnceLock;

/// An array of atomics is a reference with this bit, and with the number of the
/// array in the rest. The numbers of the other references are too small to have
/// it. `binary_to_term` can make any reference, so it must not hold an address.
pub(crate) const ARRAY_REF: u64 = 1 << 63;

/// The arrays by number, from 1. Segment `s` starts at the number `1 << s`, so an
/// array never moves and a lookup takes no lock.
static ARRAYS: [OnceLock<Segment>; 48] = [const { OnceLock::new() }; 48];

type Segment = Box<[OnceLock<Array>]>;

static ARRAY_COUNT: AtomicU64 = AtomicU64::new(0);

/// TODO(resources): no collection frees an array. The handle is an immediate term,
/// which runtime code does not root, and a collection does not look for handles in
/// the rows of ets and the persistent terms.
struct Array {
    signed: bool,
    values: Box<[AtomicI64]>,
}

fn new_array(size: u64, signed: bool) -> Option<u64> {
    let size = small_int(size).filter(|n| (1..1 << 40).contains(n))?;
    let values = (0..size).map(|_| AtomicI64::new(0)).collect();
    let number = ARRAY_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    let s = number.ilog2();
    let segment =
        ARRAYS[s as usize].get_or_init(|| (0..1u64 << s).map(|_| OnceLock::new()).collect());
    let place = &segment[(number - (1 << s)) as usize];
    assert!(place.set(Array { signed, values }).is_ok());
    Some(ARRAY_REF | (number << 4) | REF_TAG4)
}

fn array(t: u64) -> Option<&'static Array> {
    if t & 0xF != REF_TAG4 || t & ARRAY_REF == 0 {
        return None;
    }
    let number = (t & !ARRAY_REF) >> 4;
    let s = number.checked_ilog2()?;
    let segment = ARRAYS.get(s as usize)?.get()?;
    segment[(number - (1 << s)) as usize].get()
}

fn slot(array: &'static Array, index: u64) -> Option<&'static AtomicI64> {
    let index = small_int(index)?.checked_sub(1)?;
    array.values.get(usize::try_from(index).ok()?)
}

/// The 64 bits of an integer that is in the range of `signed`.
fn value_bits(t: u64, signed: bool) -> Option<i64> {
    let (negative, mag) = int_mag(t)?;
    let bits = match mag[..] {
        [] => 0,
        [limb] => limb,
        _ => return None,
    };
    match (signed, negative) {
        (true, true) => (bits <= 1 << 63).then_some(bits.wrapping_neg() as i64),
        (true, false) => i64::try_from(bits).ok(),
        (false, true) => None,
        (false, false) => Some(bits as i64),
    }
}

/// An increment has the range of both kinds of array.
fn increment(t: u64) -> Option<i64> {
    value_bits(t, true).or_else(|| value_bits(t, false))
}

fn value_term(ctx: &mut ProcCtx, bits: i64, signed: bool) -> u64 {
    let negative = signed && bits < 0;
    let mag = if negative {
        bits.unsigned_abs()
    } else {
        bits as u64
    };
    make_int_mag(ctx, negative, &bigint::normalize(vec![mag]))
}

fn or_badarg(ctx: *mut ProcCtx, f: impl FnOnce(&mut ProcCtx) -> Option<u64>) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match f(ctx) {
        Some(t) => t,
        None => raise_badarg(ctx),
    }
}

/// `erts_internal:atomics_new/2`. Bit 0 of the options is `signed`.
#[no_mangle]
pub extern "C" fn mana_rt_atomics_new(ctx: *mut ProcCtx, size: u64, opts: u64) -> u64 {
    or_badarg(ctx, |_| new_array(size, small_int(opts)? & 1 != 0))
}

#[no_mangle]
pub extern "C" fn mana_rt_counters_new(ctx: *mut ProcCtx, size: u64) -> u64 {
    or_badarg(ctx, |_| new_array(size, true))
}

#[no_mangle]
pub extern "C" fn mana_rt_atomics_get(ctx: *mut ProcCtx, r: u64, index: u64) -> u64 {
    or_badarg(ctx, |ctx| {
        let array = array(r)?;
        let bits = slot(array, index)?.load(Ordering::SeqCst);
        Some(value_term(ctx, bits, array.signed))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_atomics_put(ctx: *mut ProcCtx, r: u64, index: u64, value: u64) -> u64 {
    or_badarg(ctx, |_| {
        let array = array(r)?;
        slot(array, index)?.store(value_bits(value, array.signed)?, Ordering::SeqCst);
        Some(known().ok)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_atomics_add(ctx: *mut ProcCtx, r: u64, index: u64, incr: u64) -> u64 {
    or_badarg(ctx, |_| {
        slot(array(r)?, index)?.fetch_add(increment(incr)?, Ordering::SeqCst);
        Some(known().ok)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_atomics_add_get(ctx: *mut ProcCtx, r: u64, index: u64, incr: u64) -> u64 {
    or_badarg(ctx, |ctx| {
        let array = array(r)?;
        let incr = increment(incr)?;
        let old = slot(array, index)?.fetch_add(incr, Ordering::SeqCst);
        Some(value_term(ctx, old.wrapping_add(incr), array.signed))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_atomics_exchange(
    ctx: *mut ProcCtx,
    r: u64,
    index: u64,
    value: u64,
) -> u64 {
    or_badarg(ctx, |ctx| {
        let array = array(r)?;
        let value = value_bits(value, array.signed)?;
        let old = slot(array, index)?.swap(value, Ordering::SeqCst);
        Some(value_term(ctx, old, array.signed))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_atomics_compare_exchange(
    ctx: *mut ProcCtx,
    r: u64,
    index: u64,
    expected: u64,
    value: u64,
) -> u64 {
    or_badarg(ctx, |ctx| {
        let array = array(r)?;
        let expected = value_bits(expected, array.signed)?;
        let value = value_bits(value, array.signed)?;
        let (all, order) = (slot(array, index)?, Ordering::SeqCst);
        Some(match all.compare_exchange(expected, value, order, order) {
            Ok(_) => known().ok,
            Err(actual) => value_term(ctx, actual, array.signed),
        })
    })
}

pub(crate) fn info_map(ctx: &mut ProcCtx, entries: &[(&[u8], u64)]) -> u64 {
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for &(_, value) in entries {
        roots.push(value);
    }
    for (i, (key, _)) in entries.iter().enumerate() {
        let value = roots.get(list + 1 + i);
        let pair = pair_term(roots.ctx, key, value);
        roots.prepend(list, pair);
    }
    let list = roots.get(list);
    mana_rt_map_from_list(roots.ctx, list)
}

fn size_and_memory(array: &Array) -> [(&'static [u8], u64); 2] {
    let small = |n: usize| ((n as u64) << 3) | TAG_SMALL;
    let bytes = size_of::<Array>() + size_of_val(&*array.values);
    [
        (b"size", small(array.values.len())),
        (b"memory", small(bytes)),
    ]
}

#[no_mangle]
pub extern "C" fn mana_rt_atomics_info(ctx: *mut ProcCtx, r: u64) -> u64 {
    or_badarg(ctx, |ctx| {
        let array = array(r)?;
        let (min, max) = if array.signed {
            (i64::MIN, i64::MAX)
        } else {
            (0, -1)
        };
        let [size, memory] = size_and_memory(array);
        let min = value_term(ctx, min, array.signed);
        let max = value_term(ctx, max, array.signed);
        Some(info_map(ctx, &[size, memory, (b"min", min), (b"max", max)]))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_counters_info(ctx: *mut ProcCtx, r: u64) -> u64 {
    or_badarg(ctx, |ctx| {
        let array = array(r)?;
        Some(info_map(ctx, &size_and_memory(array)))
    })
}
