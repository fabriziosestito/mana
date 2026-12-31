use std::collections::btree_map::{Entry, OccupiedEntry, VacantEntry};
use std::collections::BTreeMap;
use std::ops::Bound;

use super::*;

pub(crate) static PERSISTENT_TERMS: Mutex<TermMap> = Mutex::new(TermMap::new());

fn put_persistent_term(ctx: &mut ProcCtx, key: u64, val: u64, replace: bool) -> bool {
    let mut terms = PERSISTENT_TERMS.lock();
    match terms.get_mut(key) {
        Some(old) if mana_rt_eq_exact(old.term(), val) == 1 => return true,
        Some(_) if !replace => return false,
        Some(old) => *old = Block::copy(val),
        None => terms.insert(key, Block::copy(val)),
    }
    yield_if_full(ctx);
    true
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_put(ctx: *mut ProcCtx, key: u64, val: u64) -> u64 {
    put_persistent_term(unsafe { &mut *ctx }, key, val, true);
    known().ok
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_put_new(ctx: *mut ProcCtx, key: u64, val: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if put_persistent_term(ctx, key, val, false) {
        known().ok
    } else {
        raise_badarg(ctx)
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_erase(_ctx: *mut ProcCtx, key: u64) -> u64 {
    bool_term(PERSISTENT_TERMS.lock().remove(key))
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_get_all(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let _pin = Pin::new(ctx);
    let all: Vec<(u64, u64)> = PERSISTENT_TERMS.lock().iter().collect();
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for (key, value) in all {
        let pair = tuple_term(roots.ctx, &[key, value]);
        roots.prepend(list, pair);
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_get(
    ctx: *mut ProcCtx,
    key: u64,
    default: u64,
    has_default: u64,
) -> u64 {
    let found = PERSISTENT_TERMS.lock().get(key);
    match found {
        Some(v) => v,
        None if has_default != 0 => default,
        None => raise_badarg(unsafe { &mut *ctx }),
    }
}

/// A key in a runtime table. With `exact`, 1 and 1.0 are two keys.
pub(crate) struct Key {
    /// An atomic, so that the key of a table can move to another row.
    term: AtomicU64,
    /// Compared before the terms, so that few keys need a comparison of terms. It
    /// is 0 where the order of the keys must be that of the terms.
    hash: u32,
    exact: bool,
}

impl Key {
    pub(crate) fn exact(term: u64) -> Key {
        Key {
            term: AtomicU64::new(term),
            hash: 0,
            exact: true,
        }
    }

    pub(crate) fn term(&self) -> u64 {
        self.term.load(Ordering::Relaxed)
    }
}

impl Ord for Key {
    fn cmp(&self, other: &Key) -> std::cmp::Ordering {
        (self.hash.cmp(&other.hash))
            .then_with(|| compare_terms(self.term(), other.term(), self.exact))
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
    data: Option<Block>,
}

/// The rows of each key, in insertion order. The key in the map points into the
/// first row.
#[derive(Default)]
struct Rows {
    map: BTreeMap<Key, Vec<Block>>,
    size: usize,
}

impl Rows {
    fn get(&self, key: &Key) -> &[Block] {
        self.map.get(key).map_or(&[], Vec::as_slice)
    }

    fn take(&mut self, key: &Key) -> Vec<Block> {
        let rows = self.map.remove(key).unwrap_or_default();
        self.size -= rows.len();
        rows
    }
}

/// The process that called `ets:safe_fixtable/2`, and how many times.
struct Fixation {
    pid: usize,
    count: usize,
}

struct Fixed {
    since: std::time::SystemTime,
    by: Vec<Fixation>,
}

/// A lookup returns a pointer to the row.
struct Table {
    id: u64,
    name: u64,
    named: bool,
    kind: u8,
    keypos: usize,
    /// None for a table of the runtime.
    owner: Option<usize>,
    heir: Option<Heir>,
    /// What a process that is not the owner may do.
    others: Access,
    compressed: bool,
    read_concurrency: u64,
    write_concurrency: u64,
    decentralized_counters: u64,
    fixed: Mutex<Option<Fixed>>,
    rows: RwLock<Rows>,
}

impl Fixed {
    /// Takes back `count` calls of a process.
    fn unfix(fixed: &mut Option<Fixed>, pid: usize, count: usize) {
        let Some(Fixed { by, .. }) = fixed else {
            return;
        };
        if let Some(i) = by.iter().position(|f| f.pid == pid) {
            by[i].count = by[i].count.saturating_sub(count);
            if by[i].count == 0 {
                by.remove(i);
            }
        }
        if by.is_empty() {
            *fixed = None;
        }
    }
}

/// A row that a scan found, with its key and its place under that key.
struct Hit {
    row: u64,
    at: Position,
}

/// The rows up to number `taken` of `key` are done.
#[derive(Clone, Copy)]
struct Position {
    key: u64,
    taken: usize,
}

struct Scan {
    /// The only key to look at.
    key: Option<u64>,
    from: Option<Position>,
    back: bool,
    max: usize,
}

impl Table {
    fn handle(&self) -> u64 {
        if self.named {
            self.name
        } else {
            self.id
        }
    }

    fn key(&self, term: u64) -> Key {
        let exact = self.kind != ORDERED_SET;
        Key {
            term: AtomicU64::new(term),
            hash: if exact { phash2_term(term) } else { 0 },
            exact,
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
        if only_new && keys.iter().any(|&k| rows.map.contains_key(&self.key(k))) {
            return Some(false);
        }
        let Rows { map, size } = &mut *rows;
        for (&obj, &key) in objs.iter().zip(&keys) {
            match map.entry(self.key(key)) {
                Entry::Occupied(same)
                    if self.kind == BAG
                        && (same.get().iter())
                            .any(|row| mana_rt_eq_exact(row.term(), obj) == 1) => {}
                Entry::Occupied(mut same) if self.is_bag() => {
                    same.get_mut().push(Block::copy(obj));
                    *size += 1;
                }
                Entry::Occupied(same) => self.replace(same, 0, Block::copy(obj)),
                Entry::Vacant(place) => {
                    self.fill(place, Block::copy(obj));
                    *size += 1;
                }
            }
        }
        Some(true)
    }

    /// Makes the key in the map point into `first`, the first row of the key.
    fn move_key(&self, key: &Key, first: &Block) {
        let term = self.key_of(first.term()).expect("a row has a key");
        key.term.store(term, Ordering::Relaxed);
    }

    fn fill(&self, place: VacantEntry<Key, Vec<Block>>, row: Block) {
        self.move_key(place.key(), &row);
        place.insert(vec![row]);
    }

    fn replace(&self, mut place: OccupiedEntry<Key, Vec<Block>>, i: usize, row: Block) {
        if i == 0 {
            self.move_key(place.key(), &row);
        }
        place.get_mut()[i] = row;
    }

    /// Removes the rows of `key` for which `gone` holds. Returns their number.
    fn remove(&self, rows: &mut Rows, key: u64, gone: impl Fn(u64) -> bool) -> usize {
        let Entry::Occupied(mut place) = rows.map.entry(self.key(key)) else {
            return 0;
        };
        let before = place.get().len();
        place.get_mut().retain(|row| !gone(row.term()));
        let left = place.get().len();
        match place.get().first() {
            Some(first) => self.move_key(place.key(), first),
            None => {
                place.remove();
            }
        }
        rows.size -= before - left;
        before - left
    }

    /// The next rows for which `keep` holds. It must not allocate from the
    /// nursery.
    fn scan(&self, scan: &Scan, keep: impl Fn(u64) -> bool) -> Vec<Hit> {
        let rows = self.rows.read();
        let mut hits = Vec::new();
        let start = scan.from.map(|from| (self.key(from.key), from.taken));
        let mut visit = |key: &Key, same: &[Block]| {
            let done = match &start {
                Some((from, taken)) if from == key => *taken,
                _ => 0,
            };
            for i in done..same.len() {
                let row = same[if scan.back { same.len() - 1 - i } else { i }].term();
                if keep(row) {
                    let at = Position {
                        key: key.term(),
                        taken: i + 1,
                    };
                    hits.push(Hit { row, at });
                }
                if hits.len() == scan.max {
                    return true;
                }
            }
            false
        };
        if let Some(key) = scan.key {
            let key = self.key(key);
            if let Some((key, same)) = rows.map.get_key_value(&key) {
                visit(key, same);
            }
            return hits;
        }
        let from = scan.from.map(|from| self.key(from.key));
        let from = from.map_or(Bound::Unbounded, Bound::Included);
        if scan.back {
            let mut range = rows.map.range((Bound::Unbounded, from)).rev();
            range.any(|(key, same)| visit(key, same));
        } else {
            let mut range = rows.map.range((from, Bound::Unbounded));
            range.any(|(key, same)| visit(key, same));
        }
        hits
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

    fn add(&mut self, name: u64, owner: Option<usize>, options: TableOptions) -> Option<u64> {
        if options.named && self.ids.contains_key(&name) {
            return None;
        }
        let id = make_ref_term();
        if options.named {
            self.ids.insert(name, id);
        }
        // BEAM ignores these options for a table that has one user.
        let private = options.others == Access::None;
        let shared = |option| if private { known().false_a } else { option };
        let table = Table {
            id,
            name,
            named: options.named,
            kind: options.kind,
            keypos: options.keypos,
            owner,
            heir: options.heir,
            others: options.others,
            compressed: options.compressed,
            read_concurrency: shared(options.read_concurrency),
            write_concurrency: shared(options.write_concurrency),
            decentralized_counters: options.decentralized_counters,
            fixed: Mutex::default(),
            rows: RwLock::default(),
        };
        let handle = table.handle();
        self.by_id.insert(id, table);
        Some(handle)
    }

    fn remove(&mut self, tab: u64) -> Option<Table> {
        let table = self.by_id.remove(&self.id(tab))?;
        self.ids.remove(&table.handle());
        Some(table)
    }
}

/// A thread that holds this lock must not allocate from the nursery: a
/// collection waits for every other thread, and one of them can wait for the
/// lock. Lock `Table::rows` after it.
static TABLES: std::sync::LazyLock<RwLock<Tables>> = std::sync::LazyLock::new(Default::default);

/// The terms in the tables and the persistent terms.
pub(crate) fn stored_terms(out: &mut Vec<u64>) {
    for table in TABLES.read().by_id.values() {
        for (key, rows) in &table.rows.read().map {
            out.push(key.term());
            out.extend(rows.iter().map(Block::term));
        }
    }
    let terms = PERSISTENT_TERMS.lock();
    out.extend(terms.iter().flat_map(|(key, value)| [key, value]));
}

pub(crate) fn table_count() -> usize {
    TABLES.read().by_id.len()
}

struct TableOptions {
    kind: u8,
    named: bool,
    keypos: usize,
    others: Access,
    heir: Option<Heir>,
    compressed: bool,
    // Atoms, for ets:info/1,2 only.
    read_concurrency: u64,
    write_concurrency: u64,
    decentralized_counters: u64,
}

impl Default for TableOptions {
    fn default() -> Self {
        TableOptions {
            kind: SET,
            named: false,
            keypos: 1,
            others: Access::Read,
            heir: None,
            compressed: false,
            read_concurrency: known().false_a,
            write_concurrency: known().false_a,
            decentralized_counters: known().false_a,
        }
    }
}

fn access(name: &[u8]) -> Option<Access> {
    Some(match name {
        b"public" => Access::Write,
        b"protected" => Access::Read,
        b"private" => Access::None,
        _ => return None,
    })
}

/// Reads `{heir, none}`, `{heir, Pid}` or `{heir, Pid, Data}`.
fn parse_heir(opt: u64) -> Option<Option<Heir>> {
    let elems = tuple_elems(opt)?;
    if elems.first() != Some(&atom_intern(b"heir")) {
        return None;
    }
    let (pid, data) = match elems[1..] {
        [none] if none == atom_intern(b"none") => return Some(None),
        [pid] => (pid_id(pid)?, None),
        [pid, data] => (pid_id(pid)?, Some(Block::copy(data))),
        _ => return None,
    };
    Some(Some(Heir { pid, data }))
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
                b"compressed" => out.compressed = true,
                name => out.others = access(name)?,
            }
            continue;
        }
        let (name, value) = match *tuple_elems(opt)? {
            [name, value] if atom(name)? != b"heir" => (atom(name)?, value),
            _ => {
                out.heir = parse_heir(opt)?;
                continue;
            }
        };
        match (name, atom(value)) {
            (b"keypos", None) if value & TAG_MASK == TAG_SMALL && value as i64 >> 3 > 0 => {
                out.keypos = value as usize >> 3;
            }
            (b"read_concurrency", Some(b"true" | b"false")) => out.read_concurrency = value,
            (b"write_concurrency", Some(b"true" | b"false" | b"auto")) => {
                out.write_concurrency = value;
            }
            (b"decentralized_counters", Some(b"true" | b"false")) => {
                out.decentralized_counters = value;
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The elements of a proper list.
pub(crate) fn list_elems(list: u64) -> Option<Vec<u64>> {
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

fn list_of(ctx: &mut ProcCtx, terms: &[u64]) -> u64 {
    let mut roots = Roots::new(ctx);
    roots.extend(terms.iter().copied());
    roots.list_from(0)
}

pub(crate) fn bool_term(v: bool) -> u64 {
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
    let handle = options.and_then(|o| TABLES.write().add(name, owner, o));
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
    // A process that is open under the lock has yet to run ets_owner_died.
    let given = {
        let mut tables = TABLES.write();
        let id = tables.id(tab);
        let table = tables.by_id.get_mut(&id).filter(|t| t.owner == Some(me));
        let to = pid_id(pid).filter(|&to| to != me && is_open(global, to));
        table.zip(to).map(|(table, to)| {
            table.owner = Some(to);
            (table.handle(), to)
        })
    };
    let Some((handle, to)) = given else {
        return raise_badarg(ctx);
    };
    let data = promote_term(ctx, data);
    send_transfer(ctx, to, handle, me, data);
    known().true_a
}

fn send_transfer(ctx: &mut ProcCtx, to: usize, handle: u64, from: usize, data: Promoted) {
    let fields = [atom_intern(b"ETS-TRANSFER"), handle, make_pid(from)].map(Promoted::immediate);
    let msg = shared_tuple(ctx, &[fields[0], fields[1], fields[2], data]);
    push_and_wake(ctx, to, msg);
}

/// Gives the tables of a dead process to their heirs, or deletes them. `pid`
/// must be closing, so that no table can still be given to it.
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
            let Some(heir) = heir.filter(|h| is_open(global, h.pid)) else {
                ids.remove(&table.handle());
                return false;
            };
            table.owner = Some(heir.pid);
            let data = heir.data.as_ref().map(Promoted::from);
            transfers.extend(data.map(|data| (heir.pid, table.handle(), data)));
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

/// The items of `ets:info/1`, in its order, and then the items that only
/// `ets:info/2` knows.
const INFO_ITEMS: [&[u8]; 20] = [
    b"id",
    b"decentralized_counters",
    b"read_concurrency",
    b"write_concurrency",
    b"compressed",
    b"memory",
    b"owner",
    b"heir",
    b"name",
    b"size",
    b"node",
    b"named_table",
    b"type",
    b"keypos",
    b"protection",
    b"fixed",
    b"safe_fixed",
    b"safe_fixed_monotonic_time",
    b"binary",
    b"stats",
];
const LISTED_ITEMS: usize = 15;

/// The words of an empty table on BEAM.
const TABLE_WORDS: usize = 305;

fn info_value(ctx: &mut ProcCtx, table: &Table, item: &[u8]) -> Promoted {
    let int = |n: usize| Promoted::immediate(((n as u64) << 3) | TAG_SMALL);
    let atom = |name: &[u8]| Promoted::immediate(atom_intern(name));
    let pid = |id: Option<usize>| id.map_or(atom(b"none"), |id| Promoted::immediate(make_pid(id)));
    Promoted::immediate(match item {
        b"id" => table.id,
        b"decentralized_counters" => table.decentralized_counters,
        b"read_concurrency" => table.read_concurrency,
        b"write_concurrency" => table.write_concurrency,
        b"compressed" => bool_term(table.compressed),
        b"memory" => {
            let rows = table.rows.read();
            let rows: usize = rows.map.values().flatten().map(Block::words).sum();
            return int(TABLE_WORDS + rows);
        }
        b"owner" => return pid(table.owner),
        b"heir" => return pid(table.heir.as_ref().map(|heir| heir.pid)),
        b"name" => table.name,
        b"size" => return int(table.rows.read().size),
        b"node" => node_name(),
        b"named_table" => bool_term(table.named),
        b"type" => {
            return atom(match table.kind {
                ORDERED_SET => b"ordered_set",
                BAG => b"bag",
                DUPLICATE_BAG => b"duplicate_bag",
                _ => b"set",
            })
        }
        b"keypos" => return int(table.keypos),
        b"protection" => {
            return atom(match table.others {
                Access::Write => b"public",
                Access::Read => b"protected",
                Access::None => b"private",
            })
        }
        b"binary" => NIL,
        b"fixed" => bool_term(table.fixed.lock().is_some()),
        _ => {
            let fixed = table.fixed.lock();
            let Some(Fixed { since, by }) = &*fixed else {
                return atom(b"false");
            };
            let time = if item == b"safe_fixed" {
                let since = since.duration_since(std::time::UNIX_EPOCH);
                let micros = since.map_or(0, |d| d.as_micros()) as usize;
                let secs = micros / 1_000_000;
                let parts = [secs / 1_000_000, secs % 1_000_000, micros % 1_000_000];
                shared_tuple(ctx, &parts.map(int))
            } else {
                let elapsed = since.elapsed().unwrap_or_default();
                let since = monotonic_epoch().elapsed().saturating_sub(elapsed);
                int(since.as_nanos() as usize)
            };
            let by: Vec<Promoted> = (by.iter())
                .map(|f| shared_tuple(ctx, &[pid(Some(f.pid)), int(f.count)]))
                .collect();
            let by = shared_list(ctx, &by);
            return shared_tuple(ctx, &[time, by]);
        }
    })
}

/// BEAM also raises for a reference that was never a table.
fn info(ctx: &mut ProcCtx, tab: u64, item: Option<&[u8]>) -> u64 {
    if tab & TAG_MASK != TAG_ATOM && tab & 0xF != REF_TAG4 {
        return raise_badarg(ctx);
    }
    let tables = TABLES.read();
    let Some(table) = tables.get(tab) else {
        return known().undefined;
    };
    if let Some(item) = item {
        return info_value(ctx, table, item).term();
    }
    let pairs: Vec<Promoted> = (INFO_ITEMS[..LISTED_ITEMS].iter())
        .map(|&item| {
            let value = info_value(ctx, table, item);
            shared_tuple(ctx, &[Promoted::immediate(atom_intern(item)), value])
        })
        .collect();
    shared_list(ctx, &pairs).term()
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_info(ctx: *mut ProcCtx, tab: u64) -> u64 {
    info(unsafe { &mut *ctx }, tab, None)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_info2(ctx: *mut ProcCtx, tab: u64, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let name = (item & TAG_MASK == TAG_ATOM).then(|| atom_bytes(item));
    match name.filter(|name| INFO_ITEMS.contains(name)) {
        // The state of the hash table of BEAM.
        Some(b"stats") => raise_pair(ctx, atom_intern(b"unsupported_ets_info"), item),
        Some(name) => info(ctx, tab, Some(name)),
        None => raise_badarg(ctx),
    }
}

/// `ets:internal_request_all/0`: the caller waits for one message from each
/// scheduler.
#[no_mangle]
pub extern "C" fn mana_rt_ets_request_all(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let request = make_ref_term();
    let handles: Vec<Promoted> = {
        let tables = TABLES.read();
        let handles = tables.by_id.values().map(Table::handle);
        handles.map(Promoted::immediate).collect()
    };
    let mut all = shared_list(ctx, &handles);
    for _ in 0..ctx.global.scheds.len() {
        let msg = shared_tuple(ctx, &[Promoted::immediate(request), all]);
        push_and_wake(ctx, ctx.current, msg);
        all = Promoted::immediate(NIL);
    }
    request
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_rename(ctx: *mut ProcCtx, tab: u64, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut tables = TABLES.write();
    let id = tables.id(tab);
    let allowed = tables.open(ctx, tab, Access::Write).is_some();
    let Tables { by_id, ids } = &mut *tables;
    let table = by_id.get_mut(&id).filter(|_| allowed);
    let Some(table) =
        table.filter(|t| name & TAG_MASK == TAG_ATOM && !(t.named && ids.contains_key(&name)))
    else {
        return raise_badarg(ctx);
    };
    if table.named {
        ids.remove(&table.name);
        ids.insert(name, id);
    }
    table.name = name;
    table.handle()
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_setopts(ctx: *mut ProcCtx, tab: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut others = None;
    let mut heir = None;
    let mut read = |opt: u64| match option_pair(opt) {
        Some((b"protection", value)) if value & TAG_MASK == TAG_ATOM => {
            others = Some(access(atom_bytes(value))?);
            Some(())
        }
        _ => {
            heir = Some(parse_heir(opt)?);
            Some(())
        }
    };
    let opts = list_elems(opts).unwrap_or_else(|| vec![opts]);
    let valid = opts.into_iter().try_for_each(&mut read).is_some();
    let me = ctx.current;
    let mut tables = TABLES.write();
    let id = tables.id(tab);
    let table = tables.by_id.get_mut(&id);
    let Some(table) = table.filter(|t| valid && t.owner == Some(me)) else {
        return raise_badarg(ctx);
    };
    table.others = others.unwrap_or(table.others);
    if let Some(heir) = heir {
        table.heir = heir;
    }
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_safe_fixtable(ctx: *mut ProcCtx, tab: u64, fix: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let me = ctx.current;
    let tables = TABLES.read();
    let table = tables.open(ctx, tab, Access::Read);
    let (Some(table), Some(fix)) = (table, as_bool(fix)) else {
        return raise_badarg(ctx);
    };
    let mut fixed = table.fixed.lock();
    if !fix {
        Fixed::unfix(&mut fixed, me, 1);
        return known().true_a;
    }
    cur_proc(ctx).fixes_tables.store(true, Ordering::Release);
    let fixed = fixed.get_or_insert_with(|| Fixed {
        since: std::time::SystemTime::now(),
        by: Vec::new(),
    });
    match fixed.by.iter_mut().find(|f| f.pid == me) {
        Some(mine) => mine.count += 1,
        None => fixed.by.push(Fixation { pid: me, count: 1 }),
    }
    known().true_a
}

/// Releases the fixations of a dead process.
pub(crate) fn unfix_tables(pid: usize) {
    for table in TABLES.read().by_id.values() {
        Fixed::unfix(&mut table.fixed.lock(), pid, usize::MAX);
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
    yield_if_full(ctx);
    done.map_or_else(|| raise_badarg(ctx), bool_term)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut roots = Roots::new(ctx);
    let found = TABLES
        .read()
        .open(roots.ctx, tab, Access::Read)
        .map(|t| roots.extend(t.rows.read().get(&t.key(key)).iter().map(Block::term)));
    match found {
        Some(()) => roots.list_from(0),
        None => raise_badarg(roots.ctx),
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
    let tables = TABLES.read();
    let table = tables.open(ctx, tab, Access::Read)?;
    let index = usize::try_from(small_int(pos)? - 1).ok()?;
    let elems: Vec<u64> = (table.rows.read().get(&table.key(key)).iter())
        .map(|row| tuple_elems(row.term())?.get(index).copied())
        .collect::<Option<_>>()?;
    let is_bag = table.is_bag();
    drop(tables);
    Some(match elems.first() {
        Some(_) if is_bag => Some(list_of(ctx, &elems)),
        first => first.copied(),
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_member(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match TABLES.read().open(ctx, tab, Access::Read) {
        Some(t) => bool_term(t.rows.read().map.contains_key(&t.key(key))),
        None => raise_badarg(ctx),
    }
}

/// The key after `from`, or the first one, and its rows. Only an `ordered_set`
/// has a direction. Another table must have `from` or be fixed.
type Step = Option<(u64, Vec<u64>)>;

fn step(ctx: &ProcCtx, tab: u64, from: Option<u64>, back: bool) -> Result<Step, ()> {
    let tables = TABLES.read();
    let table = tables.open(ctx, tab, Access::Read).ok_or(())?;
    let ordered = table.kind == ORDERED_SET;
    let from = from.map(|key| table.key(key));
    let rows = table.rows.read();
    let known = |key: &Key| rows.map.contains_key(key) || table.fixed.lock().is_some();
    if !ordered && !from.as_ref().is_none_or(known) {
        return Err(());
    }
    let start = from.map_or(Bound::Unbounded, Bound::Excluded);
    let found = if ordered && back {
        rows.map.range((Bound::Unbounded, start)).next_back()
    } else {
        rows.map.range((start, Bound::Unbounded)).next()
    };
    Ok(found.map(|(key, same)| (key.term(), same.iter().map(Block::term).collect())))
}

fn step_key(ctx: *mut ProcCtx, tab: u64, from: Option<u64>, back: bool) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match step(ctx, tab, from, back) {
        Ok(Some((key, _))) => key,
        Ok(None) => end_of_table(),
        Err(()) => raise_badarg(ctx),
    }
}

/// `{Key, Rows}`
fn step_lookup(ctx: *mut ProcCtx, tab: u64, from: Option<u64>, back: bool) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (key, rows) = match step(ctx, tab, from, back) {
        Ok(Some(found)) => found,
        Ok(None) => return end_of_table(),
        Err(()) => return raise_badarg(ctx),
    };
    let mut roots = Roots::new(ctx);
    let key = roots.push(key);
    let rows = list_of(roots.ctx, &rows);
    let key = roots.get(key);
    tuple2(&mut roots, key, rows)
}

fn end_of_table() -> u64 {
    atom_intern(b"$end_of_table")
}

fn tuple2(roots: &mut Roots, a: u64, b: u64) -> u64 {
    let base = roots.push(a);
    roots.push(b);
    let t = alloc_nursery(roots.ctx, 3);
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = roots.get(base);
        *t.add(2) = roots.get(base + 1);
    }
    roots.truncate(base);
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_first(ctx: *mut ProcCtx, tab: u64) -> u64 {
    step_key(ctx, tab, None, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_last(ctx: *mut ProcCtx, tab: u64) -> u64 {
    step_key(ctx, tab, None, true)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_next(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    step_key(ctx, tab, Some(key), false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_prev(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    step_key(ctx, tab, Some(key), true)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_first_lookup(ctx: *mut ProcCtx, tab: u64) -> u64 {
    step_lookup(ctx, tab, None, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_last_lookup(ctx: *mut ProcCtx, tab: u64) -> u64 {
    step_lookup(ctx, tab, None, true)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_next_lookup(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    step_lookup(ctx, tab, Some(key), false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_prev_lookup(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    step_lookup(ctx, tab, Some(key), true)
}

/// The rows of key number `i`, from 0 on.
#[no_mangle]
pub extern "C" fn mana_rt_ets_slot(ctx: *mut ProcCtx, tab: u64, i: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let i = small_int(i).and_then(|i| usize::try_from(i).ok());
    let found = i.and_then(|i| {
        let tables = TABLES.read();
        let rows = tables.open(ctx, tab, Access::Read)?.rows.read();
        let terms = |same: &Vec<Block>| same.iter().map(Block::term).collect();
        (i <= rows.map.len()).then(|| rows.map.values().nth(i).map(terms))
    });
    match found {
        Some(Some(rows)) => {
            let rows: Vec<u64> = rows;
            list_of(ctx, &rows)
        }
        Some(None) => end_of_table(),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_take(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let taken = TABLES
        .read()
        .open(ctx, tab, Access::Write)
        .map(|t| t.rows.write().take(&t.key(key)));
    match taken {
        Some(rows) => {
            let rows: Vec<u64> = rows.iter().map(Block::term).collect();
            list_of(ctx, &rows)
        }
        None => raise_badarg(ctx),
    }
}

/// `ets:internal_delete_all/2`: the number of rows that were there.
#[no_mangle]
pub extern "C" fn mana_rt_ets_delete_all(ctx: *mut ProcCtx, tab: u64, _: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let gone = TABLES
        .read()
        .open(ctx, tab, Access::Write)
        .map(|t| std::mem::take(&mut *t.rows.write()).size);
    match gone {
        Some(n) => ((n as u64) << 3) | TAG_SMALL,
        None => raise_badarg(ctx),
    }
}

/// `ets:delete/2`
#[no_mangle]
pub extern "C" fn mana_rt_ets_delete(ctx: *mut ProcCtx, tab: u64, key: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match TABLES.read().open(ctx, tab, Access::Write) {
        Some(t) => {
            t.rows.write().take(&t.key(key));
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
    let same_row = |row| mana_rt_eq_exact(row, obj) == 1;
    table.remove(&mut table.rows.write(), key, same_row);
    known().true_a
}

/// The next rows that a match spec can take. The spec itself runs without the
/// lock, because it can collect. The pin keeps the rows and the keys of the
/// result alive, so this is a snapshot.
fn scan(
    _pin: &Pin,
    roots: &Roots,
    tab: u64,
    clauses: &[Clause],
    access: Access,
    from: Option<Position>,
    back: bool,
    max: usize,
) -> Option<Vec<Hit>> {
    let tables = TABLES.read();
    let table = tables.open(roots.ctx, tab, access)?;
    let scan = Scan {
        key: ground_key(roots, clauses, table.keypos),
        from,
        back: back && table.kind == ORDERED_SET,
        max,
    };
    Some(table.scan(&scan, |row| may_match(roots, clauses, row)))
}

fn run_on_row(roots: &mut Roots, clauses: &[Clause], row: u64) -> Option<u64> {
    let object = roots.push(row);
    let result = run_match_spec(roots, clauses, object);
    roots.truncate(object);
    result
}

/// `[{Pattern, [], [Result]}]`
fn pattern_spec(ctx: &mut ProcCtx, pattern: u64, result: &[u8]) -> u64 {
    let mut roots = Roots::new(ctx);
    let pattern = roots.push(pattern);
    let p = alloc_nursery(roots.ctx, 8);
    unsafe {
        *p = atom_intern(result);
        *p.add(1) = NIL;
        *p.add(2) = (3 << 8) | KIND_TUPLE;
        *p.add(3) = roots.get(pattern);
        *p.add(4) = NIL;
        *p.add(5) = p as u64 | TAG_CONS;
        *p.add(6) = p.add(2) as u64;
        *p.add(7) = NIL;
        p.add(6) as u64 | TAG_CONS
    }
}

/// The result of `match` and of `match_object`.
fn match_result(whole: u64) -> &'static [u8] {
    if whole != 0 {
        b"$_"
    } else {
        b"$$"
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_match(ctx: *mut ProcCtx, tab: u64, pattern: u64, whole: u64) -> u64 {
    let spec = pattern_spec(unsafe { &mut *ctx }, pattern, match_result(whole));
    mana_rt_ets_select(ctx, tab, spec, 0)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_match_limit(
    ctx: *mut ProcCtx,
    tab: u64,
    pattern: u64,
    limit: u64,
    whole: u64,
) -> u64 {
    let spec = pattern_spec(unsafe { &mut *ctx }, pattern, match_result(whole));
    mana_rt_ets_select_limit(ctx, tab, spec, limit, 0)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select(ctx: *mut ProcCtx, tab: u64, spec: u64, back: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let Ok(clauses) = parse_match_spec(&mut roots, spec) else {
        return raise_badarg(roots.ctx);
    };
    let all = usize::MAX;
    let pin = Pin::new(roots.ctx);
    let Some(hits) = scan(
        &pin,
        &roots,
        tab,
        &clauses,
        Access::Read,
        None,
        back != 0,
        all,
    ) else {
        return raise_badarg(roots.ctx);
    };
    let out = roots.push(NIL);
    for hit in hits.iter().rev() {
        if let Some(v) = run_on_row(&mut roots, &clauses, hit.row) {
            roots.prepend(out, v);
        }
    }
    roots.get(out)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_limit(
    ctx: *mut ProcCtx,
    tab: u64,
    spec: u64,
    limit: u64,
    back: u64,
) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let spec = roots.push(spec);
    match small_int(limit).and_then(|n| usize::try_from(n).ok()) {
        Some(limit) if limit > 0 => select_chunk(roots, tab, spec, limit, None, back != 0),
        _ => raise_badarg(roots.ctx),
    }
}

/// The next chunk of `select`, `select_reverse`, `match` or `match_object`.
#[no_mangle]
pub extern "C" fn mana_rt_ets_select_next(ctx: *mut ProcCtx, continuation: u64) -> u64 {
    if continuation == end_of_table() {
        return continuation;
    }
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let parts = tuple_elems(continuation).and_then(|elems| {
        let &[tab, key, _, limit, compiled, _, taken, back] = elems else {
            return None;
        };
        let count = |t: u64| usize::try_from(small_int(t)?).ok();
        let taken = count(taken)?;
        let limit = count(limit).filter(|&n| n > 0)?;
        let spec = roots.push(compiled_spec(compiled)?);
        Some((tab, Position { key, taken }, spec, limit, count(back)? != 0))
    });
    match parts {
        Some((tab, from, spec, limit, back)) => {
            select_chunk(roots, tab, spec, limit, Some(from), back)
        }
        None => raise_badarg(roots.ctx),
    }
}

/// The result is `{Results, Continuation}` with `limit` results. At the end of
/// the table it has fewer, and the continuation is `'$end_of_table'`. The
/// continuation has the layout that `ets:repair_continuation/2` knows from
/// BEAM: `{Table, Key, [], Limit, CompiledSpec, [], Taken, Back}`.
fn select_chunk(
    mut roots: Roots,
    tab: u64,
    spec: usize,
    limit: usize,
    from: Option<Position>,
    back: bool,
) -> u64 {
    // Most specs take most rows that match the pattern.
    const MIN_BATCH: usize = 32;
    let term = roots.get(spec);
    let Ok(clauses) = parse_match_spec(&mut roots, term) else {
        return raise_badarg(roots.ctx);
    };
    let from_key = roots.push(from.map_or(NIL, |from| from.key));
    let mut taken = from.map(|from| from.taken);
    let first = roots.len();
    let pin = Pin::new(roots.ctx);
    let mut last = None;
    'scan: loop {
        let max = (limit - (roots.len() - first)).clamp(MIN_BATCH, MIN_BATCH.max(limit));
        let key = roots.get(from_key);
        let from = taken.map(|taken| Position { key, taken });
        let Some(hits) = scan(&pin, &roots, tab, &clauses, Access::Read, from, back, max) else {
            return raise_badarg(roots.ctx);
        };
        for hit in &hits {
            if let Some(v) = run_on_row(&mut roots, &clauses, hit.row) {
                roots.push(v);
                if roots.len() - first == limit {
                    last = Some(hit.at);
                    break 'scan;
                }
            }
        }
        match hits.last() {
            Some(hit) if hits.len() == max => {
                roots.set(from_key, hit.at.key);
                taken = Some(hit.at.taken);
            }
            _ => break,
        }
    }
    let end = roots.len();
    if end == first {
        return end_of_table();
    }
    let list = roots.list_from(first);
    let list = roots.push(list);
    let Some(at) = last else {
        let results = roots.get(list);
        return tuple2(&mut roots, results, end_of_table());
    };
    let term = roots.get(spec);
    let compiled = pair_term(roots.ctx, COMPILED, term);
    let compiled = roots.push(compiled);
    let small = |n: usize| ((n as u64) << 3) | TAG_SMALL;
    let p = alloc_nursery(roots.ctx, 9);
    let fields = [
        tab,
        at.key,
        NIL,
        small(limit),
        roots.get(compiled),
        NIL,
        small(at.taken),
        small(back as usize),
    ];
    unsafe {
        *p = (8 << 8) | KIND_TUPLE;
        for (i, field) in fields.into_iter().enumerate() {
            *p.add(1 + i) = field;
        }
    }
    let results = roots.get(list);
    tuple2(&mut roots, results, p as u64)
}

/// `select_count` and `select_delete` take a row only if the result is `true`.
fn true_hits(
    pin: &Pin,
    roots: &mut Roots,
    tab: u64,
    spec: u64,
    access: Access,
) -> Option<Vec<Hit>> {
    let clauses = parse_match_spec(roots, spec).ok()?;
    let mut hits = scan(pin, roots, tab, &clauses, access, None, false, usize::MAX)?;
    hits.retain(|hit| run_on_row(roots, &clauses, hit.row) == Some(known().true_a));
    Some(hits)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_count(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let pin = Pin::new(roots.ctx);
    match true_hits(&pin, &mut roots, tab, spec, Access::Read) {
        Some(hits) => ((hits.len() as u64) << 3) | TAG_SMALL,
        None => raise_badarg(roots.ctx),
    }
}

/// `ets:internal_select_delete/2`
#[no_mangle]
pub extern "C" fn mana_rt_ets_select_delete(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let pin = Pin::new(roots.ctx);
    let hits = true_hits(&pin, &mut roots, tab, spec, Access::Write);
    let gone = hits.and_then(|hits| {
        let tables = TABLES.read();
        let table = tables.open(roots.ctx, tab, Access::Write)?;
        let mut rows = table.rows.write();
        // A row that another process replaced in the meantime stays.
        let gone = |hit: &Hit| table.remove(&mut rows, hit.at.key, |row| row == hit.row);
        Some(hits.iter().map(gone).sum::<usize>())
    });
    match gone {
        Some(n) => ((n as u64) << 3) | TAG_SMALL,
        None => raise_badarg(roots.ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_replace(ctx: *mut ProcCtx, tab: u64, spec: u64) -> u64 {
    let mut roots = Roots::new(unsafe { &mut *ctx });
    match select_replace(&mut roots, tab, spec) {
        Some(n) => ((n as u64) << 3) | TAG_SMALL,
        None => raise_badarg(roots.ctx),
    }
}

fn select_replace(roots: &mut Roots, tab: u64, spec: u64) -> Option<usize> {
    let keypos = {
        let tables = TABLES.read();
        let table = tables.open(roots.ctx, tab, Access::Write)?;
        (table.kind != BAG).then_some(table.keypos)?
    };
    if !keeps_key(spec, keypos)? {
        return None;
    }
    let clauses = parse_match_spec(roots, spec).ok()?;
    let pin = Pin::new(roots.ctx);
    let hits = scan(
        &pin,
        roots,
        tab,
        &clauses,
        Access::Write,
        None,
        false,
        usize::MAX,
    )?;
    let mut replaced = 0;
    for hit in hits {
        let Some(new) = run_on_row(roots, &clauses, hit.row) else {
            continue;
        };
        let new = Block::copy(new);
        let tables = TABLES.read();
        let table = tables.open(roots.ctx, tab, Access::Write)?;
        let mut rows = table.rows.write();
        if let Entry::Occupied(place) = rows.map.entry(table.key(hit.at.key)) {
            let new_key = table.key_of(new.term());
            let same_key = new_key.is_some_and(|k| table.key(k) == *place.key());
            let is_hit = |row: &Block| row.term() == hit.row;
            // Another process can have deleted a row before this one.
            let i = Some(hit.at.taken - 1)
                .filter(|&i| place.get().get(i).is_some_and(is_hit))
                .or_else(|| place.get().iter().position(is_hit));
            if let (true, Some(i)) = (same_key, i) {
                table.replace(place, i, new);
                replaced += 1;
            }
        }
    }
    Some(replaced)
}

/// Changes the first row of `key` with `change`, which gets the fields. The
/// result is None if the table has no such key and there is no default. No step
/// collects, so the terms can be young, and a row that another process replaces
/// keeps its memory until the end.
fn update_row<T>(
    ctx: &mut ProcCtx,
    tab: u64,
    key: u64,
    default: Option<u64>,
    change: impl Fn(&mut ProcCtx, usize, &mut [u64]) -> Option<T>,
) -> Result<Option<T>, ()> {
    let default = match default {
        Some(row) => Some(tuple_elems(row).ok_or(())?),
        None => None,
    };
    loop {
        let (old, keypos) = {
            let tables = TABLES.read();
            let table = tables.open(ctx, tab, Access::Write).ok_or(())?;
            if table.is_bag() {
                return Err(());
            }
            let old = table
                .rows
                .read()
                .get(&table.key(key))
                .first()
                .map(Block::term);
            (old, table.keypos)
        };
        let old_fields = old.and_then(tuple_elems);
        let fields = old_fields.or(default);
        let Some(fields) = fields else {
            return Ok(None);
        };
        let mut row = Vec::with_capacity(1 + fields.len());
        row.push(((fields.len() as u64) << 8) | KIND_TUPLE);
        row.extend(fields);
        let fields = &mut row[1..];
        if old.is_none() {
            *fields.get_mut(keypos - 1).ok_or(())? = key;
        }
        let result = change(ctx, keypos, fields).ok_or(())?;
        if old_fields.is_some_and(|old| old == fields) {
            return Ok(Some(result));
        }
        let tables = TABLES.read();
        let table = tables.open(ctx, tab, Access::Write).ok_or(())?;
        let mut rows = table.rows.write();
        let Rows { map, size } = &mut *rows;
        let place = map.entry(table.key(key));
        let current = match &place {
            Entry::Occupied(same) => Some(same.get()[0].term()),
            Entry::Vacant(_) => None,
        };
        if current != old {
            continue;
        }
        let row = Block::copy(row.as_ptr() as u64);
        match place {
            Entry::Occupied(same) => table.replace(same, 0, row),
            Entry::Vacant(place) => {
                table.fill(place, row);
                *size += 1;
            }
        }
        yield_if_full(ctx);
        return Ok(Some(result));
    }
}

/// The field at a position that is not the key.
fn field_at(fields: &mut [u64], keypos: usize, pos: u64) -> Option<&mut u64> {
    let pos = usize::try_from(small_int(pos)?).ok()?;
    fields
        .get_mut(pos.checked_sub(1)?)
        .filter(|_| pos != keypos)
}

/// `default` is 0 for `update_element/3`.
#[no_mangle]
pub extern "C" fn mana_rt_ets_update_element(
    ctx: *mut ProcCtx,
    tab: u64,
    key: u64,
    spec: u64,
    default: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let specs = list_elems(spec).unwrap_or_else(|| vec![spec]);
    let pairs = specs.into_iter().map(|t| match tuple_elems(t) {
        Some(&[pos, value]) if small_int(pos).is_some() => Some((pos, value)),
        _ => None,
    });
    let Some(pairs) = pairs.collect::<Option<Vec<_>>>() else {
        return raise_badarg(ctx);
    };
    let default = (default != 0).then_some(default);
    let done = update_row(ctx, tab, key, default, |_, keypos, fields| {
        for &(pos, value) in &pairs {
            *field_at(fields, keypos, pos)? = value;
        }
        Some(())
    });
    match done {
        Ok(found) => bool_term(found.is_some()),
        Err(()) => raise_badarg(ctx),
    }
}

/// `{Pos, Incr}` or `{Pos, Incr, Threshold, SetValue}`
struct CounterOp {
    /// None is the field after the key.
    pos: Option<u64>,
    incr: u64,
    limit: Option<(u64, u64)>,
}

impl CounterOp {
    fn read(t: u64) -> Option<CounterOp> {
        let int = |t: u64| is_int_term(t).then_some(t);
        let (pos, incr, limit) = match *tuple_elems(t)? {
            [pos, incr] => (pos, incr, None),
            [pos, incr, threshold, value] => (pos, incr, Some((int(threshold)?, int(value)?))),
            _ => return None,
        };
        Some(CounterOp {
            pos: Some(pos),
            incr: int(incr)?,
            limit,
        })
    }

    fn apply(&self, ctx: &mut ProcCtx, keypos: usize, fields: &mut [u64]) -> Option<u64> {
        let next = (((keypos + 1) as u64) << 3) | TAG_SMALL;
        let field = field_at(fields, keypos, self.pos.unwrap_or(next))?;
        if !is_int_term(*field) {
            return None;
        }
        let mut value = mana_rt_arith(ctx, AR_ADD, *field, self.incr);
        if let Some((threshold, reset)) = self.limit {
            let up = compare_terms(self.incr, TAG_SMALL, true).is_ge();
            let over = compare_terms(value, threshold, true);
            if if up { over.is_gt() } else { over.is_lt() } {
                value = reset;
            }
        }
        *field = value;
        Some(value)
    }
}

/// `default` is 0 for `update_counter/3`.
#[no_mangle]
pub extern "C" fn mana_rt_ets_update_counter(
    ctx: *mut ProcCtx,
    tab: u64,
    key: u64,
    op: u64,
    default: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let list = list_elems(op);
    let ops = match &list {
        Some(ops) => ops.iter().map(|&op| CounterOp::read(op)).collect(),
        None if is_int_term(op) => Some(vec![CounterOp {
            pos: None,
            incr: op,
            limit: None,
        }]),
        None => CounterOp::read(op).map(|op| vec![op]),
    };
    let Some(ops) = ops else {
        return raise_badarg(ctx);
    };
    let default = (default != 0).then_some(default);
    let done = update_row(ctx, tab, key, default, |ctx, keypos, fields| {
        let values = ops.iter().map(|op| op.apply(ctx, keypos, fields));
        values.collect::<Option<Vec<u64>>>()
    });
    let Ok(Some(values)) = done else {
        return raise_badarg(ctx);
    };
    if list.is_none() {
        return values[0];
    }
    list_of(ctx, &values)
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

/// Creates a named table that no process owns.
pub(crate) fn add_public_table(name: u64) {
    let options = TableOptions {
        named: true,
        others: Access::Write,
        ..Default::default()
    };
    TABLES.write().add(name, None, options);
}

/// Creates the table `elixir_config` with the entries that `elixir:start/2` and
/// the command line insert on BEAM. The closed world never boots the :elixir
/// application, and `URI.default_port/1` and `System.argv/0` read this table.
#[no_mangle]
pub extern "C" fn mana_rt_seed_elixir_config(ctx: *mut ProcCtx) {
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
    add_public_table(tab);
    for &(scheme, port) in defaults {
        let scheme = bytes_to_new_bin(ctx, scheme);
        let key = [(2 << 8) | KIND_TUPLE, uri, scheme];
        let port = ((port << 3) as u64) | TAG_SMALL;
        let row = [(2 << 8) | KIND_TUPLE, key.as_ptr() as u64, port];
        mana_rt_ets_insert(ctx, tab, row.as_ptr() as u64, 0);
    }
    let mut roots = Roots::new(ctx);
    let argv = roots.push(NIL);
    for arg in std::env::args_os().skip(1).collect::<Vec<_>>().iter().rev() {
        let arg = bytes_to_new_bin(roots.ctx, arg.as_encoded_bytes());
        roots.prepend(argv, arg);
    }
    let settings: [(&[u8], u64); 3] = [
        (b"argv", roots.get(argv)),
        (b"no_halt", known().false_a),
        (b"at_exit", NIL),
    ];
    for (key, value) in settings {
        let row = [(2 << 8) | KIND_TUPLE, atom_intern(key), value];
        mana_rt_ets_insert(roots.ctx, tab, row.as_ptr() as u64, 0);
    }
}
