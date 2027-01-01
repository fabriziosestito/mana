use super::*;

pub(crate) fn map_key_cmp(a: u64, b: u64) -> std::cmp::Ordering {
    if let (Some((pa, la)), Some((pb, lb))) = (bin_parts(a), bin_parts(b)) {
        let (x, y) = unsafe {
            (
                std::slice::from_raw_parts(pa, la),
                std::slice::from_raw_parts(pb, lb),
            )
        };
        return x.cmp(y);
    }
    compare_terms(a, b, true)
}

pub(crate) fn map_parts(m: u64) -> Option<(*mut u64, usize)> {
    if m & TAG_MASK != TAG_BOXED || m == 0 {
        return None;
    }
    let p = m as *mut u64;
    let header = unsafe { *p };
    if header & 0xff != KIND_MAP {
        return None;
    }
    Some((p, (header >> 8) as usize))
}

pub(crate) fn map_index(p: *const u64, n: usize, key: u64) -> Result<usize, usize> {
    let keys = unsafe { std::slice::from_raw_parts(p.add(1), n) };
    if n <= 64 {
        if let Some(i) = keys.iter().position(|&k| k == key) {
            return Ok(i);
        }
    }
    keys.binary_search_by(|&k| map_key_cmp(k, key))
}

#[no_mangle]
pub extern "C" fn mana_rt_map_norm(m: u64) -> u64 {
    let Some((p, n)) = map_parts(m) else { return m };
    unsafe {
        let mut pairs: Vec<(u64, u64)> =
            (0..n).map(|i| (*p.add(1 + i), *p.add(1 + n + i))).collect();
        pairs.sort_by(|a, b| map_key_cmp(a.0, b.0));
        let mut out: Vec<(u64, u64)> = Vec::with_capacity(n);
        for pair in pairs {
            if let Some(last) = out.last_mut() {
                if map_key_cmp(last.0, pair.0) == std::cmp::Ordering::Equal {
                    *last = pair;
                    continue;
                }
            }
            out.push(pair);
        }
        let m2 = out.len();
        *p = ((m2 as u64) << 8) | KIND_MAP;
        for (i, (k, v)) in out.iter().enumerate() {
            *p.add(1 + i) = *k;
            *p.add(1 + m2 + i) = *v;
        }
    }
    m
}

#[no_mangle]
pub extern "C" fn mana_rt_map_pat_get(m: u64, key: u64) -> u64 {
    let Some((p, n)) = map_parts(m) else {
        return EXC_SENTINEL;
    };
    match map_index(p, n, key) {
        Ok(i) => unsafe { *p.add(1 + n + i) },
        Err(_) => EXC_SENTINEL,
    }
}

pub(crate) fn raise_map_err(ctx: &mut ProcCtx, tag_is_badmap: bool, culprit: u64) -> u64 {
    let tag = if tag_is_badmap { "badmap" } else { "badkey" };
    raise_pair(ctx, atom_by_name(tag), culprit)
}

#[no_mangle]
pub extern "C" fn mana_rt_raise_badmap(ctx: *mut ProcCtx, culprit: u64) -> u64 {
    raise_map_err(unsafe { &mut *ctx }, true, culprit)
}

/// Raises the error `{Tag, Culprit}`.
pub(crate) fn raise_pair(ctx: &mut ProcCtx, tag: u64, culprit: u64) -> u64 {
    let p = mana_rt_alloc_reason(ctx, 3, 0);
    unsafe {
        *p = (2 << 8) | KIND_TUPLE;
        *p.add(1) = tag;
        *p.add(2) = culprit;
    }
    ctx.exc_class = atom_error();
    ctx.exc_reason = p as u64;
    EXC_SENTINEL
}

#[no_mangle]
pub extern "C" fn mana_rt_map_put(ctx: *mut ProcCtx, key: u64, val: u64, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, n)) = map_parts(m) else {
        return raise_map_err(ctx, true, m);
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 3, key, val, m];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let newp = alloc_nursery(ctx, 1 + 2 * (n + 1));
    ctx.roots_head = saved;
    let (key, val, m) = (fr[2], fr[3], fr[4]);
    let (p, n) = map_parts(m).unwrap();
    unsafe {
        match map_index(p, n, key) {
            Ok(i) => {
                std::ptr::copy_nonoverlapping(p, newp, 1 + 2 * n);
                *newp.add(1 + n + i) = val;
            }
            Err(pos) => {
                *newp = (((n + 1) as u64) << 8) | KIND_MAP;
                for i in 0..pos {
                    *newp.add(1 + i) = *p.add(1 + i);
                    *newp.add(1 + (n + 1) + i) = *p.add(1 + n + i);
                }
                *newp.add(1 + pos) = key;
                *newp.add(1 + (n + 1) + pos) = val;
                for i in pos..n {
                    *newp.add(1 + i + 1) = *p.add(1 + i);
                    *newp.add(1 + (n + 1) + i + 1) = *p.add(1 + n + i);
                }
            }
        }
    }
    newp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_map_get(ctx: *mut ProcCtx, key: u64, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((p, n)) = map_parts(m) else {
        return raise_map_err(ctx, true, m);
    };
    match map_index(p, n, key) {
        Ok(i) => unsafe { *p.add(1 + n + i) },
        Err(_) => {
            raise_map_err(ctx, false, key);
            note_error_site(ctx, "maps", "get", &[key, m]);
            EXC_SENTINEL
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_map_remove(ctx: *mut ProcCtx, key: u64, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((p0, n)) = map_parts(m) else {
        return raise_map_err(ctx, true, m);
    };
    let Ok(idx) = map_index(p0, n, key) else {
        return m;
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, m];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let newp = alloc_nursery(ctx, 1 + 2 * (n - 1));
    ctx.roots_head = saved;
    let m = fr[2];
    let (p, n) = map_parts(m).unwrap();
    unsafe {
        *newp = (((n - 1) as u64) << 8) | KIND_MAP;
        let mut j = 0;
        for i in 0..n {
            if i == idx {
                continue;
            }
            *newp.add(1 + j) = *p.add(1 + i);
            *newp.add(1 + (n - 1) + j) = *p.add(1 + n + i);
            j += 1;
        }
    }
    newp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_map_from_list(ctx: *mut ProcCtx, list: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut n = 0usize;
    let mut t = list;
    while t != NIL {
        if t & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (t & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK != TAG_BOXED || h == 0 {
            return raise_badarg(ctx);
        }
        let hh = unsafe { *(h as *const u64) };
        if hh & 0xff != KIND_TUPLE || (hh >> 8) != 2 {
            return raise_badarg(ctx);
        }
        n += 1;
        t = unsafe { *p.add(1) };
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, list];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let newp = alloc_nursery(ctx, 1 + 2 * n);
    ctx.roots_head = saved;
    let list = fr[2];
    unsafe {
        *newp = ((n as u64) << 8) | KIND_MAP;
        let mut t = list;
        let mut i = 0;
        while t != NIL {
            let p = (t & !TAG_MASK) as *const u64;
            let tup = *p as *const u64;
            *newp.add(1 + i) = *tup.add(1);
            *newp.add(1 + n + i) = *tup.add(2);
            i += 1;
            t = *p.add(1);
        }
    }
    mana_rt_map_norm(newp as u64)
}

/// `maps:update/3`. The stacktrace of a map update has no such frame.
#[no_mangle]
pub extern "C" fn mana_rt_maps_update(ctx: *mut ProcCtx, key: u64, val: u64, m: u64) -> u64 {
    let updated = mana_rt_map_update_exact(ctx, key, val, m);
    if updated == EXC_SENTINEL && map_parts(m).is_some() {
        note_error_site(unsafe { &mut *ctx }, "maps", "update", &[key, val, m]);
    }
    updated
}

#[no_mangle]
pub extern "C" fn mana_rt_map_update_exact(ctx: *mut ProcCtx, key: u64, val: u64, m: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let Some((p, n)) = map_parts(m) else {
        return raise_map_err(ctxr, true, m);
    };
    let Ok(i) = map_index(p, n, key) else {
        return raise_map_err(ctxr, false, key);
    };
    let saved = ctxr.roots_head;
    let mut fr = [0u64, 2, val, m];
    fr[0] = saved;
    ctxr.roots_head = fr.as_mut_ptr() as u64;
    let newp = alloc_nursery(ctxr, 1 + 2 * n);
    ctxr.roots_head = saved;
    let (val, m) = (fr[2], fr[3]);
    let (p, _) = map_parts(m).unwrap();
    unsafe {
        std::ptr::copy_nonoverlapping(p, newp, 1 + 2 * n);
        *newp.add(1 + n + i) = val;
    }
    newp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_map_is_key(ctx: *mut ProcCtx, key: u64, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((p, n)) = map_parts(m) else {
        return raise_map_err(ctx, true, m);
    };
    if map_index(p, n, key).is_ok() {
        known().true_a
    } else {
        known().false_a
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_map_merge(ctx: *mut ProcCtx, m1: u64, m2: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, n1)) = map_parts(m1) else {
        return raise_map_err(ctx, true, m1);
    };
    let Some((_, n2)) = map_parts(m2) else {
        return raise_map_err(ctx, true, m2);
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, m1, m2];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let newp = alloc_nursery(ctx, 1 + 2 * (n1 + n2));
    ctx.roots_head = saved;
    let (m1, m2) = (fr[2], fr[3]);
    let (p1, n1) = map_parts(m1).unwrap();
    let (p2, n2) = map_parts(m2).unwrap();
    unsafe {
        let (mut i, mut j, mut o) = (0usize, 0usize, 0usize);
        let total = n1 + n2;
        let put = |newp: *mut u64, o: usize, k: u64, v: u64| {
            *newp.add(1 + o) = k;
            *newp.add(1 + total + o) = v;
        };
        while i < n1 && j < n2 {
            let (k1, k2) = (*p1.add(1 + i), *p2.add(1 + j));
            match map_key_cmp(k1, k2) {
                std::cmp::Ordering::Less => {
                    put(newp, o, k1, *p1.add(1 + n1 + i));
                    i += 1;
                }
                std::cmp::Ordering::Greater => {
                    put(newp, o, k2, *p2.add(1 + n2 + j));
                    j += 1;
                }
                std::cmp::Ordering::Equal => {
                    put(newp, o, k2, *p2.add(1 + n2 + j));
                    i += 1;
                    j += 1;
                }
            }
            o += 1;
        }
        while i < n1 {
            put(newp, o, *p1.add(1 + i), *p1.add(1 + n1 + i));
            i += 1;
            o += 1;
        }
        while j < n2 {
            put(newp, o, *p2.add(1 + j), *p2.add(1 + n2 + j));
            j += 1;
            o += 1;
        }
        if o < total {
            for idx in 0..o {
                let v = *newp.add(1 + total + idx);
                *newp.add(1 + o + idx) = v;
            }
        }
        *newp = ((o as u64) << 8) | KIND_MAP;
    }
    newp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_map_keys(ctx: *mut ProcCtx, m: u64, vals: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, n)) = map_parts(m) else {
        return raise_map_err(ctx, true, m);
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, m, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    for i in (0..n).rev() {
        let cell = alloc_nursery(ctx, 2);
        let (p, _) = map_parts(fr[2]).unwrap();
        let item = unsafe {
            if vals != 0 {
                *p.add(1 + n + i)
            } else {
                *p.add(1 + i)
            }
        };
        unsafe {
            *cell = item;
            *cell.add(1) = fr[3];
        }
        fr[3] = cell as u64 | TAG_CONS;
    }
    ctx.roots_head = saved;
    fr[3]
}

#[no_mangle]
pub extern "C" fn mana_rt_map_take(ctx: *mut ProcCtx, key: u64, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if map_parts(m).is_none() {
        return raise_map_err(ctx, true, m);
    }
    let v = mana_rt_map_pat_get(m, key);
    if v == EXC_SENTINEL {
        return atom_error();
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 3, key, m, v];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let removed = mana_rt_map_remove(ctx as *mut ProcCtx, fr[2], fr[3]);
    if removed == EXC_SENTINEL {
        ctx.roots_head = saved;
        return EXC_SENTINEL;
    }
    fr[3] = removed;
    let t = alloc_nursery(ctx, 3);
    ctx.roots_head = saved;
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = fr[4];
        *t.add(2) = fr[3];
    }
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_maps_update_with(ctx: *mut ProcCtx, key: u64, fun: u64, m: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let Some((p, n)) = map_parts(m) else {
        return raise_map_err(ctxr, true, m);
    };
    if fun_arity(fun) != Some(1) {
        return raise_badarg(ctxr);
    }
    if map_index(p, n, key).is_err() {
        return raise_map_err(ctxr, false, key);
    }
    let old = mana_rt_map_pat_get(m, key);
    let saved = ctxr.roots_head;
    let mut fr = [0u64, 4, key, m, fun, old];
    fr[0] = saved;
    ctxr.roots_head = fr.as_mut_ptr() as u64;
    let c1 = alloc_nursery(ctxr, 2);
    unsafe {
        *c1 = fr[5];
        *c1.add(1) = NIL;
    }
    let newv = mana_rt_apply_fun(ctx, fr[4], c1 as u64 | TAG_CONS);
    if newv == EXC_SENTINEL {
        ctxr.roots_head = saved;
        return EXC_SENTINEL;
    }
    let key2 = fr[2];
    let m2 = fr[3];
    ctxr.roots_head = saved;
    mana_rt_map_put(ctx, key2, newv, m2)
}

#[no_mangle]
pub extern "C" fn mana_rt_maps_update_with4(
    ctx: *mut ProcCtx,
    key: u64,
    fun: u64,
    init: u64,
    m: u64,
) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let Some((p, n)) = map_parts(m) else {
        return raise_map_err(ctxr, true, m);
    };
    if fun_arity(fun) != Some(1) {
        return raise_badarg(ctxr);
    }
    if map_index(p, n, key).is_err() {
        return mana_rt_map_put(ctx, key, init, m);
    }
    mana_rt_maps_update_with(ctx, key, fun, m)
}

#[no_mangle]
pub extern "C" fn mana_rt_maps_with(ctx: *mut ProcCtx, keys: u64, m: u64, keep: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let Some((_, _)) = map_parts(m) else {
        return raise_map_err(ctxr, true, m);
    };
    if keys != NIL && keys & TAG_MASK != TAG_CONS {
        return raise_badarg(ctxr);
    }
    let mut end = keys;
    while end & TAG_MASK == TAG_CONS {
        end = unsafe { *((end & !TAG_MASK) as *const u64).add(1) };
    }
    if end != NIL {
        return raise_atom(ctxr, b"function_clause");
    }
    let saved = ctxr.roots_head;
    let mut fr = [0u64, 3, m, NIL, keys];
    fr[0] = saved;
    ctxr.roots_head = fr.as_mut_ptr() as u64;
    let mut acc = {
        let e = alloc_nursery(ctxr, 1);
        unsafe { *e = KIND_MAP };
        e as u64
    };
    fr[3] = acc;
    let n = map_parts(fr[2]).unwrap().1;
    for i in 0..n {
        let (p, _) = map_parts(fr[2]).unwrap();
        let (k, v) = unsafe { (*p.add(1 + i), *p.add(1 + n + i)) };
        let mut matched = false;
        let mut cur = fr[4];
        while !matched && cur & TAG_MASK == TAG_CONS {
            let p = (cur & !TAG_MASK) as *const u64;
            matched = mana_rt_eq_exact(unsafe { *p }, k) == 1;
            cur = unsafe { *p.add(1) };
        }
        let include = if keep != 0 { matched } else { !matched };
        if include {
            let r = mana_rt_map_put(ctx, k, v, fr[3]);
            if r == EXC_SENTINEL {
                ctxr.roots_head = saved;
                return EXC_SENTINEL;
            }
            fr[3] = r;
        }
    }
    acc = fr[3];
    ctxr.roots_head = saved;
    acc
}

#[no_mangle]
pub extern "C" fn mana_rt_maps_merge_with(ctx: *mut ProcCtx, fun: u64, m1: u64, m2: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if fun_arity(fun) != Some(3) {
        return raise_badarg(ctx);
    }
    if map_parts(m1).is_none() {
        return raise_map_err(ctx, true, m1);
    }
    if map_parts(m2).is_none() {
        return raise_map_err(ctx, true, m2);
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 3, fun, m1, m2];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let n2 = map_parts(fr[4]).unwrap().1;
    for i in 0..n2 {
        let (p2, _) = map_parts(fr[4]).unwrap();
        let (k, v2) = unsafe { (*p2.add(1 + i), *p2.add(1 + n2 + i)) };
        let existing = mana_rt_map_pat_get(fr[3], k);
        let newv = if existing == EXC_SENTINEL {
            v2
        } else {
            let mut fr2 = [0u64, 3, k, existing, v2];
            fr2[0] = ctx.roots_head;
            ctx.roots_head = fr2.as_mut_ptr() as u64;
            let c = alloc_nursery(ctx, 6);
            ctx.roots_head = fr2[0];
            unsafe {
                *c = fr2[2];
                *c.add(1) = c.add(2) as u64 | TAG_CONS;
                *c.add(2) = fr2[3];
                *c.add(3) = c.add(4) as u64 | TAG_CONS;
                *c.add(4) = fr2[4];
                *c.add(5) = NIL;
            }
            let r = mana_rt_apply_fun(ctx as *mut ProcCtx, fr[2], c as u64 | TAG_CONS);
            if r == EXC_SENTINEL {
                ctx.roots_head = saved;
                return EXC_SENTINEL;
            }
            r
        };
        let (p2, _) = map_parts(fr[4]).unwrap();
        let k2 = unsafe { *p2.add(1 + i) };
        let merged = mana_rt_map_put(ctx as *mut ProcCtx, k2, newv, fr[3]);
        if merged == EXC_SENTINEL {
            ctx.roots_head = saved;
            return EXC_SENTINEL;
        }
        fr[3] = merged;
    }
    ctx.roots_head = saved;
    fr[3]
}

#[no_mangle]
pub extern "C" fn mana_rt_map_from_keys(ctx: *mut ProcCtx, keys: u64, val: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut n = 0usize;
    let mut t = keys;
    while t & TAG_MASK == TAG_CONS {
        n += 1;
        t = unsafe { *((t & !TAG_MASK) as *const u64).add(1) };
    }
    if t != NIL {
        return raise_badarg(ctx);
    }
    let mut roots = Roots::new(ctx);
    let keys = roots.push(keys);
    let val = roots.push(val);
    let newp = alloc_nursery(roots.ctx, 1 + 2 * n);
    unsafe {
        *newp = ((n as u64) << 8) | KIND_MAP;
        let mut t = roots.get(keys);
        for i in 0..n {
            let p = (t & !TAG_MASK) as *const u64;
            *newp.add(1 + i) = *p;
            *newp.add(1 + n + i) = roots.get(val);
            t = *p.add(1);
        }
    }
    mana_rt_map_norm(newp as u64)
}

/// The entries that one call of an iterator converts.
const ITERATOR_CHUNK: usize = 32;

/// `erts_internal:map_next/3`. `path` is the index of the next entry, or the
/// list of the keys still to visit. With the atom `iterator` as `acc` the
/// result is `{K, V, Next}` or `none`, where `Next` is another such tuple,
/// `none`, or `[Path | Map]`. With a list, the entries are put before it.
#[no_mangle]
pub extern "C" fn mana_rt_map_next(ctx: *mut ProcCtx, path: u64, m: u64, acc: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, n)) = map_parts(m) else {
        return raise_badarg(ctx);
    };
    let iterator = acc & TAG_MASK == TAG_ATOM && atom_bytes(acc) == b"iterator";
    let entry = |m: u64, i: usize| unsafe {
        let (p, n) = map_parts(m).unwrap();
        (*p.add(1 + i), *p.add(1 + n + i))
    };
    let put = |t: *mut u64, (k, v): (u64, u64), next: u64| unsafe {
        *t = (3 << 8) | KIND_TUPLE;
        *t.add(1) = k;
        *t.add(2) = v;
        *t.add(3) = next;
    };
    if iterator && path == NIL {
        return atom_intern(b"none");
    }
    let mut roots = Roots::new(ctx);
    let (path, m, acc) = (roots.push(path), roots.push(m), roots.push(acc));
    if iterator && roots.get(path) & TAG_MASK == TAG_CONS {
        let key = |roots: &Roots| unsafe { *((roots.get(path) & !TAG_MASK) as *const u64) };
        let (p, _) = map_parts(roots.get(m)).unwrap();
        let Ok(i) = map_index(p, n, key(&roots)) else {
            return raise_badarg(roots.ctx);
        };
        let t = alloc_nursery(roots.ctx, 6);
        unsafe {
            *t.add(4) = *((roots.get(path) & !TAG_MASK) as *const u64).add(1);
            *t.add(5) = roots.get(m);
            put(t, entry(roots.get(m), i), t.add(4) as u64 | TAG_CONS);
        }
        return t as u64;
    }
    let first = roots.get(path) as i64 >> 3;
    if roots.get(path) & TAG_MASK != TAG_SMALL || !(0..=n as i64).contains(&first) {
        return raise_badarg(roots.ctx);
    }
    let first = first as usize;
    if first == n {
        return if iterator {
            atom_intern(b"none")
        } else {
            roots.get(acc)
        };
    }
    if iterator {
        let count = (n - first).min(ITERATOR_CHUNK);
        let end = first + count;
        let rest_words = if end < n { 2 } else { 0 };
        let t = alloc_nursery(roots.ctx, 4 * count + rest_words);
        let m = roots.get(m);
        unsafe {
            let rest = t.add(4 * count);
            if end < n {
                *rest = ((end as u64) << 3) | TAG_SMALL;
                *rest.add(1) = m;
            }
            for i in 0..count {
                let next = if i + 1 < count {
                    t.add(4 * (i + 1)) as u64
                } else if end < n {
                    rest as u64 | TAG_CONS
                } else {
                    atom_intern(b"none")
                };
                put(t.add(4 * i), entry(m, first + i), next);
            }
        }
        return t as u64;
    }
    let count = n - first;
    let block = alloc_nursery(roots.ctx, 5 * count);
    let (m, acc) = (roots.get(m), roots.get(acc));
    unsafe {
        for i in 0..count {
            let t = block.add(5 * i);
            let (k, v) = entry(m, first + i);
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = k;
            *t.add(2) = v;
            *t.add(3) = t as u64;
            *t.add(4) = if i + 1 < count {
                t.add(5 + 3) as u64 | TAG_CONS
            } else {
                acc
            };
        }
        block.add(3) as u64 | TAG_CONS
    }
}
