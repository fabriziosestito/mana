//! ets and persistent_term. All access to terms goes through `heap.rs`.

use std::ops::Bound;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::{Mutex, RwLock};
use rustc_hash::FxHashMap;

use super::blocks::{Block, Pin, TermMap};
use super::heap::{Arg, Ctx, Heap, Hold, Ret, Root, Shared, Term};
use super::match_spec::{
    compiled_spec, ground_key, keeps_key, may_match, parse_match_spec, run_match_spec, Clause,
    COMPILED,
};
use super::rows::{Key, Place, Rows};
use super::system::monotonic_epoch;
use super::AR_ADD;

pub(crate) static PERSISTENT_TERMS: Mutex<TermMap> = Mutex::new(TermMap::new());

fn put_persistent_term(heap: &Heap, key: Term, value: Term, replace: bool) -> bool {
    let mut terms = PERSISTENT_TERMS.lock();
    match terms.get(key) {
        Some(old) if old.read(heap).eq_exact(value) => return true,
        Some(_) if !replace => return false,
        _ => terms.insert(key, Block::of(value)),
    };
    heap.yield_if_full();
    true
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_put(ctx: Ctx, key: Arg, val: Arg) -> Ret {
    let (heap, [key, val]) = Heap::enter(ctx, [key, val]);
    put_persistent_term(&heap, heap.get(key), heap.get(val), true);
    Term::atom(b"ok").into()
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_put_new(ctx: Ctx, key: Arg, val: Arg) -> Ret {
    let (heap, [key, val]) = Heap::enter(ctx, [key, val]);
    if put_persistent_term(&heap, heap.get(key), heap.get(val), false) {
        Term::atom(b"ok").into()
    } else {
        heap.badarg()
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_erase(ctx: Ctx, key: Arg) -> Ret {
    let (heap, [key]) = Heap::enter(ctx, [key]);
    Term::bool(PERSISTENT_TERMS.lock().remove(heap.get(key))).into()
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_get_all(ctx: Ctx) -> Ret {
    let (mut heap, []) = Heap::enter(ctx, []);
    let pin = heap.pin();
    let all: Vec<(Term, Term)> = (PERSISTENT_TERMS.lock().iter())
        .map(|(key, value)| (key.read(&pin), value.read(&pin)))
        .collect();
    let list = heap.root(Term::NIL);
    for (key, value) in all {
        let mark = heap.mark();
        heap.root(key);
        heap.root(value);
        let pair = heap.tuple_from(mark);
        heap.prepend(list, pair);
        heap.truncate(mark);
    }
    heap.ret(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_pt_get(ctx: Ctx, key: Arg, default: Arg, has_default: u64) -> Ret {
    let (heap, [key, default]) = Heap::enter(ctx, [key, default]);
    let found =
        (PERSISTENT_TERMS.lock().get(heap.get(key))).map(|value| heap.root(value.read(&heap)));
    match found {
        Some(value) => heap.ret(value),
        None if has_default != 0 => heap.ret(default),
        None => heap.badarg(),
    }
}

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

/// The process that called `ets:safe_fixtable/2`, and how many times.
struct Fixation {
    pid: usize,
    count: usize,
}

struct Fixed {
    since: SystemTime,
    by: Vec<Fixation>,
}

/// A lookup returns a pointer to the row.
struct Table {
    id: Term<'static>,
    name: Term<'static>,
    named: bool,
    kind: u8,
    keypos: usize,
    /// None for a table of the runtime.
    owner: Option<usize>,
    heir: Option<Heir>,
    /// What a process that is not the owner may do.
    others: Access,
    compressed: bool,
    read_concurrency: Term<'static>,
    write_concurrency: Term<'static>,
    decentralized_counters: Term<'static>,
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

/// A row that a scan found, with its key and its place under that key. The pin of
/// the scan keeps them.
struct Hit<'p> {
    row: Term<'p>,
    at: Position<'p>,
}

/// The rows up to number `taken` of `key` are done.
#[derive(Clone, Copy)]
struct Position<'h> {
    key: Term<'h>,
    taken: usize,
}

struct Scan<'h> {
    /// The only key to look at.
    key: Option<Term<'h>>,
    from: Option<Position<'h>>,
    back: bool,
    max: usize,
}

impl Table {
    fn handle(&self) -> Term<'static> {
        if self.named {
            self.name
        } else {
            self.id
        }
    }

    fn key<'h>(&self, term: Term<'h>) -> Key<'h> {
        if self.kind == ORDERED_SET {
            Key::ordered(term, false)
        } else {
            Key::hashed(term)
        }
    }

    fn is_bag(&self) -> bool {
        matches!(self.kind, BAG | DUPLICATE_BAG)
    }

    /// The key of `obj`, or None if `obj` cannot be a row.
    fn key_of<'h>(&self, obj: Term<'h>) -> Option<Term<'h>> {
        obj.as_tuple()?.get(self.keypos - 1).copied()
    }

    /// Inserts every object or none. With `only_new`, a key that exists
    /// rejects them all, and the result is false.
    fn insert(&self, heap: &Heap, objs: &[Term], only_new: bool) -> Option<bool> {
        let keys: Vec<Term> = objs
            .iter()
            .map(|&o| self.key_of(o))
            .collect::<Option<_>>()?;
        let mut rows = self.rows.write();
        if only_new && keys.iter().any(|&k| rows.contains(&self.key(k))) {
            return Some(false);
        }
        for (&obj, &key) in objs.iter().zip(&keys) {
            match rows.place(self.key(key)) {
                Place::Taken(same)
                    if self.kind == BAG
                        && (same.rows().iter()).any(|row| row.read(heap).eq_exact(obj)) => {}
                Place::Taken(same) if self.is_bag() => same.push(Block::of(obj)),
                Place::Taken(same) => same.replace(0, Block::of(obj)),
                Place::Free(place) => place.fill(Block::of(obj)),
            }
        }
        Some(true)
    }

    /// Removes the rows of `key` for which `gone` holds. Returns their number.
    fn remove(&self, rows: &mut Rows, key: Term, gone: impl Fn(&Block) -> bool) -> usize {
        match rows.place(self.key(key)) {
            Place::Taken(same) => same.retain(|row| !gone(row)),
            Place::Free(_) => 0,
        }
    }

    /// The next rows for which `keep` holds.
    fn scan<'p>(&self, pin: &'p Pin, scan: &Scan, keep: impl Fn(Term) -> bool) -> Vec<Hit<'p>> {
        let rows = self.rows.read();
        let mut hits = Vec::new();
        let start = scan.from.map(|from| (self.key(from.key), from.taken));
        let mut visit = |key: &Key<'static>, same: &[Block]| {
            let done = match &start {
                Some((from, taken)) if from == key => *taken,
                _ => 0,
            };
            for i in done..same.len() {
                let row = same[if scan.back { same.len() - 1 - i } else { i }].read(pin);
                if keep(row) {
                    let at = Position {
                        key: key.read(pin),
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
            if let Some((key, same)) = rows.get_key_value(&self.key(key)) {
                visit(key, same);
            }
            return hits;
        }
        let from = scan.from.map(|from| self.key(from.key));
        let from = from.as_ref().map_or(Bound::Unbounded, Bound::Included);
        if scan.back {
            rows.backward(from).any(|(key, same)| visit(key, same));
        } else {
            rows.forward(from).any(|(key, same)| visit(key, same));
        }
        hits
    }
}

/// The keys are the words of immediate terms.
#[derive(Default)]
struct Tables {
    by_id: FxHashMap<u64, Table>,
    /// Atoms are interned, so equal names are equal words.
    ids: FxHashMap<u64, Term<'static>>,
}

impl Tables {
    fn id(&self, tab: Term) -> Option<u64> {
        let tab = tab.as_immediate()?;
        Some(self.ids.get(&tab.word()).copied().unwrap_or(tab).word())
    }

    fn get(&self, tab: Term) -> Option<&Table> {
        self.by_id.get(&self.id(tab)?)
    }

    fn open(&self, heap: &Heap, tab: Root, access: Access) -> Option<&Table> {
        self.get(heap.get(tab))
            .filter(|t| t.owner == Some(heap.current()) || access <= t.others)
    }

    fn add(
        &mut self,
        name: Term<'static>,
        owner: Option<usize>,
        options: TableOptions,
    ) -> Option<Term<'static>> {
        if options.named && self.ids.contains_key(&name.word()) {
            return None;
        }
        let id = Term::new_reference();
        if options.named {
            self.ids.insert(name.word(), id);
        }
        // BEAM ignores these options for a table that has one user.
        let private = options.others == Access::None;
        let shared = |option| if private { Term::bool(false) } else { option };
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
            rows: RwLock::new(Rows::new(options.keypos)),
        };
        let handle = table.handle();
        self.by_id.insert(id.word(), table);
        Some(handle)
    }

    fn remove(&mut self, tab: Term) -> Option<Table> {
        let table = self.by_id.remove(&self.id(tab)?)?;
        self.ids.remove(&table.handle().word());
        Some(table)
    }
}

/// A thread that holds this lock must not allocate from the nursery: a
/// collection waits for every other thread, and one of them can wait for the
/// lock. Lock `Table::rows` after it.
static TABLES: LazyLock<RwLock<Tables>> = LazyLock::new(Default::default);

/// Visits the terms in the tables and the persistent terms.
pub(crate) fn stored_terms<'h>(hold: &'h impl Hold, mut visit: impl FnMut(Term<'h>)) {
    for table in TABLES.read().by_id.values() {
        for (key, rows) in table.rows.read().iter() {
            visit(key.read(hold));
            rows.iter().for_each(|row| visit(row.read(hold)));
        }
    }
    for (key, value) in PERSISTENT_TERMS.lock().iter() {
        visit(key.read(hold));
        visit(value.read(hold));
    }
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
    read_concurrency: Term<'static>,
    write_concurrency: Term<'static>,
    decentralized_counters: Term<'static>,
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
            read_concurrency: Term::bool(false),
            write_concurrency: Term::bool(false),
            decentralized_counters: Term::bool(false),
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
fn parse_heir(opt: Term) -> Option<Option<Heir>> {
    let (&tag, heir) = opt.as_tuple()?.split_first()?;
    if tag.as_atom() != Some(b"heir") {
        return None;
    }
    let (pid, data) = match *heir {
        [none] if none.as_atom() == Some(b"none") => return Some(None),
        [pid] => (pid.as_pid()?, None),
        [pid, data] => (pid.as_pid()?, Some(Block::of(data))),
        _ => return None,
    };
    Some(Some(Heir { pid, data }))
}

fn parse_table_options(opts: Term) -> Option<TableOptions> {
    let mut out = TableOptions::default();
    for opt in opts.as_list()? {
        if let Some(name) = opt.as_atom() {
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
        let (name, value) = match *opt.as_tuple()? {
            [name, value] if name.as_atom()? != b"heir" => (name.as_atom()?, value),
            _ => {
                out.heir = parse_heir(opt)?;
                continue;
            }
        };
        let value = value.as_immediate()?;
        match (name, value.as_atom()) {
            (b"keypos", None) if value.as_size()? > 0 => out.keypos = value.as_size()?,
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

#[no_mangle]
pub extern "C" fn mana_rt_ets_new(ctx: Ctx, name: Arg, opts: Arg) -> Ret {
    let (heap, [name, opts]) = Heap::enter(ctx, [name, opts]);
    let options = parse_table_options(heap.get(opts));
    let owner = Some(heap.current());
    let handle = atom_at(&heap, name)
        .zip(options)
        .and_then(|(name, options)| TABLES.write().add(name, owner, options));
    handle.map_or_else(|| heap.badarg(), Ret::from)
}

fn atom_at(heap: &Heap, root: Root) -> Option<Term<'static>> {
    let t = heap.get(root).as_immediate()?;
    t.as_atom().is_some().then_some(t)
}

fn is_true(done: bool, heap: &Heap) -> Ret<'static> {
    if done {
        Term::bool(true).into()
    } else {
        heap.badarg()
    }
}

/// `ets:delete/1`
#[no_mangle]
pub extern "C" fn mana_rt_ets_drop(ctx: Ctx, tab: Arg) -> Ret {
    let (heap, [tab]) = Heap::enter(ctx, [tab]);
    let table = {
        let mut tables = TABLES.write();
        let allowed = tables.open(&heap, tab, Access::Write).is_some();
        allowed.then(|| tables.remove(heap.get(tab)))
    };
    is_true(table.is_some(), &heap)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_give_away(ctx: Ctx, tab: Arg, pid: Arg, data: Arg) -> Ret {
    let (heap, [tab, pid, data]) = Heap::enter(ctx, [tab, pid, data]);
    let me = heap.current();
    // A process that is open under the lock has yet to run ets_owner_died.
    let given = {
        let mut tables = TABLES.write();
        let id = tables.id(heap.get(tab));
        let table = id.and_then(|id| tables.by_id.get_mut(&id));
        let table = table.filter(|t| t.owner == Some(me));
        let to = (heap.get(pid).as_pid()).filter(|&to| to != me && heap.is_open(to));
        table.zip(to).map(|(table, to)| {
            table.owner = Some(to);
            (table.handle(), to)
        })
    };
    let Some((handle, to)) = given else {
        return heap.badarg();
    };
    send_transfer(&heap, to, handle, me, heap.share(heap.get(data)));
    Term::bool(true).into()
}

fn send_transfer(heap: &Heap, to: usize, handle: Term<'static>, from: usize, data: Shared) {
    let tag = Term::atom(b"ETS-TRANSFER");
    let msg = heap.shared_tuple(&[tag.into(), handle.into(), Term::pid(from).into(), data]);
    heap.send(to, msg);
}

/// Gives the tables of a dead process to their heirs, or deletes them. `pid`
/// must be closing, so that no table can still be given to it.
pub(crate) fn ets_owner_died(ctx: Ctx, pid: usize) {
    let is_owner = |t: &Table| t.owner == Some(pid);
    if !TABLES.read().by_id.values().any(is_owner) {
        return;
    }
    let (heap, []) = Heap::enter(ctx, []);
    let mut transfers = Vec::new();
    {
        let mut tables = TABLES.write();
        let Tables { by_id, ids } = &mut *tables;
        by_id.retain(|_, table| {
            if !is_owner(table) {
                return true;
            }
            let heir = table.heir.as_ref();
            let Some(heir) = heir.filter(|h| heap.is_open(h.pid)) else {
                ids.remove(&table.handle().word());
                return false;
            };
            table.owner = Some(heir.pid);
            let data = (heir.data.as_ref()).map(|data| Shared::of_block(data, &heap));
            transfers.extend(data.map(|data| (heir.pid, table.handle(), data)));
            true
        });
    }
    for (heir, handle, data) in transfers {
        send_transfer(&heap, heir, handle, pid, data);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_whereis(ctx: Ctx, name: Arg) -> Ret {
    let (heap, [name]) = Heap::enter(ctx, [name]);
    let Some(name) = atom_at(&heap, name) else {
        return heap.badarg();
    };
    let id = TABLES.read().ids.get(&name.word()).copied();
    id.unwrap_or_else(|| Term::atom(b"undefined")).into()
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

fn info_value<'h>(heap: &'h Heap, table: &Table, item: &[u8]) -> Shared<'h> {
    let pid = |id: Option<usize>| id.map_or_else(|| Term::atom(b"none"), Term::pid);
    let value = match item {
        b"id" => table.id,
        b"decentralized_counters" => table.decentralized_counters,
        b"read_concurrency" => table.read_concurrency,
        b"write_concurrency" => table.write_concurrency,
        b"compressed" => Term::bool(table.compressed),
        b"memory" => {
            let rows = table.rows.read();
            let rows: usize = rows
                .iter()
                .flat_map(|(_, same)| same)
                .map(Block::words)
                .sum();
            Term::size(TABLE_WORDS + rows)
        }
        b"owner" => pid(table.owner),
        b"heir" => pid(table.heir.as_ref().map(|heir| heir.pid)),
        b"name" => table.name,
        b"size" => Term::size(table.rows.read().len()),
        b"node" => Term::this_node(),
        b"named_table" => Term::bool(table.named),
        b"type" => Term::atom(match table.kind {
            ORDERED_SET => b"ordered_set",
            BAG => b"bag",
            DUPLICATE_BAG => b"duplicate_bag",
            _ => b"set",
        }),
        b"keypos" => Term::size(table.keypos),
        b"protection" => Term::atom(match table.others {
            Access::Write => b"public",
            Access::Read => b"protected",
            Access::None => b"private",
        }),
        b"binary" => Term::NIL,
        b"fixed" => Term::bool(table.fixed.lock().is_some()),
        _ => return fixed_value(heap, table, item == b"safe_fixed"),
    };
    value.into()
}

/// `{Time, [{Pid, Count}]}`, or `false` for a table that is not fixed.
fn fixed_value<'h>(heap: &'h Heap, table: &Table, wall_clock: bool) -> Shared<'h> {
    let fixed = table.fixed.lock();
    let Some(Fixed { since, by }) = &*fixed else {
        return Term::bool(false).into();
    };
    let time = if wall_clock {
        let since = since.duration_since(UNIX_EPOCH);
        let micros = since.map_or(0, |d| d.as_micros()) as usize;
        let secs = micros / 1_000_000;
        let parts = [secs / 1_000_000, secs % 1_000_000, micros % 1_000_000];
        heap.shared_tuple(&parts.map(|part| Term::size(part).into()))
    } else {
        let elapsed = since.elapsed().unwrap_or_default();
        let since = monotonic_epoch().elapsed().saturating_sub(elapsed);
        Term::size(since.as_nanos() as usize).into()
    };
    let by: Vec<Shared> = (by.iter())
        .map(|f| heap.shared_tuple(&[Term::pid(f.pid).into(), Term::size(f.count).into()]))
        .collect();
    heap.shared_tuple(&[time, heap.shared_list(&by)])
}

/// BEAM also raises for a reference that was never a table.
fn info<'c>(heap: Heap<'c>, tab: Root, item: Option<&[u8]>) -> Ret<'c> {
    let handle = heap.get(tab);
    if handle.as_atom().is_none() && !handle.is_reference() {
        return heap.badarg();
    }
    let tables = TABLES.read();
    let Some(table) = tables.get(handle) else {
        return Term::atom(b"undefined").into();
    };
    let info = match item {
        Some(item) => info_value(&heap, table, item),
        None => {
            let pairs: Vec<Shared> = (INFO_ITEMS[..LISTED_ITEMS].iter())
                .map(|&item| {
                    let value = info_value(&heap, table, item);
                    heap.shared_tuple(&[Term::atom(item).into(), value])
                })
                .collect();
            heap.shared_list(&pairs)
        }
    };
    let info = heap.root(info.as_term());
    heap.ret(info)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_info(ctx: Ctx, tab: Arg) -> Ret {
    let (heap, [tab]) = Heap::enter(ctx, [tab]);
    info(heap, tab, None)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_info2(ctx: Ctx, tab: Arg, item: Arg) -> Ret {
    let (heap, [tab, item]) = Heap::enter(ctx, [tab, item]);
    let name = heap.get(item).as_atom();
    match name.filter(|name| INFO_ITEMS.contains(name)) {
        // The state of the hash table of BEAM.
        Some(b"stats") => heap.raise_pair(b"unsupported_ets_info", heap.get(item)),
        Some(name) => info(heap, tab, Some(name)),
        None => heap.badarg(),
    }
}

/// `ets:internal_request_all/0`: the caller waits for one message from each
/// scheduler.
#[no_mangle]
pub extern "C" fn mana_rt_ets_request_all(ctx: Ctx) -> Ret {
    let (heap, []) = Heap::enter(ctx, []);
    let request = Term::new_reference();
    let handles: Vec<Shared> = {
        let tables = TABLES.read();
        let handles = tables.by_id.values().map(Table::handle);
        handles.map(Shared::from).collect()
    };
    let mut all = heap.shared_list(&handles);
    for _ in 0..heap.scheduler_count() {
        heap.send(heap.current(), heap.shared_tuple(&[request.into(), all]));
        all = Term::NIL.into();
    }
    request.into()
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_rename(ctx: Ctx, tab: Arg, name: Arg) -> Ret {
    let (heap, [tab, name]) = Heap::enter(ctx, [tab, name]);
    let mut tables = TABLES.write();
    let id = (tables.open(&heap, tab, Access::Write)).map(|table| table.id);
    let (Some(id), Some(name)) = (id, atom_at(&heap, name)) else {
        return heap.badarg();
    };
    let Tables { by_id, ids } = &mut *tables;
    let table = by_id.get_mut(&id.word());
    let Some(table) = table.filter(|t| !(t.named && ids.contains_key(&name.word()))) else {
        return heap.badarg();
    };
    if table.named {
        ids.remove(&table.name.word());
        ids.insert(name.word(), id);
    }
    table.name = name;
    table.handle().into()
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_setopts(ctx: Ctx, tab: Arg, opts: Arg) -> Ret {
    let (heap, [tab, opts]) = Heap::enter(ctx, [tab, opts]);
    let mut others = None;
    let mut heir = None;
    let mut read = |opt: Term| match opt.as_option() {
        Some((b"protection", value)) if value.as_atom().is_some() => {
            others = Some(access(value.as_atom()?)?);
            Some(())
        }
        _ => {
            heir = Some(parse_heir(opt)?);
            Some(())
        }
    };
    let opts = one_or_list(heap.get(opts));
    let valid = opts.into_iter().try_for_each(&mut read).is_some();
    let me = heap.current();
    let mut tables = TABLES.write();
    let id = tables.id(heap.get(tab));
    let table = id.and_then(|id| tables.by_id.get_mut(&id));
    let Some(table) = table.filter(|t| valid && t.owner == Some(me)) else {
        return heap.badarg();
    };
    table.others = others.unwrap_or(table.others);
    if let Some(heir) = heir {
        table.heir = heir;
    }
    Term::bool(true).into()
}

/// The elements of a proper list, or `t` itself.
fn one_or_list(t: Term) -> Vec<Term> {
    t.as_list().unwrap_or_else(|| vec![t])
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_safe_fixtable(ctx: Ctx, tab: Arg, fix: Arg) -> Ret {
    let (heap, [tab, fix]) = Heap::enter(ctx, [tab, fix]);
    let me = heap.current();
    let tables = TABLES.read();
    let table = tables.open(&heap, tab, Access::Read);
    let (Some(table), Some(fix)) = (table, heap.get(fix).as_bool()) else {
        return heap.badarg();
    };
    let mut fixed = table.fixed.lock();
    if !fix {
        Fixed::unfix(&mut fixed, me, 1);
        return Term::bool(true).into();
    }
    heap.note_fixed_table();
    let fixed = fixed.get_or_insert_with(|| Fixed {
        since: SystemTime::now(),
        by: Vec::new(),
    });
    match fixed.by.iter_mut().find(|f| f.pid == me) {
        Some(mine) => mine.count += 1,
        None => fixed.by.push(Fixation { pid: me, count: 1 }),
    }
    Term::bool(true).into()
}

/// Releases the fixations of a dead process.
pub(crate) fn unfix_tables(pid: usize) {
    for table in TABLES.read().by_id.values() {
        Fixed::unfix(&mut table.fixed.lock(), pid, usize::MAX);
    }
}

/// `ets:insert/2`, or `ets:insert_new/2` with `only_new`. None is a badarg.
fn insert(heap: &Heap, tab: Root, obj: Root, only_new: bool) -> Option<bool> {
    let objs = one_or_list(heap.get(obj));
    let tables = TABLES.read();
    let table = tables.open(heap, tab, Access::Write)?;
    let done = table.insert(heap, &objs, only_new);
    heap.yield_if_full();
    done
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_insert(ctx: Ctx, tab: Arg, obj: Arg, new: u64) -> Ret {
    let (heap, [tab, obj]) = Heap::enter(ctx, [tab, obj]);
    match insert(&heap, tab, obj, new != 0) {
        Some(done) => Term::bool(done).into(),
        None => heap.badarg(),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (mut heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    let mark = heap.mark();
    let found = (TABLES.read().open(&heap, tab, Access::Read))
        .map(|t| root_rows(&heap, t.rows.read().get(&t.key(heap.get(key)))));
    if found.is_none() {
        return heap.badarg();
    }
    let rows = heap.list_from(mark);
    heap.ret(rows)
}

fn root_rows(heap: &Heap, rows: &[Block]) {
    for row in rows {
        heap.root(row.read(heap));
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup_element(ctx: Ctx, tab: Arg, key: Arg, pos: Arg) -> Ret {
    let (mut heap, [tab, key, pos]) = Heap::enter(ctx, [tab, key, pos]);
    match lookup_element(&mut heap, tab, key, pos) {
        Some(Some(v)) => heap.ret(v),
        _ => heap.badarg(),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_lookup_element4(
    ctx: Ctx,
    tab: Arg,
    key: Arg,
    pos: Arg,
    default: Arg,
) -> Ret {
    let (mut heap, [tab, key, pos, default]) = Heap::enter(ctx, [tab, key, pos, default]);
    match lookup_element(&mut heap, tab, key, pos) {
        Some(found) => heap.ret(found.unwrap_or(default)),
        None => heap.badarg(),
    }
}

/// None is a badarg, and Some(None) is a key that is not in the table.
fn lookup_element(heap: &mut Heap, tab: Root, key: Root, pos: Root) -> Option<Option<Root>> {
    let mark = heap.mark();
    let is_bag = {
        let tables = TABLES.read();
        let table = tables.open(heap, tab, Access::Read)?;
        let index = usize::try_from(heap.get(pos).as_small()? - 1).ok()?;
        for row in table.rows.read().get(&table.key(heap.get(key))) {
            heap.root(*row.read(heap).as_tuple()?.get(index)?);
        }
        table.is_bag()
    };
    Some(match heap.count(mark) {
        0 => None,
        _ if is_bag => Some(heap.list_from(mark)),
        _ => Some(mark.root(0)),
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_member(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    let tables = TABLES.read();
    match tables.open(&heap, tab, Access::Read) {
        Some(t) => Term::bool(t.rows.read().contains(&t.key(heap.get(key)))).into(),
        None => heap.badarg(),
    }
}

/// Roots the key after `from`, or the first one, and with `lookup` also its rows
/// after it. The result is false at the end of the table. Only an `ordered_set` has
/// a direction. Another table must have `from` or be fixed.
fn step(heap: &Heap, tab: Root, from: Option<Root>, back: bool, lookup: bool) -> Result<bool, ()> {
    let tables = TABLES.read();
    let table = tables.open(heap, tab, Access::Read).ok_or(())?;
    let ordered = table.kind == ORDERED_SET;
    let from = from.map(|key| table.key(heap.get(key)));
    let rows = table.rows.read();
    let known = |key: &Key| rows.contains(key) || table.fixed.lock().is_some();
    if !ordered && !from.as_ref().is_none_or(known) {
        return Err(());
    }
    let start = from.as_ref().map_or(Bound::Unbounded, Bound::Excluded);
    let found = if ordered && back {
        rows.backward(start).next()
    } else {
        rows.forward(start).next()
    };
    let Some((key, same)) = found else {
        return Ok(false);
    };
    heap.root(key.read(heap));
    if lookup {
        root_rows(heap, same);
    }
    Ok(true)
}

fn step_key<'c>(heap: Heap<'c>, tab: Root, from: Option<Root>, back: bool) -> Ret<'c> {
    let mark = heap.mark();
    match step(&heap, tab, from, back, false) {
        Ok(true) => heap.ret(mark.root(0)),
        Ok(false) => end_of_table().into(),
        Err(()) => heap.badarg(),
    }
}

/// `{Key, Rows}`
fn step_lookup<'c>(mut heap: Heap<'c>, tab: Root, from: Option<Root>, back: bool) -> Ret<'c> {
    let mark = heap.mark();
    match step(&heap, tab, from, back, true) {
        Ok(true) => {}
        Ok(false) => return end_of_table().into(),
        Err(()) => return heap.badarg(),
    }
    heap.list_from(mark.after(1));
    let found = heap.tuple_from(mark);
    heap.ret(found)
}

fn end_of_table() -> Term<'static> {
    Term::atom(b"$end_of_table")
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_first(ctx: Ctx, tab: Arg) -> Ret {
    let (heap, [tab]) = Heap::enter(ctx, [tab]);
    step_key(heap, tab, None, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_last(ctx: Ctx, tab: Arg) -> Ret {
    let (heap, [tab]) = Heap::enter(ctx, [tab]);
    step_key(heap, tab, None, true)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_next(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    step_key(heap, tab, Some(key), false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_prev(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    step_key(heap, tab, Some(key), true)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_first_lookup(ctx: Ctx, tab: Arg) -> Ret {
    let (heap, [tab]) = Heap::enter(ctx, [tab]);
    step_lookup(heap, tab, None, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_last_lookup(ctx: Ctx, tab: Arg) -> Ret {
    let (heap, [tab]) = Heap::enter(ctx, [tab]);
    step_lookup(heap, tab, None, true)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_next_lookup(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    step_lookup(heap, tab, Some(key), false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_prev_lookup(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    step_lookup(heap, tab, Some(key), true)
}

/// The rows of key number `i`, from 0 on.
#[no_mangle]
pub extern "C" fn mana_rt_ets_slot(ctx: Ctx, tab: Arg, i: Arg) -> Ret {
    let (mut heap, [tab, i]) = Heap::enter(ctx, [tab, i]);
    let mark = heap.mark();
    let found = heap.get(i).as_size().and_then(|i| {
        let tables = TABLES.read();
        let rows = tables.open(&heap, tab, Access::Read)?.rows.read();
        if i > rows.key_count() {
            return None;
        }
        let same = rows.iter().nth(i).map(|(_, same)| root_rows(&heap, same));
        Some(same.is_some())
    });
    match found {
        Some(true) => {
            let rows = heap.list_from(mark);
            heap.ret(rows)
        }
        Some(false) => end_of_table().into(),
        None => heap.badarg(),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_take(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (mut heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    let mark = heap.mark();
    let taken = (TABLES.read().open(&heap, tab, Access::Write))
        .map(|t| root_rows(&heap, &t.rows.write().take(&t.key(heap.get(key)))));
    if taken.is_none() {
        return heap.badarg();
    }
    let rows = heap.list_from(mark);
    heap.ret(rows)
}

/// `ets:internal_delete_all/2`: the number of rows that were there.
#[no_mangle]
pub extern "C" fn mana_rt_ets_delete_all(ctx: Ctx, tab: Arg, _: Arg) -> Ret {
    let (heap, [tab]) = Heap::enter(ctx, [tab]);
    let gone = (TABLES.read().open(&heap, tab, Access::Write)).map(|t| t.rows.write().clear());
    count_or_badarg(&heap, gone.map(|rows| rows.len()))
}

fn count_or_badarg(heap: &Heap, count: Option<usize>) -> Ret<'static> {
    match count {
        Some(n) => Term::size(n).into(),
        None => heap.badarg(),
    }
}

/// `ets:delete/2`
#[no_mangle]
pub extern "C" fn mana_rt_ets_delete(ctx: Ctx, tab: Arg, key: Arg) -> Ret {
    let (heap, [tab, key]) = Heap::enter(ctx, [tab, key]);
    let tables = TABLES.read();
    let Some(t) = tables.open(&heap, tab, Access::Write) else {
        return heap.badarg();
    };
    t.rows.write().take(&t.key(heap.get(key)));
    Term::bool(true).into()
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_delete_object(ctx: Ctx, tab: Arg, obj: Arg) -> Ret {
    let (heap, [tab, obj]) = Heap::enter(ctx, [tab, obj]);
    let obj = heap.get(obj);
    let tables = TABLES.read();
    let target = tables
        .open(&heap, tab, Access::Write)
        .and_then(|t| Some((t, t.key_of(obj)?)));
    let Some((table, key)) = target else {
        return heap.badarg();
    };
    let same_row = |row: &Block| row.read(&heap).eq_exact(obj);
    table.remove(&mut table.rows.write(), key, same_row);
    Term::bool(true).into()
}

/// The rows that a match spec can take.
struct Query<'q> {
    tab: Root,
    clauses: &'q [Clause],
    access: Access,
    back: bool,
}

impl Query<'_> {
    /// The next rows that the spec can take. The spec itself runs without the
    /// lock, because it can collect. The pin keeps the rows and the keys of the
    /// result alive, so this is a snapshot.
    fn scan<'p>(
        &self,
        pin: &'p Pin,
        heap: &Heap,
        from: Option<Position>,
        max: usize,
    ) -> Option<Vec<Hit<'p>>> {
        let tables = TABLES.read();
        let table = tables.open(heap, self.tab, self.access)?;
        let scan = Scan {
            key: ground_key(heap, self.clauses, table.keypos),
            from,
            back: self.back && table.kind == ORDERED_SET,
            max,
        };
        Some(table.scan(pin, &scan, |row| may_match(heap, self.clauses, row)))
    }

    fn all<'p>(&self, pin: &'p Pin, heap: &Heap) -> Option<Vec<Hit<'p>>> {
        self.scan(pin, heap, None, usize::MAX)
    }
}

/// The result of the spec for a row is the only root that this adds.
fn run_on_row(heap: &mut Heap, clauses: &[Clause], row: Term) -> Option<Root> {
    let mark = heap.mark();
    let object = heap.root(row);
    let result = run_match_spec(heap, clauses, object);
    if result.is_none() {
        heap.truncate(mark);
    }
    result.map(|result| heap.keep(mark, heap.get(result)))
}

/// `[{Pattern, [], [Result]}]`
fn pattern_spec(heap: &mut Heap, pattern: Root, result: &[u8]) -> Root {
    let body = heap.root(Term::NIL);
    heap.prepend(body, Term::atom(result));
    let clause = heap.tuple(&[pattern.into(), Term::NIL.into(), body.into()]);
    let spec = heap.root(Term::NIL);
    heap.prepend(spec, clause);
    spec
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
pub extern "C" fn mana_rt_ets_match(ctx: Ctx, tab: Arg, pattern: Arg, whole: u64) -> Ret {
    let (mut heap, [tab, pattern]) = Heap::enter(ctx, [tab, pattern]);
    let spec = pattern_spec(&mut heap, pattern, match_result(whole));
    select(heap, tab, spec, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_match_limit(
    ctx: Ctx,
    tab: Arg,
    pattern: Arg,
    limit: Arg,
    whole: u64,
) -> Ret {
    let (mut heap, [tab, pattern, limit]) = Heap::enter(ctx, [tab, pattern, limit]);
    let spec = pattern_spec(&mut heap, pattern, match_result(whole));
    select_limit(heap, tab, spec, limit, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select(ctx: Ctx, tab: Arg, spec: Arg, back: u64) -> Ret {
    let (heap, [tab, spec]) = Heap::enter(ctx, [tab, spec]);
    select(heap, tab, spec, back != 0)
}

fn select<'c>(mut heap: Heap<'c>, tab: Root, spec: Root, back: bool) -> Ret<'c> {
    let Ok(clauses) = parse_match_spec(&heap, heap.get(spec)) else {
        return heap.badarg();
    };
    let query = Query {
        tab,
        clauses: &clauses,
        access: Access::Read,
        back,
    };
    let pin = heap.pin();
    let Some(hits) = query.all(&pin, &heap) else {
        return heap.badarg();
    };
    let out = heap.root(Term::NIL);
    let mark = heap.mark();
    for hit in hits.iter().rev() {
        let object = heap.root(hit.row);
        if let Some(v) = run_match_spec(&mut heap, &clauses, object) {
            heap.prepend(out, v);
        }
        heap.truncate(mark);
    }
    heap.ret(out)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_limit(
    ctx: Ctx,
    tab: Arg,
    spec: Arg,
    limit: Arg,
    back: u64,
) -> Ret {
    let (heap, [tab, spec, limit]) = Heap::enter(ctx, [tab, spec, limit]);
    select_limit(heap, tab, spec, limit, back != 0)
}

fn select_limit<'c>(heap: Heap<'c>, tab: Root, spec: Root, limit: Root, back: bool) -> Ret<'c> {
    match heap.get(limit).as_size() {
        Some(limit) if limit > 0 => select_chunk(heap, tab, spec, limit, None, back),
        _ => heap.badarg(),
    }
}

/// The next chunk of `select`, `select_reverse`, `match` or `match_object`.
#[no_mangle]
pub extern "C" fn mana_rt_ets_select_next(ctx: Ctx, continuation: Arg) -> Ret {
    let (heap, [continuation]) = Heap::enter(ctx, [continuation]);
    if heap.get(continuation).is(end_of_table()) {
        return end_of_table().into();
    }
    let parts = heap.get(continuation).as_tuple().and_then(|elems| {
        let &[tab, key, _, limit, compiled, _, taken, back] = elems else {
            return None;
        };
        let from = Resume {
            key: heap.root(key),
            taken: taken.as_size()?,
        };
        let limit = limit.as_size().filter(|&n| n > 0)?;
        let spec = heap.root(compiled_spec(compiled)?);
        Some((heap.root(tab), from, spec, limit, back.as_size()? != 0))
    });
    match parts {
        Some((tab, from, spec, limit, back)) => {
            select_chunk(heap, tab, spec, limit, Some(from), back)
        }
        None => heap.badarg(),
    }
}

/// A `Position` that stays valid in a collection.
struct Resume {
    key: Root,
    taken: usize,
}

/// The result is `{Results, Continuation}` with `limit` results. At the end of
/// the table it has fewer, and the continuation is `'$end_of_table'`. The
/// continuation has the layout that `ets:repair_continuation/2` knows from
/// BEAM: `{Table, Key, [], Limit, CompiledSpec, [], Taken, Back}`.
fn select_chunk<'c>(
    mut heap: Heap<'c>,
    tab: Root,
    spec: Root,
    limit: usize,
    mut from: Option<Resume>,
    back: bool,
) -> Ret<'c> {
    // Most specs take most rows that match the pattern.
    const MIN_BATCH: usize = 32;
    let Ok(clauses) = parse_match_spec(&heap, heap.get(spec)) else {
        return heap.badarg();
    };
    let query = Query {
        tab,
        clauses: &clauses,
        access: Access::Read,
        back,
    };
    let next_key = heap.root(Term::NIL);
    let results = heap.mark();
    let pin = heap.pin();
    let mut last = None;
    'scan: loop {
        let max = (limit - heap.count(results)).clamp(MIN_BATCH, MIN_BATCH.max(limit));
        let position = from.as_ref().map(|from| Position {
            key: heap.get(from.key),
            taken: from.taken,
        });
        let Some(hits) = query.scan(&pin, &heap, position, max) else {
            return heap.badarg();
        };
        for hit in &hits {
            if run_on_row(&mut heap, &clauses, hit.row).is_some() && heap.count(results) == limit {
                last = Some(hit.at);
                break 'scan;
            }
        }
        match hits.last() {
            Some(hit) if hits.len() == max => {
                heap.set(next_key, hit.at.key);
                from = Some(Resume {
                    key: next_key,
                    taken: hit.at.taken,
                });
            }
            _ => break,
        }
    }
    if heap.count(results) == 0 {
        return end_of_table().into();
    }
    let list = heap.list_from(results);
    let Some(at) = last else {
        let chunk = heap.tuple(&[list.into(), end_of_table().into()]);
        return heap.ret(chunk);
    };
    let key = heap.root(at.key);
    let compiled = heap.tuple(&[Term::atom(COMPILED).into(), spec.into()]);
    let continuation = heap.tuple(&[
        tab.into(),
        key.into(),
        Term::NIL.into(),
        Term::size(limit).into(),
        compiled.into(),
        Term::NIL.into(),
        Term::size(at.taken).into(),
        Term::size(back as usize).into(),
    ]);
    let chunk = heap.tuple(&[list.into(), continuation.into()]);
    heap.ret(chunk)
}

/// `select_count` and `select_delete` take a row only if the result is `true`.
fn true_hits<'p>(
    pin: &'p Pin,
    heap: &mut Heap,
    tab: Root,
    spec: Root,
    access: Access,
) -> Option<Vec<Hit<'p>>> {
    let clauses = parse_match_spec(heap, heap.get(spec)).ok()?;
    let query = Query {
        tab,
        clauses: &clauses,
        access,
        back: false,
    };
    let mut hits = query.all(pin, heap)?;
    let mark = heap.mark();
    hits.retain(|hit| {
        let result = run_on_row(heap, &clauses, hit.row);
        let is_true = result.and_then(|result| heap.get(result).as_bool()) == Some(true);
        heap.truncate(mark);
        is_true
    });
    Some(hits)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_count(ctx: Ctx, tab: Arg, spec: Arg) -> Ret {
    let (mut heap, [tab, spec]) = Heap::enter(ctx, [tab, spec]);
    let pin = heap.pin();
    let hits = true_hits(&pin, &mut heap, tab, spec, Access::Read);
    count_or_badarg(&heap, hits.map(|hits| hits.len()))
}

/// `ets:internal_select_delete/2`
#[no_mangle]
pub extern "C" fn mana_rt_ets_select_delete(ctx: Ctx, tab: Arg, spec: Arg) -> Ret {
    let (mut heap, [tab, spec]) = Heap::enter(ctx, [tab, spec]);
    let pin = heap.pin();
    let hits = true_hits(&pin, &mut heap, tab, spec, Access::Write);
    let gone = hits.and_then(|hits| {
        let tables = TABLES.read();
        let table = tables.open(&heap, tab, Access::Write)?;
        let mut rows = table.rows.write();
        // A row that another process replaced in the meantime stays.
        let gone = |hit: &Hit| {
            let is_hit = |row: &Block| row.read(&pin).is(hit.row);
            table.remove(&mut rows, hit.at.key, is_hit)
        };
        Some(hits.iter().map(gone).sum::<usize>())
    });
    count_or_badarg(&heap, gone)
}

#[no_mangle]
pub extern "C" fn mana_rt_ets_select_replace(ctx: Ctx, tab: Arg, spec: Arg) -> Ret {
    let (mut heap, [tab, spec]) = Heap::enter(ctx, [tab, spec]);
    let replaced = select_replace(&mut heap, tab, spec);
    count_or_badarg(&heap, replaced)
}

fn select_replace(heap: &mut Heap, tab: Root, spec: Root) -> Option<usize> {
    let keypos = {
        let tables = TABLES.read();
        let table = tables.open(heap, tab, Access::Write)?;
        (table.kind != BAG).then_some(table.keypos)?
    };
    if !keeps_key(heap.get(spec), keypos)? {
        return None;
    }
    let clauses = parse_match_spec(heap, heap.get(spec)).ok()?;
    let query = Query {
        tab,
        clauses: &clauses,
        access: Access::Write,
        back: false,
    };
    let pin = heap.pin();
    let hits = query.all(&pin, heap)?;
    let mark = heap.mark();
    let mut replaced = 0;
    for hit in hits {
        let Some(new) = run_on_row(heap, &clauses, hit.row) else {
            continue;
        };
        let new = Block::of(heap.get(new));
        heap.truncate(mark);
        let tables = TABLES.read();
        let table = tables.open(heap, tab, Access::Write)?;
        let mut rows = table.rows.write();
        if let Place::Taken(place) = rows.place(table.key(hit.at.key)) {
            let new_key = table.key_of(new.read(heap));
            let same_key = new_key.is_some_and(|k| table.key(k) == *place.key());
            let is_hit = |row: &Block| row.read(&pin).is(hit.row);
            // Another process can have deleted a row before this one.
            let i = Some(hit.at.taken - 1)
                .filter(|&i| place.rows().get(i).is_some_and(is_hit))
                .or_else(|| place.rows().iter().position(is_hit));
            if let (true, Some(i)) = (same_key, i) {
                place.replace(i, new);
                replaced += 1;
            }
        }
    }
    Some(replaced)
}

/// Changes the first row of `key` with `change`, which gets the position of the key
/// and the fields. The result is None if the table has no such key and there is no
/// default. A row that another process replaces keeps its memory until the next
/// collection.
fn update_row<'h, T>(
    heap: &'h Heap,
    tab: Root,
    key: Root,
    default: Option<Root>,
    change: impl Fn(usize, &mut [Term<'h>]) -> Option<T>,
) -> Result<Option<T>, ()> {
    let default = match default {
        Some(row) => Some(heap.get(row).as_tuple().ok_or(())?),
        None => None,
    };
    let key = heap.get(key);
    loop {
        let (old, keypos) = {
            let tables = TABLES.read();
            let table = tables.open(heap, tab, Access::Write).ok_or(())?;
            if table.is_bag() {
                return Err(());
            }
            let rows = table.rows.read();
            let old = rows.get(&table.key(key)).first();
            (old.map(|row| row.read(heap)), table.keypos)
        };
        let old_fields = old.and_then(Term::as_tuple);
        let Some(fields) = old_fields.or(default) else {
            return Ok(None);
        };
        let mut fields = fields.to_vec();
        if old.is_none() {
            *fields.get_mut(keypos - 1).ok_or(())? = key;
        }
        let result = change(keypos, &mut fields).ok_or(())?;
        if old_fields.is_some_and(|old| old.iter().zip(&fields).all(|(a, b)| a.is(*b))) {
            return Ok(Some(result));
        }
        let tables = TABLES.read();
        let table = tables.open(heap, tab, Access::Write).ok_or(())?;
        let mut rows = table.rows.write();
        match (rows.place(table.key(key)), old) {
            (Place::Taken(same), Some(old)) if same.rows()[0].read(heap).is(old) => {
                same.replace(0, Block::of_tuple(&fields));
            }
            (Place::Free(place), None) => place.fill(Block::of_tuple(&fields)),
            // Another process changed the row.
            _ => continue,
        }
        heap.yield_if_full();
        return Ok(Some(result));
    }
}

/// The field at a position that is not the key.
fn field_at<'f, 'h>(
    fields: &'f mut [Term<'h>],
    keypos: usize,
    pos: Term,
) -> Option<&'f mut Term<'h>> {
    let pos = pos.as_size()?;
    fields
        .get_mut(pos.checked_sub(1)?)
        .filter(|_| pos != keypos)
}

/// `default` is missing for `update_element/3`.
#[no_mangle]
pub extern "C" fn mana_rt_ets_update_element(
    ctx: Ctx,
    tab: Arg,
    key: Arg,
    spec: Arg,
    default: Arg,
) -> Ret {
    let has_default = !default.is_missing();
    let (heap, [tab, key, spec, default]) = Heap::enter(ctx, [tab, key, spec, default]);
    let specs = one_or_list(heap.get(spec));
    let pairs = specs.into_iter().map(|t| match t.as_tuple() {
        Some(&[pos, value]) if pos.as_small().is_some() => Some((pos, value)),
        _ => None,
    });
    let Some(pairs) = pairs.collect::<Option<Vec<_>>>() else {
        return heap.badarg();
    };
    let default = has_default.then_some(default);
    let done = update_row(&heap, tab, key, default, |keypos, fields| {
        for &(pos, value) in &pairs {
            *field_at(fields, keypos, pos)? = value;
        }
        Some(())
    });
    match done {
        Ok(found) => Term::bool(found.is_some()).into(),
        Err(()) => heap.badarg(),
    }
}

/// `{Pos, Incr}` or `{Pos, Incr, Threshold, SetValue}`
struct CounterOp<'h> {
    /// None is the field after the key.
    pos: Option<Term<'h>>,
    incr: Term<'h>,
    limit: Option<(Term<'h>, Term<'h>)>,
}

impl<'h> CounterOp<'h> {
    fn read(t: Term<'h>) -> Option<CounterOp<'h>> {
        let int = |t: Term<'h>| t.is_integer().then_some(t);
        let (pos, incr, limit) = match *t.as_tuple()? {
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

    fn apply(&self, heap: &'h Heap, keypos: usize, fields: &mut [Term<'h>]) -> Option<Term<'h>> {
        let next = Term::size(keypos + 1);
        let field = field_at(fields, keypos, self.pos.unwrap_or(next))?;
        if !field.is_integer() {
            return None;
        }
        let mut value = heap.arith(AR_ADD, *field, self.incr)?;
        if let Some((threshold, reset)) = self.limit {
            let up = self.incr.compare(Term::size(0), true).is_ge();
            let over = value.compare(threshold, true);
            if if up { over.is_gt() } else { over.is_lt() } {
                value = reset;
            }
        }
        *field = value;
        Some(value)
    }
}

/// `default` is missing for `update_counter/3`.
#[no_mangle]
pub extern "C" fn mana_rt_ets_update_counter(
    ctx: Ctx,
    tab: Arg,
    key: Arg,
    op: Arg,
    default: Arg,
) -> Ret {
    let has_default = !default.is_missing();
    let (mut heap, [tab, key, op, default]) = Heap::enter(ctx, [tab, key, op, default]);
    let default = has_default.then_some(default);
    let results = heap.mark();
    let Some(is_list) = update_counter(&heap, tab, key, op, default) else {
        return heap.badarg();
    };
    let result = if is_list {
        heap.list_from(results)
    } else {
        results.root(0)
    };
    heap.ret(result)
}

/// Roots the new values. Returns whether `op` is a list. None is a badarg.
fn update_counter(
    heap: &Heap,
    tab: Root,
    key: Root,
    op: Root,
    default: Option<Root>,
) -> Option<bool> {
    let op = heap.get(op);
    let list = op.as_list();
    let ops: Vec<CounterOp> = match &list {
        Some(ops) => {
            let ops = ops.iter().map(|&op| CounterOp::read(op));
            ops.collect::<Option<_>>()?
        }
        None if op.is_integer() => vec![CounterOp {
            pos: None,
            incr: op,
            limit: None,
        }],
        None => vec![CounterOp::read(op)?],
    };
    let done = update_row(heap, tab, key, default, |keypos, fields| {
        let values = ops.iter().map(|op| op.apply(heap, keypos, fields));
        values.collect::<Option<Vec<Term>>>()
    });
    for value in done.ok()?? {
        heap.root(value);
    }
    Some(list.is_some())
}

/// Creates a named table that no process owns.
pub(crate) fn add_public_table(name: Term<'static>) {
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
pub extern "C" fn mana_rt_seed_elixir_config(ctx: Ctx) {
    let (mut heap, []) = Heap::enter(ctx, []);
    let uri = Term::atom(b"uri");
    let defaults: &[(&[u8], usize)] = &[
        (b"ftp", 21),
        (b"sftp", 22),
        (b"tftp", 69),
        (b"http", 80),
        (b"https", 443),
        (b"ldap", 389),
        (b"ws", 80),
        (b"wss", 443),
    ];
    let name = Term::atom(b"elixir_config");
    add_public_table(name);
    let tab = heap.root(name);
    for &(scheme, port) in defaults {
        let scheme = heap.binary(scheme);
        let key = heap.tuple(&[uri.into(), scheme.into()]);
        let row = heap.tuple(&[key.into(), Term::size(port).into()]);
        insert(&heap, tab, row, false);
    }
    let args = heap.mark();
    for arg in std::env::args_os().skip(1) {
        heap.binary(arg.as_encoded_bytes());
    }
    let argv = heap.list_from(args);
    let settings: [(&[u8], Root); 3] = [
        (b"argv", argv),
        (b"no_halt", heap.root(Term::bool(false))),
        (b"at_exit", heap.root(Term::NIL)),
    ];
    for (key, value) in settings {
        let row = heap.tuple(&[Term::atom(key).into(), value.into()]);
        insert(&heap, tab, row, false);
    }
}
