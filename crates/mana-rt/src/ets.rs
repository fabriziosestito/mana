//! TODO(ets): complete match specs, ordered
//! tables, delete_all, GC of replaced values.

use std::collections::BTreeMap;

use super::*;

pub(crate) fn eternal_deep_copy(t: u64) -> u64 {
    match t & TAG_MASK {
        TAG_CONS => {
            // A loop, because a long list would overflow the stack.
            let mut head = 0;
            let mut link: *mut u64 = &mut head;
            let mut cur = t;
            while cur & TAG_MASK == TAG_CONS {
                let p = (cur & !TAG_MASK) as *const u64;
                let np = alloc_space(2);
                unsafe {
                    *np = eternal_deep_copy(*p);
                    *link = np as u64 | TAG_CONS;
                    link = np.add(1);
                    cur = *p.add(1);
                }
            }
            unsafe { *link = eternal_deep_copy(cur) };
            head
        }
        TAG_BOXED if t != 0 => {
            let p = t as *const u64;
            let header = unsafe { *p };
            if header & 0xff == KIND_SUBBIN {
                let bytes = bin_bytes(t);
                let bwords = 1 + (bytes.len() + 7) / 8;
                let bp = alloc_space(bwords);
                unsafe {
                    *bp = ((bytes.len() as u64) << 8) | KIND_BIN;
                    if bytes.len() % 8 != 0 {
                        *bp.add(bwords - 1) = 0;
                    }
                    std::ptr::copy_nonoverlapping(
                        bytes.as_ptr(),
                        bp.add(1) as *mut u8,
                        bytes.len(),
                    );
                }
                return bp as u64;
            }
            let words = 1 + payload_words(header);
            let np = alloc_space(words);
            unsafe {
                *np = header;
                match header & 0xff {
                    KIND_FLOAT | KIND_BIN | KIND_BIGNUM => {
                        std::ptr::copy_nonoverlapping(p.add(1), np.add(1), words - 1);
                    }
                    KIND_FUN => {
                        *np.add(1) = *p.add(1);
                        for i in 2..words {
                            *np.add(i) = eternal_deep_copy(*p.add(i));
                        }
                    }
                    _ => {
                        for i in 1..words {
                            *np.add(i) = eternal_deep_copy(*p.add(i));
                        }
                    }
                }
            }
            np as u64
        }
        _ => t,
    }
}

pub(crate) static PERSISTENT_TERMS: std::sync::Mutex<Option<std::collections::HashMap<u64, u64>>> =
    std::sync::Mutex::new(None);

#[no_mangle]
pub extern "C" fn mana_rt_pt_put(_ctx: *mut ProcCtx, key: u64, val: u64) -> u64 {
    let key = eternal_deep_copy(key);
    let val = eternal_deep_copy(val);
    let mut guard = PERSISTENT_TERMS.lock().unwrap();
    let map = guard.get_or_insert_with(Default::default);
    let existing = map.keys().copied().find(|&k| mana_rt_eq_exact(k, key) == 1);
    match existing {
        Some(k) => {
            map.insert(k, val);
        }
        None => {
            map.insert(key, val);
        }
    }
    known().ok
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_get(
    ctx: *mut ProcCtx,
    key: u64,
    default: u64,
    has_default: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let guard = PERSISTENT_TERMS.lock().unwrap();
    let found = guard.as_ref().and_then(|m| {
        m.keys()
            .copied()
            .find(|&k| mana_rt_eq_exact(k, key) == 1)
            .map(|k| m[&k])
    });
    match found {
        Some(v) => v,
        None if has_default != 0 => default,
        None => raise_badarg(ctx),
    }
}

/// A key in a runtime table. With `exact`, 1 and 1.0 are two keys.
struct Key {
    term: u64,
    exact: bool,
}

impl Key {
    fn exact(term: u64) -> Key {
        Key { term, exact: true }
    }
}

impl Ord for Key {
    fn cmp(&self, other: &Key) -> std::cmp::Ordering {
        compare_terms(self.term, other.term, self.exact)
    }
}

impl PartialOrd for Key {
    fn partial_cmp(&self, other: &Key) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Key {
    fn eq(&self, other: &Key) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Key {}

pub(crate) type KvStore = std::sync::Mutex<Option<Vec<(u64, u64, u64)>>>;

pub(crate) static ETS_STORE: KvStore = std::sync::Mutex::new(None);

pub(crate) fn kv_find(rows: &[(u64, u64, u64)], tab: u64, key: u64) -> Option<usize> {
    rows.iter()
        .position(|&(t, k, _)| t == tab && mana_rt_eq_exact(k, key) == 1)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_insert(ctx: *mut ProcCtx, tab: u64, obj: u64, new: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let known = known();
    let mut objs = Vec::new();
    if obj & TAG_MASK == TAG_CONS || obj == NIL {
        let mut cur = obj;
        while cur != NIL {
            if cur & TAG_MASK != TAG_CONS {
                return raise_badarg(ctx);
            }
            let p = (cur & !TAG_MASK) as *const u64;
            unsafe {
                objs.push(*p);
                cur = *p.add(1);
            }
        }
    } else {
        objs.push(obj);
    }
    let kind = ets_kind(tab);
    let mut guard = ETS_STORE.lock().unwrap();
    let rows = guard.get_or_insert_with(Vec::new);
    for o in objs {
        let ok = o & TAG_MASK == TAG_BOXED
            && o != 0
            && unsafe { *(o as *const u64) } & 0xff == KIND_TUPLE
            && unsafe { *(o as *const u64) } >> 8 >= 1;
        if !ok {
            return raise_badarg(ctx);
        }
        let key = unsafe { *(o as *const u64).add(1) };
        match kind {
            ETS_SET => match kv_find(rows, tab, key) {
                Some(i) => {
                    if new != 0 {
                        return known.false_a;
                    }
                    rows[i].2 = eternal_deep_copy(o);
                }
                None => {
                    let copy = eternal_deep_copy(o);
                    let ckey = unsafe { *(copy as *const u64).add(1) };
                    rows.push((tab, ckey, copy));
                }
            },
            _ => {
                let dup = kind == ETS_BAG
                    && rows.iter().any(|&(t, k, v)| {
                        t == tab && mana_rt_eq_exact(k, key) == 1 && mana_rt_eq_exact(v, o) == 1
                    });
                if !dup {
                    let copy = eternal_deep_copy(o);
                    let ckey = unsafe { *(copy as *const u64).add(1) };
                    rows.push((tab, ckey, copy));
                }
            }
        }
    }
    known.true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let found: Vec<u64> = {
        let guard = ETS_STORE.lock().unwrap();
        guard
            .as_ref()
            .map(|rows| {
                rows.iter()
                    .filter(|&&(t, k, _)| t == tab && mana_rt_eq_exact(k, key) == 1)
                    .map(|&(_, _, v)| v)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut out = NIL;
    for &tuple in found.iter().rev() {
        let mut fr = [ctx.roots_head, 1, out];
        ctx.roots_head = fr.as_ptr() as u64;
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = tuple;
            *cell.add(1) = fr[2];
        }
        ctx.roots_head = fr[0];
        out = cell as u64 | TAG_CONS;
        let _ = &mut fr;
    }
    out
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_delete(_ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let mut guard = ETS_STORE.lock().unwrap();
    if let Some(rows) = guard.as_mut() {
        rows.retain(|&(t, k, _)| !(t == tab && mana_rt_eq_exact(k, key) == 1));
    }
    known().true_a
}

pub(crate) fn ets_match_term(pat: u64, val: u64, caps: &mut Vec<(i64, u64)>) -> bool {
    if pat & TAG_MASK == TAG_ATOM {
        let b = atom_bytes(pat);
        if b == b"_" {
            return true;
        }
        if b.len() >= 2 && b[0] == b'$' && b[1..].iter().all(|c| c.is_ascii_digit()) {
            let n: i64 = std::str::from_utf8(&b[1..]).unwrap().parse().unwrap_or(0);
            // A variable that occurs twice must match the same term.
            if let Some(&(_, bound)) = caps.iter().find(|&&(cn, _)| cn == n) {
                return mana_rt_eq_exact(bound, val) == 1;
            }
            caps.push((n, val));
            return true;
        }
        return pat == val;
    }
    if pat & TAG_MASK == TAG_BOXED && pat != 0 && val & TAG_MASK == TAG_BOXED && val != 0 {
        unsafe {
            let (pp, vp) = (pat as *const u64, val as *const u64);
            if *pp & 0xff == KIND_TUPLE && *vp & 0xff == KIND_TUPLE {
                let n = (*pp >> 8) as usize;
                if (*vp >> 8) as usize != n {
                    return false;
                }
                for i in 1..=n {
                    if !ets_match_term(*pp.add(i), *vp.add(i), caps) {
                        return false;
                    }
                }
                return true;
            }
        }
    }
    if let (Some((pp, pn)), Some((vp, vn))) = (map_parts(pat), map_parts(val)) {
        return (0..pn).all(|i| unsafe {
            map_index(vp, vn, *pp.add(1 + i))
                .is_ok_and(|j| ets_match_term(*pp.add(1 + pn + i), *vp.add(1 + vn + j), caps))
        });
    }
    if pat & TAG_MASK == TAG_CONS && val & TAG_MASK == TAG_CONS {
        unsafe {
            let (pp, vp) = (
                (pat & !TAG_MASK) as *const u64,
                (val & !TAG_MASK) as *const u64,
            );
            return ets_match_term(*pp, *vp, caps) && ets_match_term(*pp.add(1), *vp.add(1), caps);
        }
    }
    mana_rt_eq_exact(pat, val) == 1
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_match(ctx: *mut ProcCtx, tab: u64, pattern: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let rows: Vec<u64> = {
        let guard = ETS_STORE.lock().unwrap();
        guard
            .as_ref()
            .map(|rows| {
                rows.iter()
                    .filter(|(t, _, _)| mana_rt_eq_exact(*t, tab) == 1)
                    .map(|&(_, _, v)| v)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut matches: Vec<Vec<u64>> = Vec::new();
    for row in rows {
        let mut caps: Vec<(i64, u64)> = Vec::new();
        if ets_match_term(pattern, row, &mut caps) {
            caps.sort_by_key(|&(n, _)| n);
            matches.push(caps.into_iter().map(|(_, v)| v).collect());
        }
    }
    let mut roots = Roots::new(ctx);
    let out = roots.push(NIL);
    for caps in matches.iter().rev() {
        let inner = roots.push(NIL);
        for &v in caps.iter().rev() {
            roots.prepend(inner, v);
        }
        let inner_list = roots.get(inner);
        roots.truncate(inner);
        roots.prepend(out, inner_list);
    }
    roots.get(out)
}

pub(crate) static ETS_TABLES: std::sync::Mutex<Vec<(u64, u8)>> = std::sync::Mutex::new(Vec::new());

pub(crate) const ETS_SET: u8 = 0;

pub(crate) const ETS_BAG: u8 = 1;

pub(crate) const ETS_DUP_BAG: u8 = 2;

pub(crate) fn ets_kind(tab: u64) -> u8 {
    let tabs = ETS_TABLES.lock().unwrap();
    tabs.iter()
        .find(|&&(t, _)| mana_rt_eq_exact(t, tab) == 1)
        .map(|&(_, k)| k)
        .unwrap_or(ETS_SET)
}

/// TODO(ets): ordered tables.
#[no_mangle]
pub extern "C" fn mana_rt_ets_new(_ctx: *mut ProcCtx, name: u64, opts: u64) -> u64 {
    let mut kind = ETS_SET;
    let mut named = false;
    let mut cur = opts;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        cur = unsafe { *p.add(1) };
        if opt & TAG_MASK == TAG_ATOM {
            match atom_bytes(opt) {
                b"bag" => kind = ETS_BAG,
                b"duplicate_bag" => kind = ETS_DUP_BAG,
                b"named_table" => named = true,
                _ => {}
            }
        }
    }
    let mut tabs = ETS_TABLES.lock().unwrap();
    if !named {
        let tid = make_ref_term();
        tabs.push((tid, kind));
        return tid;
    }
    match tabs
        .iter()
        .position(|&(t, _)| mana_rt_eq_exact(t, name) == 1)
    {
        Some(i) => tabs[i].1 = kind,
        None => tabs.push((eternal_deep_copy(name), kind)),
    }
    name
}

/// Seed the `elixir_config` ets table with the URI scheme to default-port
/// entries that `elixir:start/2` inserts on BEAM, for example
/// `{{uri, <<"http">>}, 80}`. The closed world never runs the :elixir
/// application boot. Without this seed, URI.default_port/1 (which reads
/// elixir_config:get({uri, Scheme})) returns nil. Then any HTTP request whose
/// Host header omits a port crashes in the response path.
#[no_mangle]
pub extern "C" fn mana_rt_seed_uri_defaults(ctx: *mut ProcCtx) {
    let ctx = unsafe { &mut *ctx };
    let tab = atom_intern(b"elixir_config");
    let uri = atom_intern(b"uri");
    let defaults: &[(&[u8], i64)] = &[
        (b"ftp", 21),
        (b"sftp", 22),
        (b"tftp", 69),
        (b"http", 80),
        (b"https", 443),
        (b"ldap", 389),
        (b"ws", 80),
        (b"wss", 443),
    ];
    for &(scheme, port) in defaults {
        let sbin = bytes_to_new_bin(ctx, scheme);
        let mut fr = [ctx.roots_head, 1, sbin];
        ctx.roots_head = fr.as_ptr() as u64;
        let key = alloc_nursery(ctx, 3);
        unsafe {
            *key = (2 << 8) | KIND_TUPLE;
            *key.add(1) = uri;
            *key.add(2) = fr[2];
        }
        fr[2] = key as u64;
        let row = alloc_nursery(ctx, 3);
        unsafe {
            *row = (2 << 8) | KIND_TUPLE;
            *row.add(1) = fr[2];
            *row.add(2) = ((port << 3) as u64) | TAG_SMALL;
        }
        ctx.roots_head = fr[0];
        let _ = &mut fr;
        mana_rt_ets_insert(ctx, tab, row as u64, 0);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_info(_ctx: *mut ProcCtx, tab: u64) -> u64 {
    let tabs = ETS_TABLES.lock().unwrap();
    if tabs.iter().any(|&(t, _)| mana_rt_eq_exact(t, tab) == 1) {
        NIL
    } else {
        known().undefined
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_match_delete(_ctx: *mut ProcCtx, tab: u64, pattern: u64) -> u64 {
    let mut guard = ETS_STORE.lock().unwrap();
    if let Some(rows) = guard.as_mut() {
        rows.retain(|&(t, _, v)| {
            if mana_rt_eq_exact(t, tab) != 1 {
                return true;
            }
            let mut caps = Vec::new();
            !ets_match_term(pattern, v, &mut caps)
        });
    }
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_member(_ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let k = known();
    let guard = ETS_STORE.lock().unwrap();
    let hit = guard
        .as_ref()
        .map(|rows| {
            rows.iter()
                .any(|&(t, rk, _)| t == tab && mana_rt_eq_exact(rk, key) == 1)
        })
        .unwrap_or(false);
    if hit {
        k.true_a
    } else {
        k.false_a
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_delete_object(ctx: *mut ProcCtx, tab: u64, obj: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let ok = obj & TAG_MASK == TAG_BOXED
        && obj != 0
        && unsafe { *(obj as *const u64) } & 0xff == KIND_TUPLE
        && unsafe { *(obj as *const u64) } >> 8 >= 1;
    if !ok {
        return raise_badarg(ctx);
    }
    let key = unsafe { *(obj as *const u64).add(1) };
    let mut guard = ETS_STORE.lock().unwrap();
    if let Some(rows) = guard.as_mut() {
        rows.retain(|&(t, k, v)| {
            !(t == tab && mana_rt_eq_exact(k, key) == 1 && mana_rt_eq_exact(v, obj) == 1)
        });
    }
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_take(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let found: Vec<u64> = {
        let mut guard = ETS_STORE.lock().unwrap();
        match guard.as_mut() {
            Some(rows) => {
                let hits = rows
                    .iter()
                    .filter(|&&(t, k, _)| t == tab && mana_rt_eq_exact(k, key) == 1)
                    .map(|&(_, _, v)| v)
                    .collect();
                rows.retain(|&(t, k, _)| !(t == tab && mana_rt_eq_exact(k, key) == 1));
                hits
            }
            None => Vec::new(),
        }
    };
    let mut out = NIL;
    for &tuple in found.iter().rev() {
        let mut fr = [ctx.roots_head, 1, out];
        ctx.roots_head = fr.as_ptr() as u64;
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = tuple;
            *cell.add(1) = fr[2];
        }
        ctx.roots_head = fr[0];
        out = cell as u64 | TAG_CONS;
        let _ = &mut fr;
    }
    out
}

/// The result expression of a match spec clause. `Lit` holds an index into the
/// root frame.
enum MatchBody {
    Object,
    AllCaptures,
    Capture(i64),
    Lit(usize),
    Tuple(Vec<MatchBody>),
    Cons(Box<MatchBody>, Box<MatchBody>),
    Map(Vec<(MatchBody, MatchBody)>),
}

struct MatchClause {
    head: usize,
    body: MatchBody,
}

/// Reads a match spec. Roots every term that it keeps. TODO(ets): guards and
/// the functions of the match spec language.
fn parse_match_spec(roots: &mut Roots, spec: u64) -> Result<Vec<MatchClause>, ()> {
    let mut clauses = Vec::new();
    let mut cur = spec;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return Err(());
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let clause = unsafe { *p };
        cur = unsafe { *p.add(1) };
        let Some(&[head, guards, body]) = tuple_elems(clause) else {
            return Err(());
        };
        if guards != NIL {
            return Err(());
        }
        let mut caps = Vec::new();
        ets_match_vars(head, &mut caps);
        // The value of a body is its last expression.
        let mut last = None;
        let mut exprs = body;
        while exprs & TAG_MASK == TAG_CONS {
            let p = (exprs & !TAG_MASK) as *const u64;
            last = Some(parse_match_body(roots, unsafe { *p }, &caps)?);
            exprs = unsafe { *p.add(1) };
        }
        if exprs != NIL {
            return Err(());
        }
        clauses.push(MatchClause {
            head: roots.push(head),
            body: last.ok_or(())?,
        });
    }
    Ok(clauses)
}

pub(crate) fn tuple_elems(t: u64) -> Option<&'static [u64]> {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    let p = t as *const u64;
    let header = unsafe { *p };
    (header & 0xff == KIND_TUPLE)
        .then(|| unsafe { std::slice::from_raw_parts(p.add(1), (header >> 8) as usize) })
}

/// The number of a match variable such as '$1'.
fn match_var(t: u64) -> Option<i64> {
    if t & TAG_MASK != TAG_ATOM {
        return None;
    }
    let digits = atom_bytes(t).strip_prefix(b"$")?;
    if digits.is_empty() || !digits.iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    std::str::from_utf8(digits).unwrap().parse().ok()
}

fn ets_match_vars(pat: u64, out: &mut Vec<i64>) {
    if let Some(n) = match_var(pat) {
        out.push(n);
    } else if let Some(elems) = tuple_elems(pat) {
        elems.iter().for_each(|&e| ets_match_vars(e, out));
    } else if let Some((p, n)) = map_parts(pat) {
        (0..n).for_each(|i| ets_match_vars(unsafe { *p.add(1 + n + i) }, out));
    } else if pat & TAG_MASK == TAG_CONS {
        let p = (pat & !TAG_MASK) as *const u64;
        ets_match_vars(unsafe { *p }, out);
        ets_match_vars(unsafe { *p.add(1) }, out);
    }
}

fn parse_match_body(roots: &mut Roots, t: u64, vars: &[i64]) -> Result<MatchBody, ()> {
    if let Some(n) = match_var(t) {
        return if vars.contains(&n) {
            Ok(MatchBody::Capture(n))
        } else {
            Err(())
        };
    }
    if t & TAG_MASK == TAG_ATOM {
        return Ok(match atom_bytes(t) {
            b"$_" => MatchBody::Object,
            b"$$" => MatchBody::AllCaptures,
            _ => MatchBody::Lit(roots.push(t)),
        });
    }
    if let Some(elems) = tuple_elems(t) {
        return match elems {
            &[inner] => {
                let elems = tuple_elems(inner).ok_or(())?;
                let parts: Result<_, _> = elems
                    .iter()
                    .map(|&e| parse_match_body(roots, e, vars))
                    .collect();
                Ok(MatchBody::Tuple(parts?))
            }
            &[tag, value] if tag & TAG_MASK == TAG_ATOM && atom_bytes(tag) == b"const" => {
                Ok(MatchBody::Lit(roots.push(value)))
            }
            _ => Err(()),
        };
    }
    if t & TAG_MASK == TAG_CONS && t != NIL {
        let p = (t & !TAG_MASK) as *const u64;
        let (h, tl) = unsafe { (*p, *p.add(1)) };
        return Ok(MatchBody::Cons(
            Box::new(parse_match_body(roots, h, vars)?),
            Box::new(parse_match_body(roots, tl, vars)?),
        ));
    }
    if let Some((p, n)) = map_parts(t) {
        let mut pairs = Vec::with_capacity(n);
        for i in 0..n {
            let (k, v) = unsafe { (*p.add(1 + i), *p.add(1 + n + i)) };
            pairs.push((
                parse_match_body(roots, k, vars)?,
                parse_match_body(roots, v, vars)?,
            ));
        }
        return Ok(MatchBody::Map(pairs));
    }
    Ok(MatchBody::Lit(roots.push(t)))
}

/// Builds the result term. The captures and the object live in the table, so
/// the GC does not move them. The result is not rooted.
fn build_match_body(roots: &mut Roots, body: &MatchBody, caps: &[(i64, u64)], obj: u64) -> u64 {
    let base = roots.len();
    let out = match body {
        MatchBody::Object => obj,
        MatchBody::Capture(n) => caps.iter().find(|&&(cn, _)| cn == *n).unwrap().1,
        MatchBody::Lit(i) => roots.get(*i),
        MatchBody::AllCaptures => {
            let list = roots.push(NIL);
            for &(_, v) in caps.iter().rev() {
                roots.prepend(list, v);
            }
            roots.get(list)
        }
        MatchBody::Cons(h, t) => {
            let head = build_match_body(roots, h, caps, obj);
            let head = roots.push(head);
            let tail = build_match_body(roots, t, caps, obj);
            let tail = roots.push(tail);
            roots.cons(head, tail)
        }
        MatchBody::Tuple(elems) => {
            for e in elems {
                let v = build_match_body(roots, e, caps, obj);
                roots.push(v);
            }
            let t = alloc_nursery(roots.ctx, 1 + elems.len());
            unsafe {
                *t = ((elems.len() as u64) << 8) | KIND_TUPLE;
                for i in 0..elems.len() {
                    *t.add(1 + i) = roots.get(base + i);
                }
            }
            t as u64
        }
        MatchBody::Map(pairs) => {
            for (k, v) in pairs {
                let k = build_match_body(roots, k, caps, obj);
                roots.push(k);
                let v = build_match_body(roots, v, caps, obj);
                roots.push(v);
            }
            let n = pairs.len();
            let m = alloc_nursery(roots.ctx, 1 + 2 * n);
            unsafe {
                *m = ((n as u64) << 8) | KIND_MAP;
                for i in 0..n {
                    *m.add(1 + i) = roots.get(base + 2 * i);
                    *m.add(1 + n + i) = roots.get(base + 2 * i + 1);
                }
            }
            mana_rt_map_norm(m as u64)
        }
    };
    roots.truncate(base);
    out
}

/// The first clause that matches `row`, with its captures in order.
fn match_row<'c>(
    roots: &Roots,
    clauses: &'c [MatchClause],
    row: u64,
) -> Option<(&'c MatchBody, Vec<(i64, u64)>)> {
    clauses.iter().find_map(|c| {
        let mut caps = Vec::new();
        ets_match_term(roots.get(c.head), row, &mut caps).then(|| {
            caps.sort_by_key(|&(n, _)| n);
            (&c.body, caps)
        })
    })
}

/// select_count and select_delete take a row only if the body gives `true`.
fn row_selected(roots: &Roots, clauses: &[MatchClause], row: u64) -> bool {
    let value = match match_row(roots, clauses, row) {
        Some((MatchBody::Lit(i), _)) => roots.get(*i),
        Some((MatchBody::Capture(n), caps)) => caps.iter().find(|&&(cn, _)| cn == *n).unwrap().1,
        _ => return false,
    };
    value == known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_count(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut roots = Roots::new(ctx);
    let Ok(clauses) = parse_match_spec(&mut roots, spec) else {
        return raise_badarg(roots.ctx);
    };
    let guard = ETS_STORE.lock().unwrap();
    let n = guard
        .iter()
        .flatten()
        .filter(|&&(t, _, v)| t == tab && row_selected(&roots, &clauses, v))
        .count();
    ((n as u64) << 3) | TAG_SMALL
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_delete(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut roots = Roots::new(ctx);
    let Ok(clauses) = parse_match_spec(&mut roots, spec) else {
        return raise_badarg(roots.ctx);
    };
    let mut n = 0u64;
    let mut guard = ETS_STORE.lock().unwrap();
    if let Some(rows) = guard.as_mut() {
        rows.retain(|&(t, _, v)| {
            let gone = t == tab && row_selected(&roots, &clauses, v);
            n += gone as u64;
            !gone
        });
    }
    (n << 3) | TAG_SMALL
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut roots = Roots::new(ctx);
    let Ok(clauses) = parse_match_spec(&mut roots, spec) else {
        return raise_badarg(roots.ctx);
    };
    // Match under the lock, and allocate after it.
    let hits: Vec<_> = {
        let guard = ETS_STORE.lock().unwrap();
        guard
            .iter()
            .flatten()
            .filter(|&&(t, _, _)| t == tab)
            .filter_map(|&(_, _, v)| match_row(&roots, &clauses, v).map(|(b, caps)| (b, caps, v)))
            .collect()
    };
    let out = roots.push(NIL);
    for (body, caps, row) in hits.iter().rev() {
        let v = build_match_body(&mut roots, body, caps, *row);
        roots.prepend(out, v);
    }
    roots.get(out)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup_element(
    ctx: *mut ProcCtx,
    tab: u64,
    key: u64,
    pos: u64,
) -> u64 {
    match ets_lookup_element_impl(ctx, tab, key, pos) {
        Ok(v) => v,
        Err(true) => raise_badarg(unsafe { &mut *ctx }),
        Err(false) => raise_badarg(unsafe { &mut *ctx }),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup_element4(
    ctx: *mut ProcCtx,
    tab: u64,
    key: u64,
    pos: u64,
    default: u64,
) -> u64 {
    match ets_lookup_element_impl(ctx, tab, key, pos) {
        Ok(v) => v,
        Err(true) => raise_badarg(unsafe { &mut *ctx }),
        Err(false) => default,
    }
}

pub(crate) fn ets_lookup_element_impl(
    ctx: *mut ProcCtx,
    tab: u64,
    key: u64,
    pos: u64,
) -> Result<u64, bool> {
    let ctx = unsafe { &mut *ctx };
    if pos & TAG_MASK != TAG_SMALL || (pos as i64 >> 3) < 1 {
        return Err(true);
    }
    let n = (pos as i64 >> 3) as usize;
    let found: Vec<u64> = {
        let guard = ETS_STORE.lock().unwrap();
        guard
            .as_ref()
            .map(|rows| {
                rows.iter()
                    .filter(|&&(t, k, _)| t == tab && mana_rt_eq_exact(k, key) == 1)
                    .map(|&(_, _, v)| v)
                    .collect()
            })
            .unwrap_or_default()
    };
    if found.is_empty() {
        return Err(false);
    }
    let mut elems: Vec<u64> = Vec::with_capacity(found.len());
    for tuple in found {
        unsafe {
            let p = tuple as *const u64;
            if tuple & TAG_MASK != TAG_BOXED || *p & 0xff != KIND_TUPLE || n > (*p >> 8) as usize {
                return Err(true);
            }
            elems.push(*p.add(n));
        }
    }
    if ets_kind(tab) == ETS_SET {
        return Ok(elems[0]);
    }
    let mut out = NIL;
    for &e in elems.iter().rev() {
        let mut fr = [ctx.roots_head, 1, out];
        ctx.roots_head = fr.as_ptr() as u64;
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = e;
            *cell.add(1) = fr[2];
        }
        ctx.roots_head = fr[0];
        out = cell as u64 | TAG_CONS;
        let _ = &mut fr;
    }
    Ok(out)
}

static APP_ENV: Mutex<BTreeMap<Key, u64>> = Mutex::new(BTreeMap::new());

#[no_mangle]
pub extern "C" fn mana_rt_app_set_env(_ctx: *mut ProcCtx, app: u64, key: u64, val: u64) -> u64 {
    let pair = [(2 << 8) | KIND_TUPLE, app, key];
    let val = eternal_deep_copy(val);
    let mut env = APP_ENV.lock();
    match env.get_mut(&Key::exact(pair.as_ptr() as u64)) {
        Some(slot) => *slot = val,
        None => {
            let key = eternal_deep_copy(pair.as_ptr() as u64);
            env.insert(Key::exact(key), val);
        }
    }
    known().ok
}

#[no_mangle]
pub extern "C" fn mana_rt_app_get_env(
    ctx: *mut ProcCtx,
    app: u64,
    key: u64,
    miss: u64,
    wrap_ok: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let pair = [(2 << 8) | KIND_TUPLE, app, key];
    let found = APP_ENV
        .lock()
        .get(&Key::exact(pair.as_ptr() as u64))
        .copied();
    match found {
        Some(v) if wrap_ok != 0 => {
            let p = alloc_nursery(ctx, 3);
            unsafe {
                *p = (2 << 8) | KIND_TUPLE;
                *p.add(1) = known().ok;
                *p.add(2) = v;
            }
            p as u64
        }
        Some(v) => v,
        None => miss,
    }
}
