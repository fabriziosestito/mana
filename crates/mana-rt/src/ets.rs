//! TODO(ets): complete match specs, delete_all, GC of replaced values.

use std::collections::BTreeMap;
use std::ops::Bound;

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

const SET: u8 = 0;
const ORDERED_SET: u8 = 1;
const BAG: u8 = 2;
const DUPLICATE_BAG: u8 = 3;

#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Access {
    None,
    Read,
    Write,
}

struct Heir {
    pid: usize,
    /// Without data, the heir gets the table and no message.
    data: Option<u64>,
}

/// A row is a tuple that never moves, so it is also a valid result.
struct Table {
    /// The name of a named table, or the id.
    handle: u64,
    kind: u8,
    keypos: usize,
    /// None for a table of the runtime.
    owner: Option<usize>,
    heir: Option<Heir>,
    /// What a process that is not the owner may do.
    others: Access,
    /// The rows of each key, in insertion order.
    rows: RwLock<BTreeMap<Key, Vec<u64>>>,
}

impl Table {
    fn key(&self, term: u64) -> Key {
        Key {
            term,
            exact: self.kind != ORDERED_SET,
        }
    }

    fn is_bag(&self) -> bool {
        matches!(self.kind, BAG | DUPLICATE_BAG)
    }

    /// The key of `obj`, or None if `obj` cannot be a row.
    fn key_of(&self, obj: u64) -> Option<u64> {
        tuple_elems(obj)?.get(self.keypos - 1).copied()
    }

    /// Inserts every object or none. With `only_new`, a key that exists
    /// rejects them all, and the result is false.
    fn insert(&self, objs: &[u64], only_new: bool) -> Option<bool> {
        let keys: Vec<u64> = objs
            .iter()
            .map(|&o| self.key_of(o))
            .collect::<Option<_>>()?;
        let mut rows = self.rows.write();
        if only_new && keys.iter().any(|&k| rows.contains_key(&self.key(k))) {
            return Some(false);
        }
        for (&obj, &key) in objs.iter().zip(&keys) {
            match rows.get_mut(&self.key(key)) {
                Some(same)
                    if self.kind == BAG
                        && same.iter().any(|&row| mana_rt_eq_exact(row, obj) == 1) => {}
                Some(same) if self.is_bag() => same.push(eternal_deep_copy(obj)),
                Some(same) => same[0] = eternal_deep_copy(obj),
                None => {
                    let row = eternal_deep_copy(obj);
                    rows.insert(self.key(self.key_of(row)?), vec![row]);
                }
            }
        }
        Some(true)
    }

    fn lookup(&self, key: u64) -> Vec<u64> {
        let rows = self.rows.read();
        rows.get(&self.key(key)).cloned().unwrap_or_default()
    }

    /// Removes the rows for which `gone` holds and returns their number.
    fn remove(&self, mut gone: impl FnMut(u64) -> bool) -> u64 {
        let mut n = 0;
        self.rows.write().retain(|_, same| {
            same.retain(|&row| {
                let gone = gone(row);
                n += gone as u64;
                !gone
            });
            !same.is_empty()
        });
        n
    }
}

#[derive(Default)]
struct Tables {
    by_id: rustc_hash::FxHashMap<u64, Table>,
    /// Atoms are interned, so equal names are equal words.
    ids: rustc_hash::FxHashMap<u64, u64>,
}

impl Tables {
    fn id(&self, tab: u64) -> u64 {
        self.ids.get(&tab).copied().unwrap_or(tab)
    }

    fn get(&self, tab: u64) -> Option<&Table> {
        self.by_id.get(&self.id(tab))
    }

    fn open(&self, ctx: &ProcCtx, tab: u64, access: Access) -> Option<&Table> {
        self.get(tab)
            .filter(|t| t.owner == Some(ctx.current) || access <= t.others)
    }

    fn add(
        &mut self,
        name: Option<u64>,
        owner: Option<usize>,
        options: TableOptions,
    ) -> Option<u64> {
        if name.is_some_and(|name| self.ids.contains_key(&name)) {
            return None;
        }
        let id = make_ref_term();
        let handle = name.unwrap_or(id);
        if let Some(name) = name {
            self.ids.insert(name, id);
        }
        self.by_id.insert(
            id,
            Table {
                handle,
                kind: options.kind,
                keypos: options.keypos,
                owner,
                heir: options.heir,
                others: options.others,
                rows: RwLock::new(BTreeMap::new()),
            },
        );
        Some(handle)
    }

    fn remove(&mut self, tab: u64) -> Option<Table> {
        let table = self.by_id.remove(&self.id(tab))?;
        self.ids.remove(&table.handle);
        Some(table)
    }
}

/// A thread that holds this lock must not allocate from the nursery: a
/// collection waits for every other thread, and one of them can wait for the
/// lock. Lock `Table::rows` after it.
static TABLES: std::sync::LazyLock<RwLock<Tables>> = std::sync::LazyLock::new(Default::default);

struct TableOptions {
    kind: u8,
    named: bool,
    keypos: usize,
    others: Access,
    heir: Option<Heir>,
}

impl Default for TableOptions {
    fn default() -> Self {
        TableOptions {
            kind: SET,
            named: false,
            keypos: 1,
            others: Access::Read,
            heir: None,
        }
    }
}

fn parse_table_options(opts: u64) -> Option<TableOptions> {
    let atom = |t: u64| (t & TAG_MASK == TAG_ATOM).then(|| atom_bytes(t));
    let mut out = TableOptions::default();
    for opt in list_elems(opts)? {
        if let Some(name) = atom(opt) {
            match name {
                b"set" => out.kind = SET,
                b"ordered_set" => out.kind = ORDERED_SET,
                b"bag" => out.kind = BAG,
                b"duplicate_bag" => out.kind = DUPLICATE_BAG,
                b"named_table" => out.named = true,
                b"public" => out.others = Access::Write,
                b"protected" => out.others = Access::Read,
                b"private" => out.others = Access::None,
                b"compressed" => {}
                _ => return None,
            }
            continue;
        }
        let (name, value, data) = match *tuple_elems(opt)? {
            [name, value] => (name, value, None),
            [name, value, data] if atom(name)? == b"heir" => (name, value, Some(data)),
            _ => return None,
        };
        match (atom(name)?, atom(value)) {
            (b"keypos", None) if value & TAG_MASK == TAG_SMALL && value as i64 >> 3 > 0 => {
                out.keypos = value as usize >> 3;
            }
            (
                b"read_concurrency" | b"write_concurrency" | b"decentralized_counters",
                Some(b"true" | b"false"),
            )
            | (b"write_concurrency", Some(b"auto")) => {}
            (b"heir", Some(b"none")) if data.is_none() => out.heir = None,
            (b"heir", None) => {
                let pid = pid_id(value)?;
                let data = data.map(eternal_deep_copy);
                out.heir = Some(Heir { pid, data });
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The elements of a proper list.
fn list_elems(list: u64) -> Option<Vec<u64>> {
    let mut out = Vec::new();
    let mut cur = list;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return None;
        }
        let p = (cur & !TAG_MASK) as *const u64;
        out.push(unsafe { *p });
        cur = unsafe { *p.add(1) };
    }
    Some(out)
}

/// A list of terms that never move.
fn list_of_rows(ctx: &mut ProcCtx, rows: &[u64]) -> u64 {
    let mut roots = Roots::new(ctx);
    let out = roots.push(NIL);
    for &row in rows.iter().rev() {
        roots.prepend(out, row);
    }
    roots.get(out)
}

fn bool_term(v: bool) -> u64 {
    if v {
        known().true_a
    } else {
        known().false_a
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_new(ctx: *mut ProcCtx, name: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let options = parse_table_options(opts).filter(|_| name & TAG_MASK == TAG_ATOM);
    let owner = Some(ctx.current);
    let handle = options.and_then(|o| TABLES.write().add(o.named.then_some(name), owner, o));
    handle.unwrap_or_else(|| raise_badarg(ctx))
}

/// `ets:delete/1`
#[no_mangle]
pub extern "C" fn mana_rt_ets_drop(ctx: *mut ProcCtx, tab: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let table = {
        let mut tables = TABLES.write();
        let allowed = tables.open(ctx, tab, Access::Write).is_some();
        allowed.then(|| tables.remove(tab))
    };
    match table {
        Some(_) => known().true_a,
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_give_away(ctx: *mut ProcCtx, tab: u64, pid: u64, data: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (me, global) = (ctx.current, ctx.global);
    // A process that is alive under the lock has yet to run ets_owner_died.
    let given = {
        let mut tables = TABLES.write();
        let id = tables.id(tab);
        let table = tables.by_id.get_mut(&id).filter(|t| t.owner == Some(me));
        let to = pid_id(pid).filter(|&to| to != me && proc_ref(global, to).is_some());
        table.zip(to).map(|(table, to)| {
            table.owner = Some(to);
            (table.handle, to)
        })
    };
    let Some((handle, to)) = given else {
        return raise_badarg(ctx);
    };
    let data = promote_term(ctx, data);
    send_transfer(ctx, to, handle, me, data);
    known().true_a
}

/// `data` must not be in the nursery.
fn send_transfer(ctx: &mut ProcCtx, to: usize, handle: u64, from: usize, data: u64) {
    let tag = atom_intern(b"ETS-TRANSFER");
    let msg = shared_tuple(ctx, &[tag, handle, make_pid(from), data]);
    push_and_wake(ctx, to, msg);
}

/// Gives the tables of a dead process to their heirs, or deletes them. `pid`
/// must be out of the process table, so that no table can still be given to it.
pub(crate) fn ets_owner_died(ctx: &mut ProcCtx, pid: usize) {
    let is_owner = |t: &Table| t.owner == Some(pid);
    if !TABLES.read().by_id.values().any(is_owner) {
        return;
    }
    let global = ctx.global;
    let mut transfers = Vec::new();
    {
        let mut tables = TABLES.write();
        let Tables { by_id, ids } = &mut *tables;
        by_id.retain(|_, table| {
            if !is_owner(table) {
                return true;
            }
            let heir = table.heir.as_ref();
            let Some(heir) = heir.filter(|h| proc_ref(global, h.pid).is_some()) else {
                ids.remove(&table.handle);
                return false;
            };
            table.owner = Some(heir.pid);
            transfers.extend(heir.data.map(|data| (heir.pid, table.handle, data)));
            true
        });
    }
    for (heir, handle, data) in transfers {
        send_transfer(ctx, heir, handle, pid, data);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_whereis(ctx: *mut ProcCtx, name: u64) -> u64 {
    if name & TAG_MASK != TAG_ATOM {
        return raise_badarg(unsafe { &mut *ctx });
    }
    let id = TABLES.read().ids.get(&name).copied();
    id.unwrap_or(known().undefined)
}

/// TODO(ets): the properties of a table. BEAM also raises for a reference that
/// was never a table.
#[no_mangle]
pub extern "C" fn mana_rt_ets_info(ctx: *mut ProcCtx, tab: u64) -> u64 {
    if tab & TAG_MASK != TAG_ATOM && tab & 0xF != REF_TAG4 {
        return raise_badarg(unsafe { &mut *ctx });
    }
    match TABLES.read().get(tab) {
        Some(_) => NIL,
        None => known().undefined,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_insert(ctx: *mut ProcCtx, tab: u64, obj: u64, new: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let objs = list_elems(obj).unwrap_or_else(|| vec![obj]);
    let tables = TABLES.read();
    let done = tables
        .open(ctx, tab, Access::Write)
        .and_then(|t| t.insert(&objs, new != 0));
    done.map_or_else(|| raise_badarg(ctx), bool_term)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let found = TABLES
        .read()
        .open(ctx, tab, Access::Read)
        .map(|t| t.lookup(key));
    match found {
        Some(rows) => list_of_rows(ctx, &rows),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup_element(
    ctx: *mut ProcCtx,
    tab: u64,
    key: u64,
    pos: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match lookup_element(ctx, tab, key, pos) {
        Some(Some(v)) => v,
        _ => raise_badarg(ctx),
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
    let ctx = unsafe { &mut *ctx };
    match lookup_element(ctx, tab, key, pos) {
        Some(found) => found.unwrap_or(default),
        None => raise_badarg(ctx),
    }
}

/// None is a badarg, and Some(None) is a key that is not in the table.
fn lookup_element(ctx: &mut ProcCtx, tab: u64, key: u64, pos: u64) -> Option<Option<u64>> {
    let (rows, is_bag) = {
        let tables = TABLES.read();
        let table = tables.open(ctx, tab, Access::Read)?;
        (table.lookup(key), table.is_bag())
    };
    if pos & TAG_MASK != TAG_SMALL {
        return None;
    }
    let index = usize::try_from((pos as i64 >> 3) - 1).ok()?;
    let elems: Vec<u64> = rows
        .iter()
        .map(|&row| tuple_elems(row)?.get(index).copied())
        .collect::<Option<_>>()?;
    Some(match elems.first() {
        Some(_) if is_bag => Some(list_of_rows(ctx, &elems)),
        first => first.copied(),
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_member(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match TABLES.read().open(ctx, tab, Access::Read) {
        Some(t) => bool_term(t.rows.read().contains_key(&t.key(key))),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_first(ctx: *mut ProcCtx, tab: u64) -> u64 {
    step(unsafe { &mut *ctx }, tab, None, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_last(ctx: *mut ProcCtx, tab: u64) -> u64 {
    step(unsafe { &mut *ctx }, tab, None, true)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_next(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    step(unsafe { &mut *ctx }, tab, Some(key), false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_prev(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    step(unsafe { &mut *ctx }, tab, Some(key), true)
}

/// The key after `from`, or the first one. Only an `ordered_set` has a
/// direction, and only there may `from` be missing from the table.
fn step(ctx: &mut ProcCtx, tab: u64, from: Option<u64>, back: bool) -> u64 {
    let tables = TABLES.read();
    let Some(table) = tables.open(ctx, tab, Access::Read) else {
        return raise_badarg(ctx);
    };
    let ordered = table.kind == ORDERED_SET;
    let from = from.map(|key| table.key(key));
    let rows = table.rows.read();
    if !ordered && from.as_ref().is_some_and(|k| !rows.contains_key(k)) {
        return raise_badarg(ctx);
    }
    let start = from.map_or(Bound::Unbounded, Bound::Excluded);
    let found = if ordered && back {
        rows.range((Bound::Unbounded, start)).next_back()
    } else {
        rows.range((start, Bound::Unbounded)).next()
    };
    found
        .and_then(|(_, same)| table.key_of(same[0]))
        .unwrap_or_else(|| atom_intern(b"$end_of_table"))
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_tab2list(ctx: *mut ProcCtx, tab: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let all: Option<Vec<u64>> = TABLES
        .read()
        .open(ctx, tab, Access::Read)
        .map(|t| t.rows.read().values().flatten().copied().collect());
    match all {
        Some(rows) => list_of_rows(ctx, &rows),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_take(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let taken = TABLES
        .read()
        .open(ctx, tab, Access::Write)
        .map(|t| t.rows.write().remove(&t.key(key)).unwrap_or_default());
    match taken {
        Some(rows) => list_of_rows(ctx, &rows),
        None => raise_badarg(ctx),
    }
}

/// `ets:delete/2`
#[no_mangle]
pub extern "C" fn mana_rt_ets_delete(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match TABLES.read().open(ctx, tab, Access::Write) {
        Some(t) => {
            t.rows.write().remove(&t.key(key));
            known().true_a
        }
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_delete_object(ctx: *mut ProcCtx, tab: u64, obj: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let tables = TABLES.read();
    let target = tables
        .open(ctx, tab, Access::Write)
        .and_then(|t| Some((t, t.key_of(obj)?)));
    let Some((table, key)) = target else {
        return raise_badarg(ctx);
    };
    let key = table.key(key);
    let mut rows = table.rows.write();
    if let Some(same) = rows.get_mut(&key) {
        same.retain(|&row| mana_rt_eq_exact(row, obj) == 0);
        if same.is_empty() {
            rows.remove(&key);
        }
    }
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_match(ctx: *mut ProcCtx, tab: u64, pattern: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if ets_match_vars(pattern, &mut Vec::new()).is_err() {
        return raise_badarg(ctx);
    }
    let mut matches: Vec<Vec<(i64, u64)>> = Vec::new();
    {
        let tables = TABLES.read();
        let Some(table) = tables.open(ctx, tab, Access::Read) else {
            return raise_badarg(ctx);
        };
        for &row in table.rows.read().values().flatten() {
            let mut caps = Vec::new();
            if ets_match_term(pattern, row, &mut caps) {
                caps.sort_by_key(|&(n, _)| n);
                matches.push(caps);
            }
        }
    }
    let mut roots = Roots::new(ctx);
    let out = roots.push(NIL);
    for caps in matches.iter().rev() {
        let inner = roots.push(NIL);
        for &(_, v) in caps.iter().rev() {
            roots.prepend(inner, v);
        }
        let inner_list = roots.get(inner);
        roots.truncate(inner);
        roots.prepend(out, inner_list);
    }
    roots.get(out)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_match_delete(ctx: *mut ProcCtx, tab: u64, pattern: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if ets_match_vars(pattern, &mut Vec::new()).is_err() {
        return raise_badarg(ctx);
    }
    match TABLES.read().open(ctx, tab, Access::Write) {
        Some(t) => {
            t.remove(|row| ets_match_term(pattern, row, &mut Vec::new()));
            known().true_a
        }
        None => raise_badarg(ctx),
    }
}

fn ets_match_term(pat: u64, val: u64, caps: &mut Vec<(i64, u64)>) -> bool {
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
        ets_match_vars(head, &mut caps)?;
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

/// Collects the variables of a pattern. Fails if a map key is one.
fn ets_match_vars(pat: u64, out: &mut Vec<i64>) -> Result<(), ()> {
    if let Some(n) = match_var(pat) {
        out.push(n);
    } else if let Some(elems) = tuple_elems(pat) {
        for &e in elems {
            ets_match_vars(e, out)?;
        }
    } else if let Some((p, n)) = map_parts(pat) {
        for i in 0..n {
            let (key, value) = unsafe { (*p.add(1 + i), *p.add(1 + n + i)) };
            let any = key & TAG_MASK == TAG_ATOM && atom_bytes(key) == b"_";
            if any || match_var(key).is_some() {
                return Err(());
            }
            ets_match_vars(value, out)?;
        }
    } else if pat & TAG_MASK == TAG_CONS {
        let p = (pat & !TAG_MASK) as *const u64;
        ets_match_vars(unsafe { *p }, out)?;
        ets_match_vars(unsafe { *p.add(1) }, out)?;
    }
    Ok(())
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
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let clauses = parse_match_spec(&mut roots, spec);
    let tables = TABLES.read();
    let (Some(table), Ok(clauses)) = (tables.open(roots.ctx, tab, Access::Read), clauses) else {
        return raise_badarg(roots.ctx);
    };
    let rows = table.rows.read();
    let hits = rows.values().flatten();
    let n = hits
        .filter(|&&row| row_selected(&roots, &clauses, row))
        .count();
    ((n as u64) << 3) | TAG_SMALL
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_delete(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let clauses = parse_match_spec(&mut roots, spec);
    let tables = TABLES.read();
    let (Some(table), Ok(clauses)) = (tables.open(roots.ctx, tab, Access::Write), clauses) else {
        return raise_badarg(roots.ctx);
    };
    let n = table.remove(|row| row_selected(&roots, &clauses, row));
    (n << 3) | TAG_SMALL
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let Ok(clauses) = parse_match_spec(&mut roots, spec) else {
        return raise_badarg(roots.ctx);
    };
    let mut hits = Vec::new();
    {
        let tables = TABLES.read();
        let Some(table) = tables.open(roots.ctx, tab, Access::Read) else {
            return raise_badarg(roots.ctx);
        };
        for &row in table.rows.read().values().flatten() {
            if let Some((body, caps)) = match_row(&roots, &clauses, row) {
                hits.push((body, caps, row));
            }
        }
    }
    let out = roots.push(NIL);
    for (body, caps, row) in hits.iter().rev() {
        let v = build_match_body(&mut roots, body, caps, *row);
        roots.prepend(out, v);
    }
    roots.get(out)
}

/// Seeds the table `elixir_config` with the URI scheme to default-port entries
/// that `elixir:start/2` inserts on BEAM, for example `{{uri, <<"http">>}, 80}`.
/// The closed world never boots the :elixir application, and URI.default_port/1
/// reads this table. Without it, any HTTP request whose Host header omits a port
/// crashes in the response path.
#[no_mangle]
pub extern "C" fn mana_rt_seed_uri_defaults(ctx: *mut ProcCtx) {
    let ctx = unsafe { &mut *ctx };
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
    let tab = atom_intern(b"elixir_config");
    let options = TableOptions {
        others: Access::Write,
        ..Default::default()
    };
    TABLES.write().add(Some(tab), None, options);
    for &(scheme, port) in defaults {
        let scheme = bytes_to_new_bin(ctx, scheme);
        let key = [(2 << 8) | KIND_TUPLE, uri, scheme];
        let port = ((port << 3) as u64) | TAG_SMALL;
        let row = [(2 << 8) | KIND_TUPLE, key.as_ptr() as u64, port];
        mana_rt_ets_insert(ctx, tab, row.as_ptr() as u64, 0);
    }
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
