use super::*;

/// `<` and the like. An integer and a float compare by value.
#[no_mangle]
pub extern "C" fn mana_rt_compare(a: u64, b: u64) -> i64 {
    compare_terms(a, b, false) as i64
}

/// `erts_internal:cmp_term/2`
#[no_mangle]
pub extern "C" fn mana_rt_cmp_term(_ctx: *mut ProcCtx, a: u64, b: u64) -> u64 {
    ((compare_terms(a, b, true) as i64) << 3) as u64 | TAG_SMALL
}

/// Words of two terms that a comparison still has to visit, in this order.
struct Pending {
    a: *const u64,
    b: *const u64,
    len: usize,
    exact: bool,
}

/// The depth of a comparison is the depth of the terms, so it must not be on the
/// stack of the process. The order of large maps is an exception: it compares the
/// keys on the stack.
struct Walk {
    now: Pending,
    later: smallvec::SmallVec<[Pending; 8]>,
    /// Words to visit that are in no term.
    lists: Vec<Box<[u64]>>,
}

impl Walk {
    fn new(a: &u64, b: &u64, exact: bool) -> Walk {
        Walk {
            now: Pending {
                a,
                b,
                len: 1,
                exact,
            },
            later: smallvec::SmallVec::new(),
            lists: Vec::new(),
        }
    }

    /// The next two words that are not the same.
    #[inline]
    fn next(&mut self) -> Option<(u64, u64)> {
        loop {
            let now = &mut self.now;
            let (a, b, len) = (now.a, now.b, now.len);
            let word = |p: *const u64, i: usize| unsafe { *p.add(i) };
            if let Some(i) = (0..len).find(|&i| word(a, i) != word(b, i)) {
                (now.a, now.b) = unsafe { (a.add(i + 1), b.add(i + 1)) };
                now.len = len - i - 1;
                return Some((word(a, i), word(b, i)));
            }
            self.now = self.later.pop()?;
        }
    }

    /// Visits `len` words at `a` and `b` before the rest.
    #[inline]
    fn enter(&mut self, a: *const u64, b: *const u64, len: usize, exact: bool) {
        let next = Pending { a, b, len, exact };
        if self.now.len > 0 {
            self.later.push(std::mem::replace(&mut self.now, next));
        } else {
            self.now = next;
        }
    }

    /// Compares the keys of two trees of the same size, and lets the walk visit
    /// the values that differ.
    fn enter_trees(&mut self, a: *const u64, b: *const u64) -> std::cmp::Ordering {
        let found = unsafe { Difference::of(a, b) };
        let order = found.key_order();
        if order.is_eq() {
            let (x, y) = found.values();
            self.enter(x.as_ptr(), y.as_ptr(), x.len(), self.now.exact);
            self.lists.extend([x, y]);
        }
        order
    }
}

/// The term order. With `exact`, it is the order of map keys: an integer sorts
/// before every float, at any depth, so `Equal` means `=:=`.
pub(crate) fn compare_terms(a: u64, b: u64, exact: bool) -> std::cmp::Ordering {
    let mut walk = Walk::new(&a, &b, exact);
    while let Some((a, b)) = walk.next() {
        let c = compare_heads(a, b, &mut walk);
        if c.is_ne() {
            return c;
        }
    }
    std::cmp::Ordering::Equal
}

/// Compares what `a` and `b` hold themselves. `walk` gets the terms in them.
#[inline]
fn compare_heads(a: u64, b: u64, walk: &mut Walk) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    if (a & TAG_MASK, b & TAG_MASK) == (TAG_CONS, TAG_CONS) {
        let (pa, pb) = ((a & !TAG_MASK) as *const u64, (b & !TAG_MASK) as *const u64);
        walk.enter(pa, pb, 2, walk.now.exact);
        return Equal;
    }
    let (ra, rb) = (type_rank(a), type_rank(b));
    if ra != rb {
        return ra.cmp(&rb);
    }
    let exact = walk.now.exact;
    if ra == 6 && unsafe { *(a as *const u64) | *(b as *const u64) } & MAP_TREE_BIT != 0 {
        let size = |t: u64| MapRef::of(t).expect("a map").size();
        return (size(a).cmp(&size(b))).then_with(|| walk.enter_trees(a as _, b as _));
    }
    let mut enter = |a: *const u64, b: *const u64, len: usize, exact: bool| {
        walk.enter(a, b, len, exact);
        Equal
    };
    let (pa, pb) = ((a & !TAG_MASK) as *const u64, (b & !TAG_MASK) as *const u64);
    match ra {
        0 => compare_numbers(a, b, exact),
        1 => atom_bytes(a).cmp(atom_bytes(b)),
        2 | 4 => (a >> 4).cmp(&(b >> 4)),
        // The code address and the captures identify a fun. The address of the
        // closure does not: the GC moves it.
        3 => unsafe {
            match (*pa & FUN_EXTERNAL != 0, *pb & FUN_EXTERNAL != 0) {
                (true, true) => {
                    let names = |p: *const u64| (atom_bytes(*p.add(2)), atom_bytes(*p.add(3)));
                    names(pa).cmp(&names(pb)).then((*pa).cmp(&*pb))
                }
                (false, false) => (*pa.add(1), *pa)
                    .cmp(&(*pb.add(1), *pb))
                    .then_with(|| enter(pa.add(2), pb.add(2), fun_captures(*pa), exact)),
                (x, y) => x.cmp(&y),
            }
        },
        5 => unsafe {
            let (na, nb) = ((*pa >> 8) as usize, (*pb >> 8) as usize);
            na.cmp(&nb)
                .then_with(|| enter(pa.add(1), pb.add(1), na, exact))
        },
        6 => unsafe {
            let (na, nb) = ((*pa >> 8) as usize, (*pb >> 8) as usize);
            na.cmp(&nb).then_with(|| {
                enter(pa.add(1 + na), pb.add(1 + na), na, exact);
                enter(pa.add(1), pb.add(1), na, true)
            })
        },
        9 => unsafe { bin_bytes_unguarded(a).cmp(bin_bytes_unguarded(b)) },
        _ => Equal,
    }
}

fn compare_numbers(a: u64, b: u64, exact: bool) -> std::cmp::Ordering {
    match (is_int_term(a), is_int_term(b)) {
        (true, true) => int_cmp_exact(a, b).cmp(&0),
        (true, false) if exact => std::cmp::Ordering::Less,
        (false, true) if exact => std::cmp::Ordering::Greater,
        (true, false) => compare_int_float(a, num_val(b)),
        (false, true) => compare_int_float(b, num_val(a)).reverse(),
        (false, false) if exact => num_val(a).total_cmp(&num_val(b)),
        (false, false) => num_val(a)
            .partial_cmp(&num_val(b))
            .unwrap_or(std::cmp::Ordering::Equal),
    }
}

/// A float at or above 2^53 is an integer, and the conversion of an integer
/// that large to a float loses digits. So the comparison is between integers.
fn compare_int_float(i: u64, f: f64) -> std::cmp::Ordering {
    if f.abs() < 9007199254740992.0 {
        return num_val(i).partial_cmp(&f).unwrap();
    }
    let (neg, mag) = int_mag(i).unwrap();
    if neg != (f < 0.0) {
        return neg.cmp(&(f < 0.0)).reverse();
    }
    let c = bigint::mag_cmp(&mag, &bigint::f64_to_mag(f.abs()));
    if neg {
        c.reverse()
    } else {
        c
    }
}

/// `=:=`
#[no_mangle]
pub extern "C" fn mana_rt_eq_exact(a: u64, b: u64) -> i64 {
    equal_terms(a, b, true) as i64
}

/// `==`. An integer and a float are equal by value, but not as keys of a map.
#[no_mangle]
pub extern "C" fn mana_rt_equal(a: u64, b: u64) -> i64 {
    equal_terms(a, b, false) as i64
}

#[inline]
fn equal_terms(a: u64, b: u64, exact: bool) -> bool {
    if a == b {
        return true;
    }
    if !may_hold_same(a, b) {
        return !exact && equal_numbers(a, b);
    }
    let mut walk = Walk::new(&a, &b, exact);
    while let Some((a, b)) = walk.next() {
        if !equal_heads(a, b, &mut walk) {
            return false;
        }
    }
    true
}

/// False for two different words if one is an immediate or the tags differ.
#[inline]
fn may_hold_same(a: u64, b: u64) -> bool {
    let tag = a & TAG_MASK;
    tag == b & TAG_MASK && matches!(tag, TAG_CONS | TAG_BOXED)
}

fn equal_numbers(a: u64, b: u64) -> bool {
    type_rank(a) == 0 && type_rank(b) == 0 && compare_numbers(a, b, false).is_eq()
}

/// Whether `a` and `b` hold the same themselves. `walk` gets the terms in them.
fn equal_heads(a: u64, b: u64, walk: &mut Walk) -> bool {
    let exact = walk.now.exact;
    if !may_hold_same(a, b) {
        return !exact && equal_numbers(a, b);
    }
    let (pa, pb) = ((a & !TAG_MASK) as *const u64, (b & !TAG_MASK) as *const u64);
    let mut enter = |first: usize, len: usize, exact: bool| {
        let (a, b) = unsafe { (pa.add(first), pb.add(first)) };
        walk.enter(a, b, len, exact);
        true
    };
    if a & TAG_MASK == TAG_CONS {
        return enter(0, 2, exact);
    }
    unsafe {
        let (ha, hb) = (*pa, *pb);
        let bin_kind = |h: u64| matches!(h & 0xff, KIND_BIN | KIND_SUBBIN);
        if bin_kind(ha) || bin_kind(hb) {
            return bin_kind(ha)
                && bin_kind(hb)
                && bin_bytes_unguarded(a) == bin_bytes_unguarded(b);
        }
        if ha != hb {
            return !exact && equal_numbers(a, b);
        }
        match ha & 0xff {
            KIND_FLOAT if exact => *pa.add(1) == *pb.add(1),
            KIND_FLOAT => equal_numbers(a, b),
            KIND_TUPLE => enter(1, (ha >> 8) as usize, exact),
            // The keys decide the shape of a tree, so equal maps have the same nodes.
            KIND_MAP | KIND_MAP_TREE | KIND_MAP_NODE => {
                let end = 1 + payload_words(ha);
                if exact {
                    return enter(1, end - 1, true);
                }
                let values = match ha & 0xff {
                    KIND_MAP => 1 + (ha >> 8) as usize,
                    _ => first_value(pa),
                };
                enter(values, end - values, false);
                enter(1, values - 1, true)
            }
            KIND_FUN => {
                (ha & FUN_EXTERNAL != 0 || *pa.add(1) == *pb.add(1))
                    && enter(2, fun_captures(ha), exact)
            }
            KIND_BIGNUM => (1..=(ha >> 9) as usize).all(|i| *pa.add(i) == *pb.add(i)),
            _ => false,
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_setelement(ctx: *mut ProcCtx, i: u64, tup: u64, v: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if i & TAG_MASK != TAG_SMALL || tup & TAG_MASK != TAG_BOXED || tup == 0 {
        return raise_badarg(ctx);
    }
    let idx = (i as i64) >> 3;
    unsafe {
        let p = tup as *const u64;
        let header = *p;
        if header & 0xff != KIND_TUPLE {
            return raise_badarg(ctx);
        }
        let n = (header >> 8) as i64;
        if idx < 1 || idx > n {
            return raise_badarg(ctx);
        }
        let frame = [0u64, 2, tup, v];
        let saved = ctx.roots_head;
        let mut fr = frame;
        fr[0] = saved;
        ctx.roots_head = fr.as_mut_ptr() as u64;
        let newp = alloc_nursery(ctx, 1 + n as usize);
        ctx.roots_head = saved;
        let (tup, v) = (fr[2], fr[3]);
        std::ptr::copy_nonoverlapping(tup as *const u64, newp, 1 + n as usize);
        *newp.add(idx as usize) = v;
        newp as u64
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_length(ctx: *mut ProcCtx, list: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut n: i64 = 0;
    let mut t = list;
    loop {
        if t == NIL {
            return ((n as u64) << 3) | TAG_SMALL;
        }
        if t & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        n += 1;
        t = unsafe { *((t & !TAG_MASK) as *const u64).add(1) };
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_append(ctx: *mut ProcCtx, left: u64, right: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if left == NIL {
        return right;
    }
    let mut n = 0usize;
    let mut t = left;
    while t != NIL {
        if t & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        n += 1;
        t = unsafe { *((t & !TAG_MASK) as *const u64).add(1) };
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, left, right];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let block = alloc_nursery(ctx, 2 * n);
    ctx.roots_head = saved;
    let (left, right) = (fr[2], fr[3]);
    unsafe {
        let mut src = left;
        let mut out = block;
        for i in 0..n {
            let p = (src & !TAG_MASK) as *const u64;
            *out = *p;
            let next = out.add(2);
            *out.add(1) = if i == n - 1 {
                right
            } else {
                next as u64 | TAG_CONS
            };
            src = *p.add(1);
            out = next;
        }
    }
    block as u64 | TAG_CONS
}

#[no_mangle]
pub extern "C" fn mana_rt_subtract(ctx: *mut ProcCtx, left: u64, right: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut rem: Vec<u64> = Vec::new();
    let mut t = right;
    while t != NIL {
        if t & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (t & !TAG_MASK) as *const u64;
        unsafe {
            rem.push(*p);
            t = *p.add(1);
        }
    }
    let mut kept: Vec<u64> = Vec::new();
    let mut t = left;
    while t != NIL {
        if t & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (t & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if let Some(pos) = rem.iter().position(|&r| mana_rt_eq_exact(r, h) == 1) {
            rem.remove(pos);
        } else {
            kept.push(h);
        }
        t = unsafe { *p.add(1) };
    }
    if kept.is_empty() {
        return NIL;
    }
    let saved = ctx.roots_head;
    let mut fr: Vec<u64> = Vec::with_capacity(2 + kept.len());
    fr.push(saved);
    fr.push(kept.len() as u64);
    fr.extend_from_slice(&kept);
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let block = alloc_nursery(ctx, 2 * kept.len());
    ctx.roots_head = saved;
    unsafe {
        for (i, _) in kept.iter().enumerate() {
            let cell = block.add(2 * i);
            *cell = fr[2 + i];
            *cell.add(1) = if i == kept.len() - 1 {
                NIL
            } else {
                cell.add(2) as u64 | TAG_CONS
            };
        }
    }
    block as u64 | TAG_CONS
}

#[no_mangle]
pub extern "C" fn mana_rt_lists_reverse(ctx: *mut ProcCtx, l: u64, acc0: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, l, acc0];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    while fr[2] != NIL {
        if fr[2] & TAG_MASK != TAG_CONS {
            ctx.roots_head = saved;
            return raise_badarg(ctx);
        }
        let cell = alloc_nursery(ctx, 2);
        let p = (fr[2] & !TAG_MASK) as *const u64;
        unsafe {
            *cell = *p;
            *cell.add(1) = fr[3];
            fr[2] = *p.add(1);
        }
        fr[3] = cell as u64 | TAG_CONS;
    }
    ctx.roots_head = saved;
    fr[3]
}

#[no_mangle]
pub extern "C" fn mana_rt_lists_member(ctx: *mut ProcCtx, x: u64, l: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut cur = l;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        unsafe {
            if mana_rt_eq_exact(*p, x) == 1 {
                return known().true_a;
            }
            cur = *p.add(1);
        }
    }
    known().false_a
}

#[no_mangle]
pub extern "C" fn mana_rt_lists_keyfind(
    ctx: *mut ProcCtx,
    key: u64,
    n: u64,
    l: u64,
    mode: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if n & TAG_MASK != TAG_SMALL || (n as i64 >> 3) < 1 {
        return raise_badarg(ctx);
    }
    let idx = (n as i64 >> 3) as u64;
    let mut cur = l;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK == TAG_BOXED && h != 0 {
            let hp = h as *const u64;
            let header = unsafe { *hp };
            if header & 0xff == KIND_TUPLE && header >> 8 >= idx {
                let el = unsafe { *hp.add(idx as usize) };
                if mana_rt_equal(el, key) == 1 {
                    return match mode {
                        KEYFIND_MEMBER => known().true_a,
                        KEYFIND_SEARCH => {
                            let saved = ctx.roots_head;
                            let mut fr = [0u64, 1, h];
                            fr[0] = saved;
                            ctx.roots_head = fr.as_mut_ptr() as u64;
                            let t = alloc_nursery(ctx, 3);
                            ctx.roots_head = saved;
                            unsafe {
                                *t = (2 << 8) | KIND_TUPLE;
                                *t.add(1) = atom_by_name("value");
                                *t.add(2) = fr[2];
                            }
                            t as u64
                        }
                        _ => h,
                    };
                }
            }
        }
        cur = unsafe { *p.add(1) };
    }
    known().false_a
}

/// A tuple of the words that `fill` writes. It gets the new elements and the
/// roots `terms`, in their order.
fn build_tuple(
    ctx: &mut ProcCtx,
    len: usize,
    terms: &[u64],
    fill: impl FnOnce(&mut [u64], &dyn Fn(usize) -> u64),
) -> u64 {
    let mut roots = Roots::new(ctx);
    for &t in terms {
        roots.push(t);
    }
    let p = alloc_nursery(roots.ctx, 1 + len);
    let elems = unsafe {
        *p = ((len as u64) << 8) | KIND_TUPLE;
        std::ptr::write_bytes(p.add(1), 0, len);
        std::slice::from_raw_parts_mut(p.add(1), len)
    };
    fill(elems, &|i| roots.get(i));
    p as u64
}

/// The most elements that BEAM allows.
const MAX_TUPLE: i64 = (1 << 24) - 1;

fn tuple_index(t: u64, max: usize) -> Option<usize> {
    small_int(t)
        .and_then(|i| usize::try_from(i).ok())
        .filter(|&i| (1..=max).contains(&i))
}

#[no_mangle]
pub extern "C" fn mana_rt_insert_element(ctx: *mut ProcCtx, index: u64, tuple: u64, v: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(n) = tuple_elems(tuple).map(<[u64]>::len) else {
        return raise_badarg(ctx);
    };
    let Some(at) = tuple_index(index, n + 1).map(|i| i - 1) else {
        return raise_badarg(ctx);
    };
    build_tuple(ctx, n + 1, &[tuple, v], |out, root| {
        let old = tuple_elems(root(0)).unwrap();
        out[..at].copy_from_slice(&old[..at]);
        out[at] = root(1);
        out[at + 1..].copy_from_slice(&old[at..]);
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_append_element(ctx: *mut ProcCtx, tuple: u64, v: u64) -> u64 {
    match tuple_elems(tuple) {
        Some(elems) => {
            let index = ((elems.len() as u64 + 1) << 3) | TAG_SMALL;
            mana_rt_insert_element(ctx, index, tuple, v)
        }
        None => raise_badarg(unsafe { &mut *ctx }),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_delete_element(ctx: *mut ProcCtx, index: u64, tuple: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(n) = tuple_elems(tuple).map(<[u64]>::len) else {
        return raise_badarg(ctx);
    };
    let Some(at) = tuple_index(index, n).map(|i| i - 1) else {
        return raise_badarg(ctx);
    };
    build_tuple(ctx, n - 1, &[tuple], |out, root| {
        let old = tuple_elems(root(0)).unwrap();
        out[..at].copy_from_slice(&old[..at]);
        out[at..].copy_from_slice(&old[at + 1..]);
    })
}

/// `init` is a list of `{Position, Value}`.
#[no_mangle]
pub extern "C" fn mana_rt_make_tuple(ctx: *mut ProcCtx, arity: u64, v: u64, init: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let arity = small_int(arity).filter(|n| (0..=MAX_TUPLE).contains(n));
    let (Some(n), Some(init)) = (arity, list_elems(init)) else {
        return raise_badarg(ctx);
    };
    let n = n as usize;
    let valid = init
        .iter()
        .all(|&t| matches!(tuple_elems(t), Some(&[at, _]) if tuple_index(at, n).is_some()));
    if !valid {
        return raise_badarg(ctx);
    }
    let terms: Vec<u64> = std::iter::once(v).chain(init).collect();
    build_tuple(ctx, n, &terms, |out, root| {
        out.fill(root(0));
        for i in 1..terms.len() {
            if let Some(&[at, v]) = tuple_elems(root(i)) {
                out[(at >> 3) as usize - 1] = v;
            }
        }
    })
}

/// `erlang:is_record/2`
#[no_mangle]
pub extern "C" fn mana_rt_is_record2(ctx: *mut ProcCtx, t: u64, tag: u64) -> u64 {
    if tag & TAG_MASK != TAG_ATOM {
        return raise_badarg(unsafe { &mut *ctx });
    }
    let k = known();
    match tuple_elems(t) {
        Some([first, ..]) if *first == tag => k.true_a,
        _ => k.false_a,
    }
}

/// `erlang:size/1` of a tuple or a binary.
#[no_mangle]
pub extern "C" fn mana_rt_size(ctx: *mut ProcCtx, t: u64) -> u64 {
    match tuple_elems(t)
        .map(<[u64]>::len)
        .or(bin_parts(t).map(|p| p.1))
    {
        Some(n) => ((n as u64) << 3) | TAG_SMALL,
        None => raise_badarg(unsafe { &mut *ctx }),
    }
}

/// `erts_debug:same/2`
#[no_mangle]
pub extern "C" fn mana_rt_same(_: *mut ProcCtx, a: u64, b: u64) -> u64 {
    bool_term(a == b)
}

/// `erts_debug:flat_size/1`: the words on the heap without sharing.
#[no_mangle]
pub extern "C" fn mana_rt_flat_size(_: *mut ProcCtx, t: u64) -> u64 {
    let mut words = 0;
    let mut todo = vec![t];
    while let Some(t) = todo.pop() {
        if is_immediate(t) {
            continue;
        }
        if t & TAG_MASK == TAG_CONS {
            let p = (t & !TAG_MASK) as *const u64;
            words += 2;
            todo.extend(unsafe { [*p, *p.add(1)] });
            continue;
        }
        let p = t as *mut u64;
        words += 1 + payload_words(unsafe { *p });
        unsafe { scan_fields(p, false, &mut |slot| todo.push(*slot)) };
    }
    ((words as u64) << 3) | TAG_SMALL
}
