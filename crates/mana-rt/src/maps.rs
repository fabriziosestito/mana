use super::*;

/// The order of the keys of a map. `Equal` means `=:=`.
#[inline]
pub(crate) fn map_key_cmp(a: u64, b: u64) -> std::cmp::Ordering {
    if a & TAG_MASK == TAG_SMALL && b & TAG_MASK == TAG_SMALL {
        return (a as i64).cmp(&(b as i64));
    }
    if let Some(order) = unsafe { first_bytes_cmp(a, b) } {
        return order;
    }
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

/// The order of two binaries, if their first eight bytes decide it. Most keys need
/// no more, and a call of `memcmp` takes longer.
#[inline]
unsafe fn first_bytes_cmp(a: u64, b: u64) -> Option<std::cmp::Ordering> {
    if (a | b) & TAG_MASK != TAG_BOXED || a == 0 || b == 0 {
        return None;
    }
    let (p, q) = (a as *const u64, b as *const u64);
    unsafe {
        if *p & 0xff != KIND_BIN || *q & 0xff != KIND_BIN {
            return None;
        }
        let (m, n) = ((*p >> 8) as usize, (*q >> 8) as usize);
        let least = m.min(n);
        if least == 0 {
            return Some(m.cmp(&n));
        }
        // The data starts on a word, so this read stays in its page. The shift
        // drops the bytes behind a short binary.
        let unused = 64 - 8 * least.min(8);
        let word = |p: *const u64| u64::from_be(*p.add(1)) >> unused;
        let order = word(p).cmp(&word(q));
        if order.is_ne() {
            return Some(order);
        }
        (least <= 8).then(|| m.cmp(&n))
    }
}

/// The words and the size of a flat map. A large map is a tree, so code that
/// accepts every map uses `MapRef`.
#[inline]
pub(crate) fn flat_parts(m: u64) -> Option<(*mut u64, usize)> {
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

#[inline]
fn same_word(words: &[u64], word: u64) -> Option<usize> {
    let (first, rest) = words.split_at(words.len().min(8));
    let mut i = 0;
    for &w in first {
        if w == word {
            return Some(i);
        }
        i += 1;
    }
    // Four words at a time, without a branch for each.
    for four in rest.chunks_exact(4) {
        if four.iter().fold(false, |found, &w| found | (w == word)) {
            break;
        }
        i += 4;
    }
    (i..words.len()).find(|&i| words[i] == word)
}

/// The index of a key, or the one that it would have. Keys with the same hash can
/// be more than `MAP_FLAT_MAX`.
pub(crate) fn map_index(p: *const u64, n: usize, key: u64) -> Result<usize, usize> {
    let keys = unsafe { std::slice::from_raw_parts(p.add(1), n) };
    if n <= MAP_FLAT_MAX {
        if let Some(i) = same_word(keys, key) {
            return Ok(i);
        }
    }
    search(keys, key)
}

#[inline(never)]
fn search(keys: &[u64], key: u64) -> Result<usize, usize> {
    keys.binary_search_by(|&k| map_key_cmp(k, key))
}

/// A map in either form. It is stale after a collection.
#[derive(Clone, Copy)]
pub(crate) enum MapRef {
    Flat(*const u64, usize),
    Tree(*const u64),
}

impl MapRef {
    #[inline]
    pub(crate) fn of(t: u64) -> Option<MapRef> {
        if let Some((p, n)) = flat_parts(t) {
            return Some(MapRef::Flat(p, n));
        }
        let is_boxed = t & TAG_MASK == TAG_BOXED && t != 0;
        let p = t as *const u64;
        (is_boxed && unsafe { *p } & 0xff == KIND_MAP_TREE).then_some(MapRef::Tree(p))
    }

    pub(crate) fn size(self) -> usize {
        match self {
            MapRef::Flat(_, n) => n,
            MapRef::Tree(p) => unsafe { tree_size(p) },
        }
    }

    #[inline]
    pub(crate) fn get(self, key: u64) -> Option<u64> {
        unsafe {
            match self {
                MapRef::Flat(p, n) => {
                    let keys = std::slice::from_raw_parts(p.add(1), n);
                    let found = same_word(keys, key).or_else(|| search(keys, key).ok());
                    found.map(|i| *p.add(1 + n + i))
                }
                MapRef::Tree(p) => tree_find(p, key).map(|value| *value),
            }
        }
    }

    /// Calls `f` with every pair, in the order of `maps:to_list/1`.
    pub(crate) fn each_pair(self, f: &mut impl FnMut(u64, u64)) {
        match self {
            MapRef::Flat(p, n) => {
                for i in 0..n {
                    unsafe { f(*p.add(1 + i), *p.add(1 + n + i)) };
                }
            }
            MapRef::Tree(p) => unsafe { each_pair_down(p, 0, f) },
        }
    }

    /// A flat map gives its pairs in the order of the keys, whatever `order` is.
    pub(crate) fn entries(self, order: SlotOrder) -> Entries {
        unsafe {
            match self {
                MapRef::Flat(p, n) => Entries::of_flat(p, n),
                MapRef::Tree(p) => Entries::of_tree(p, order),
            }
        }
    }
}

/// Allocates and keeps `terms` valid.
#[inline]
fn alloc_keeping<const N: usize>(
    ctx: &mut ProcCtx,
    words: usize,
    terms: [&mut u64; N],
) -> *mut u64 {
    let free = (ctx.heap_end as usize).saturating_sub(ctx.heap_top as usize) / 8;
    if words > free {
        return collect_keeping(ctx, words, terms);
    }
    let p = ctx.heap_top;
    ctx.heap_top = unsafe { p.add(words) };
    p
}

#[cold]
fn collect_keeping<const N: usize>(
    ctx: &mut ProcCtx,
    words: usize,
    terms: [&mut u64; N],
) -> *mut u64 {
    let mut roots = Roots::new(ctx);
    roots.extend(terms.iter().map(|t| **t));
    let p = alloc_nursery(roots.ctx, words);
    for (i, term) in terms.into_iter().enumerate() {
        *term = roots.get(i);
    }
    p
}

/// Makes a map from a flat one of any size, whose keys can have any order and
/// duplicates. The last of equal keys wins.
#[no_mangle]
pub extern "C" fn mana_rt_map_norm(ctx: *mut ProcCtx, m: u64) -> u64 {
    let Some((p, n)) = flat_parts(m) else {
        return m;
    };
    if n > MAP_FLAT_MAX {
        return build_from_flat(unsafe { &mut *ctx }, m);
    }
    unsafe {
        let mut pairs: smallvec::SmallVec<[(u64, u64); MAP_FLAT_MAX]> =
            (0..n).map(|i| (*p.add(1 + i), *p.add(1 + n + i))).collect();
        pairs.sort_by(|a, b| map_key_cmp(a.0, b.0));
        pairs.dedup_by(|next, last| {
            let same = map_key_cmp(last.0, next.0).is_eq();
            if same {
                *last = *next;
            }
            same
        });
        let n = pairs.len();
        *p = (n as u64) << 8 | KIND_MAP;
        for (i, &(k, v)) in pairs.iter().enumerate() {
            *p.add(1 + i) = k;
            *p.add(1 + n + i) = v;
        }
    }
    m
}

fn build_from_flat(ctx: &mut ProcCtx, mut m: u64) -> u64 {
    let (p, n) = flat_parts(m).expect("a flat map");
    let keys = unsafe { std::slice::from_raw_parts(p.add(1), n) };
    let build = Build::plan(keys.iter().copied());
    let to = alloc_keeping(ctx, build.words, [&mut m]);
    let p = m as *const u64;
    unsafe { build.write(|i| (*p.add(1 + i), *p.add(1 + n + i)), to) }
}

/// The tree of a map literal, whose constant pairs are in `flat`. Its keys are not
/// equal and are more than `MAP_FLAT_MAX`. The tree is never freed.
#[no_mangle]
pub extern "C" fn mana_rt_map_literal(cache: *const AtomicU64, flat: u64) -> u64 {
    static BUILDING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let cache = unsafe { &*cache };
    let _building = BUILDING.lock().unwrap();
    let built = cache.load(Ordering::Acquire);
    if built != 0 {
        return built;
    }
    let (p, n) = flat_parts(flat).expect("the pairs of a literal");
    let keys = unsafe { std::slice::from_raw_parts(p.add(1), n) };
    let build = Build::plan(keys.iter().copied());
    let to = alloc_space(build.words);
    let map = unsafe { build.write(|i| (*p.add(1 + i), *p.add(1 + n + i)), to) };
    cache.store(map, Ordering::Release);
    map
}

#[no_mangle]
pub extern "C" fn mana_rt_map_pat_get(m: u64, key: u64) -> u64 {
    (MapRef::of(m).and_then(|map| map.get(key))).unwrap_or(EXC_SENTINEL)
}

#[cold]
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
    match MapRef::of(m) {
        None => raise_map_err(ctx, true, m),
        Some(MapRef::Tree(p)) => tree_put(ctx, p, key, val),
        Some(MapRef::Flat(p, n)) => match map_index(p, n, key) {
            Ok(i) if unsafe { *p.add(1 + n + i) } == val => m,
            Ok(i) => flat_replace(ctx, i, val, m, n),
            Err(_) if n == MAP_FLAT_MAX => grow_to_tree(ctx, key, val, m),
            Err(at) => flat_insert(ctx, at, key, val, m, n),
        },
    }
}

fn tree_put(ctx: &mut ProcCtx, tree: *const u64, mut key: u64, mut val: u64) -> u64 {
    let mut m = tree as u64;
    let Some(put) = (unsafe { Put::plan(tree, key, val) }) else {
        return m;
    };
    let to = alloc_keeping(ctx, put.words, [&mut key, &mut val, &mut m]);
    unsafe { put.write(m as *const u64, key, val, to) }
}

/// Adds a new key to a flat map of the largest size.
fn grow_to_tree(ctx: &mut ProcCtx, mut key: u64, mut val: u64, mut m: u64) -> u64 {
    const N: usize = MAP_FLAT_MAX;
    let keys = unsafe { std::slice::from_raw_parts((m as *const u64).add(1), N) };
    let build = Build::plan(keys.iter().copied().chain([key]));
    let to = alloc_keeping(ctx, build.words, [&mut key, &mut val, &mut m]);
    let p = m as *const u64;
    unsafe {
        let pair = |i| match i {
            N => (key, val),
            _ => (*p.add(1 + i), *p.add(1 + N + i)),
        };
        build.write(pair, to)
    }
}

fn flat_replace(ctx: &mut ProcCtx, at: usize, mut val: u64, mut m: u64, n: usize) -> u64 {
    let words = 1 + 2 * n;
    let newp = alloc_keeping(ctx, words, [&mut val, &mut m]);
    unsafe {
        std::ptr::copy_nonoverlapping(m as *const u64, newp, words);
        *newp.add(1 + n + at) = val;
    }
    newp as u64
}

fn flat_insert(
    ctx: &mut ProcCtx,
    at: usize,
    mut key: u64,
    mut val: u64,
    mut m: u64,
    n: usize,
) -> u64 {
    let newp = alloc_keeping(ctx, 1 + 2 * (n + 1), [&mut key, &mut val, &mut m]);
    let p = m as *const u64;
    unsafe {
        *newp = (((n + 1) as u64) << 8) | KIND_MAP;
        for i in 0..at {
            *newp.add(1 + i) = *p.add(1 + i);
            *newp.add(1 + (n + 1) + i) = *p.add(1 + n + i);
        }
        *newp.add(1 + at) = key;
        *newp.add(1 + (n + 1) + at) = val;
        for i in at..n {
            *newp.add(1 + i + 1) = *p.add(1 + i);
            *newp.add(1 + (n + 1) + i + 1) = *p.add(1 + n + i);
        }
    }
    newp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_map_get(ctx: *mut ProcCtx, key: u64, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(map) = MapRef::of(m) else {
        return raise_map_err(ctx, true, m);
    };
    map.get(key).unwrap_or_else(|| raise_badkey(ctx, key, m))
}

#[cold]
fn raise_badkey(ctx: &mut ProcCtx, key: u64, m: u64) -> u64 {
    raise_map_err(ctx, false, key);
    note_error_site(ctx, "maps", "get", &[key, m]);
    EXC_SENTINEL
}

#[no_mangle]
pub extern "C" fn mana_rt_map_remove(ctx: *mut ProcCtx, key: u64, mut m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (p0, n) = match MapRef::of(m) {
        None => return raise_map_err(ctx, true, m),
        Some(MapRef::Tree(p)) => return tree_remove(ctx, p, key),
        Some(MapRef::Flat(p, n)) => (p, n),
    };
    let Ok(idx) = map_index(p0, n, key) else {
        return m;
    };
    let newp = alloc_keeping(ctx, 1 + 2 * (n - 1), [&mut m]);
    let p = m as *const u64;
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

fn tree_remove(ctx: &mut ProcCtx, tree: *const u64, mut key: u64) -> u64 {
    let mut m = tree as u64;
    unsafe {
        let Some(removal) = Removal::plan(tree, key) else {
            return m;
        };
        if tree_size(tree) > MAP_FLAT_MAX + 1 {
            let to = alloc_keeping(ctx, removal.words, [&mut key, &mut m]);
            return removal.write(m as *const u64, key, to);
        }
        let newp = alloc_keeping(ctx, 1 + 2 * MAP_FLAT_MAX, [&mut key, &mut m]);
        let entries = Entries::of_tree(m as *const u64, SlotOrder::Up);
        let rest = entries.filter(|&(k, _)| mana_rt_eq_exact(k, key) == 0);
        *newp = (MAP_FLAT_MAX as u64) << 8 | KIND_MAP;
        for (i, (k, v)) in rest.enumerate() {
            *newp.add(1 + i) = k;
            *newp.add(1 + MAP_FLAT_MAX + i) = v;
        }
        mana_rt_map_norm(ctx, newp as u64)
    }
}

/// The elements of a proper list.
fn cells(list: u64) -> impl Iterator<Item = u64> + Clone {
    let mut rest = list;
    std::iter::from_fn(move || {
        (rest & TAG_MASK == TAG_CONS).then(|| unsafe {
            let p = (rest & !TAG_MASK) as *const u64;
            rest = *p.add(1);
            *p
        })
    })
}

fn pair_of(tuple: u64) -> (u64, u64) {
    let p = tuple as *const u64;
    unsafe { (*p.add(1), *p.add(2)) }
}

#[no_mangle]
pub extern "C" fn mana_rt_map_from_list(ctx: *mut ProcCtx, mut list: u64) -> u64 {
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
    if n > MAP_FLAT_MAX {
        let build = Build::plan(cells(list).map(|t| pair_of(t).0));
        let to = alloc_keeping(ctx, build.words, [&mut list]);
        let pairs: Vec<_> = cells(list).map(pair_of).collect();
        return unsafe { build.write(|i| pairs[i], to) };
    }
    let newp = alloc_keeping(ctx, 1 + 2 * n, [&mut list]);
    unsafe {
        *newp = ((n as u64) << 8) | KIND_MAP;
        for (i, (k, v)) in cells(list).map(pair_of).enumerate() {
            *newp.add(1 + i) = k;
            *newp.add(1 + n + i) = v;
        }
    }
    mana_rt_map_norm(ctx, newp as u64)
}

/// `maps:update/3`. The stacktrace of a map update has no such frame.
#[no_mangle]
pub extern "C" fn mana_rt_maps_update(ctx: *mut ProcCtx, key: u64, val: u64, m: u64) -> u64 {
    let updated = mana_rt_map_update_exact(ctx, key, val, m);
    if updated == EXC_SENTINEL && MapRef::of(m).is_some() {
        note_error_site(unsafe { &mut *ctx }, "maps", "update", &[key, val, m]);
    }
    updated
}

#[no_mangle]
pub extern "C" fn mana_rt_map_update_exact(
    ctx: *mut ProcCtx,
    key: u64,
    mut val: u64,
    mut m: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (p, n) = match MapRef::of(m) {
        None => return raise_map_err(ctx, true, m),
        Some(MapRef::Tree(p)) => {
            return match unsafe { Put::plan(p, key, val) } {
                Some(put) if !put.replaces() => raise_map_err(ctx, false, key),
                Some(put) => {
                    let mut key = key;
                    let to = alloc_keeping(ctx, put.words, [&mut key, &mut val, &mut m]);
                    unsafe { put.write(m as *const u64, key, val, to) }
                }
                None => m,
            }
        }
        Some(MapRef::Flat(p, n)) => (p, n),
    };
    let Ok(i) = map_index(p, n, key) else {
        return raise_map_err(ctx, false, key);
    };
    flat_replace(ctx, i, val, m, n)
}

#[no_mangle]
pub extern "C" fn mana_rt_map_is_key(ctx: *mut ProcCtx, key: u64, m: u64) -> u64 {
    match MapRef::of(m) {
        Some(map) => bool_term(map.get(key).is_some()),
        None => raise_map_err(unsafe { &mut *ctx }, true, m),
    }
}

/// The pairs of `m2` win.
#[no_mangle]
pub extern "C" fn mana_rt_map_merge(ctx: *mut ProcCtx, m1: u64, m2: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(a) = MapRef::of(m1) else {
        return raise_map_err(ctx, true, m1);
    };
    let Some(b) = MapRef::of(m2) else {
        return raise_map_err(ctx, true, m2);
    };
    match (a, b) {
        (MapRef::Flat(_, 0), _) => m2,
        (_, MapRef::Flat(_, 0)) => m1,
        (MapRef::Flat(_, n1), MapRef::Flat(_, n2)) => merge_flat(ctx, m1, n1, m2, n2),
        (MapRef::Tree(_), MapRef::Flat(..)) => put_all(ctx, m1, m2, true),
        (MapRef::Flat(..), MapRef::Tree(_)) => put_all(ctx, m2, m1, false),
        (MapRef::Tree(p), MapRef::Tree(q)) => unsafe {
            let Some(merge) = Merge::plan(p, q) else {
                return m2;
            };
            let (mut m1, mut m2) = (m1, m2);
            let to = alloc_keeping(ctx, merge.words, [&mut m1, &mut m2]);
            merge.write(m1 as *const u64, m2 as *const u64, to)
        },
    }
}

/// Puts the pairs of a flat map into a tree. Without `replace`, a key that the
/// tree has keeps its value.
fn put_all(ctx: &mut ProcCtx, tree: u64, flat: u64, replace: bool) -> u64 {
    let mut roots = Roots::new(ctx);
    let (tree, flat) = (roots.push(tree), roots.push(flat));
    let (_, n) = flat_parts(roots.get(flat)).expect("a flat map");
    for i in 0..n {
        let p = roots.get(flat) as *const u64;
        let (key, val) = unsafe { (*p.add(1 + i), *p.add(1 + n + i)) };
        let old = roots.get(tree) as *const u64;
        if replace || unsafe { tree_find(old, key) }.is_none() {
            let new = tree_put(roots.ctx, old, key, val);
            roots.set(tree, new);
        }
    }
    roots.get(tree)
}

fn merge_flat(ctx: &mut ProcCtx, mut m1: u64, n1: usize, mut m2: u64, n2: usize) -> u64 {
    let newp = alloc_keeping(ctx, 1 + 2 * (n1 + n2), [&mut m1, &mut m2]);
    let (p1, p2) = (m1 as *const u64, m2 as *const u64);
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
        if o > MAP_FLAT_MAX {
            return build_from_flat(ctx, newp as u64);
        }
    }
    newp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_map_keys(ctx: *mut ProcCtx, mut m: u64, vals: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(n) = MapRef::of(m).map(MapRef::size) else {
        return raise_map_err(ctx, true, m);
    };
    if n == 0 {
        return NIL;
    }
    let cells = alloc_keeping(ctx, 2 * n, [&mut m]);
    let mut cell = cells;
    MapRef::of(m)
        .expect("a map")
        .each_pair(&mut |key, value| unsafe {
            *cell = if vals != 0 { value } else { key };
            *cell.add(1) = cell.add(2) as u64 | TAG_CONS;
            cell = cell.add(2);
        });
    unsafe { *cell.sub(1) = NIL };
    cells as u64 | TAG_CONS
}

#[no_mangle]
pub extern "C" fn mana_rt_map_take(ctx: *mut ProcCtx, key: u64, m: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(map) = MapRef::of(m) else {
        return raise_map_err(ctx, true, m);
    };
    let Some(value) = map.get(key) else {
        return atom_error();
    };
    let mut roots = Roots::new(ctx);
    let value = roots.push(value);
    let rest = mana_rt_map_remove(roots.ctx, key, m);
    let rest = roots.push(rest);
    let t = alloc_nursery(roots.ctx, 3);
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = roots.get(value);
        *t.add(2) = roots.get(rest);
    }
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_map_from_keys(ctx: *mut ProcCtx, mut keys: u64, mut val: u64) -> u64 {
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
    if n > MAP_FLAT_MAX {
        let build = Build::plan(cells(keys));
        let to = alloc_keeping(ctx, build.words, [&mut keys, &mut val]);
        let keys: Vec<u64> = cells(keys).collect();
        return unsafe { build.write(|i| (keys[i], val), to) };
    }
    let newp = alloc_keeping(ctx, 1 + 2 * n, [&mut keys, &mut val]);
    unsafe {
        *newp = ((n as u64) << 8) | KIND_MAP;
        for (i, key) in cells(keys).enumerate() {
            *newp.add(1 + i) = key;
            *newp.add(1 + n + i) = val;
        }
    }
    mana_rt_map_norm(ctx, newp as u64)
}

/// The entries that one call of an iterator converts.
const ITERATOR_CHUNK: usize = 64;

/// The first call converts fewer, because it can be the only one.
const FIRST_CHUNK: usize = 8;

/// The position of an iterator: the index of a pair, or for a large map the
/// number that `place_to_path` gives.
fn iterator_position(path: u64) -> Option<u64> {
    match bignum_parts(path) {
        Some((false, &[word])) => Some(word),
        Some(_) => None,
        None => u64::try_from(small_int(path)?).ok(),
    }
}

/// `erts_internal:map_next/3`. `path` is a position, or the list of the keys still
/// to visit. With the atom `iterator` as `acc` the result is `{K, V, Next}` or
/// `none`, where `Next` is another such tuple, `none`, or `[Path | Map]`. With a
/// list, the entries are put before it: those of a large map one by one, so the
/// last one comes first.
#[no_mangle]
pub extern "C" fn mana_rt_map_next(ctx: *mut ProcCtx, path: u64, m: u64, acc: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(map) = MapRef::of(m) else {
        return raise_badarg(ctx);
    };
    let iterator = acc & TAG_MASK == TAG_ATOM && atom_bytes(acc) == b"iterator";
    if iterator && path == NIL {
        return atom_intern(b"none");
    }
    if iterator && path & TAG_MASK == TAG_CONS {
        return next_of_keys(ctx, path, m, map);
    }
    match (map, iterator_position(path)) {
        (MapRef::Tree(_), Some(i)) if iterator => tree_chunk(ctx, i, m),
        (MapRef::Flat(_, n), Some(i)) if iterator && i <= n as u64 => {
            flat_chunk(ctx, i as usize, m, n)
        }
        (_, Some(i)) if !iterator && i <= map.size() as u64 => {
            pairs_onto(ctx, i as usize, m, map.size(), acc)
        }
        _ => raise_badarg(ctx),
    }
}

unsafe fn write_iterator_entry(t: *mut u64, (k, v): (u64, u64), next: u64) {
    unsafe {
        *t = (3 << 8) | KIND_TUPLE;
        *t.add(1) = k;
        *t.add(2) = v;
        *t.add(3) = next;
    }
}

fn next_of_keys(ctx: &mut ProcCtx, mut path: u64, mut m: u64, map: MapRef) -> u64 {
    let cell = |path: u64| {
        let p = (path & !TAG_MASK) as *const u64;
        unsafe { (*p, *p.add(1)) }
    };
    let Some(mut value) = map.get(cell(path).0) else {
        return raise_badarg(ctx);
    };
    let t = alloc_keeping(ctx, 6, [&mut path, &mut m, &mut value]);
    let (key, rest) = cell(path);
    unsafe {
        *t.add(4) = rest;
        *t.add(5) = m;
        write_iterator_entry(t, (key, value), t.add(4) as u64 | TAG_CONS);
    }
    t as u64
}

/// The entries of a flat map from an index on. They fit in one chunk.
fn flat_chunk(ctx: &mut ProcCtx, first: usize, mut m: u64, n: usize) -> u64 {
    let none = atom_intern(b"none");
    if first == n {
        return none;
    }
    let count = n - first;
    let t = alloc_keeping(ctx, 4 * count, [&mut m]);
    let p = m as *const u64;
    for i in 0..count {
        unsafe {
            let pair = (*p.add(1 + first + i), *p.add(1 + n + first + i));
            let next = if i + 1 < count {
                t.add(4 * (i + 1)) as u64
            } else {
                none
            };
            write_iterator_entry(t.add(4 * i), pair, next);
        }
    }
    t as u64
}

/// The entries of a tree from a position on. Keys with the same hash have the same
/// position, so they stay in one chunk.
fn tree_chunk(ctx: &mut ProcCtx, position: u64, mut m: u64) -> u64 {
    let place = path_to_place(position);
    let mut space = if position == 0 {
        FIRST_CHUNK
    } else {
        ITERATOR_CHUNK
    };
    loop {
        let t = alloc_keeping(ctx, 4 * space + 2, [&mut m]);
        let mut entries = unsafe { Entries::from_place(m as *const u64, place) };
        let first = entries.group();
        if first > space {
            space = first;
            ctx.heap_top = t;
            continue;
        }
        // What the chunk does not need goes back to the nursery.
        ctx.heap_top = unsafe { fill_chunk(ctx, t, space, &mut entries, m) };
        return if first == 0 {
            atom_intern(b"none")
        } else {
            t as u64
        };
    }
}

/// Writes the entries that fit to `t`. Returns the end of the words in use.
unsafe fn fill_chunk(
    ctx: &mut ProcCtx,
    t: *mut u64,
    space: usize,
    entries: &mut Entries,
    m: u64,
) -> *mut u64 {
    unsafe {
        let mut end = t;
        let mut count = 0;
        loop {
            let group = entries.group();
            if group == 0 || count + group > space {
                break;
            }
            for pair in entries.by_ref().take(group) {
                write_iterator_entry(end, pair, end.add(4) as u64);
                end = end.add(4);
            }
            count += group;
        }
        if count == 0 {
            return t;
        }
        let next = end.sub(1);
        if entries.group() == 0 {
            *next = atom_intern(b"none");
            return end;
        }
        // An integer that is no small one goes to old space. This never collects.
        *end = make_int_mag(ctx, false, &[place_to_path(entries.place())]);
        *end.add(1) = m;
        *next = end as u64 | TAG_CONS;
        end.add(2)
    }
}

/// The pairs of a map from the index `first` on, before the list `acc`.
fn pairs_onto(ctx: &mut ProcCtx, first: usize, mut m: u64, n: usize, mut acc: u64) -> u64 {
    if first == n {
        return acc;
    }
    let block = alloc_keeping(ctx, 5 * (n - first), [&mut m, &mut acc]);
    let mut t = block;
    let mut skip = first;
    MapRef::of(m)
        .expect("a map")
        .each_pair(&mut |key, value| unsafe {
            if skip > 0 {
                skip -= 1;
                return;
            }
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = key;
            *t.add(2) = value;
            *t.add(3) = t as u64;
            *t.add(4) = t.add(5 + 3) as u64 | TAG_CONS;
            t = t.add(5);
        });
    unsafe {
        *t.sub(1) = acc;
        block.add(3) as u64 | TAG_CONS
    }
}
