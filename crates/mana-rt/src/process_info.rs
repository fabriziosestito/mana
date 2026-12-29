//! `process_info/1,2`, `processes/0` and `registered/0`.

use super::*;

/// A question about the messages of a process. Only its home scheduler can look
/// at them.
pub(crate) struct QueueRequest {
    target: usize,
    requester: usize,
    with_messages: bool,
}

#[derive(Clone, Copy)]
pub(crate) struct QueueInfo {
    pub(crate) len: usize,
    /// The empty list if the request was only for the length.
    pub(crate) messages: Promoted,
}

/// The items of BEAM. Any other item is a badarg.
const ITEMS: &[&[u8]] = &[
    b"async_dist",
    b"backtrace",
    b"binary",
    b"catchlevel",
    b"current_function",
    b"current_location",
    b"current_stacktrace",
    b"dictionary",
    b"error_handler",
    b"garbage_collection",
    b"garbage_collection_info",
    b"group_leader",
    b"heap_size",
    b"initial_call",
    b"label",
    b"last_calls",
    b"links",
    b"memory",
    b"message_queue_data",
    b"message_queue_len",
    b"messages",
    b"min_bin_vheap_size",
    b"min_heap_size",
    b"monitored_by",
    b"monitors",
    b"parent",
    b"priority",
    b"priority_messages",
    b"reductions",
    b"registered_name",
    b"sequential_trace_token",
    b"stack_size",
    b"status",
    b"suspending",
    b"total_heap_size",
    b"trace",
    b"trap_exit",
];

/// These need a view of the stack or of the heap of one process.
const UNSUPPORTED: &[&[u8]] = &[b"backtrace", b"garbage_collection_info"];

/// The items of `process_info/1`.
const DEFAULT_ITEMS: &[&[u8]] = &[
    b"registered_name",
    b"current_function",
    b"initial_call",
    b"status",
    b"message_queue_len",
    b"links",
    b"dictionary",
    b"trap_exit",
    b"error_handler",
    b"priority",
    b"group_leader",
    b"total_heap_size",
    b"heap_size",
    b"stack_size",
    b"reductions",
    b"garbage_collection",
    b"suspending",
];

/// The defaults of BEAM. A process has no heap of its own here.
pub(crate) const MIN_HEAP_SIZE: usize = 233;
pub(crate) const MIN_BIN_VHEAP_SIZE: usize = 46422;
pub(crate) const FULLSWEEP_AFTER: usize = 65535;

fn small(v: usize) -> Promoted {
    Promoted::immediate(((v as u64) << 3) | TAG_SMALL)
}

fn atom(name: &[u8]) -> Promoted {
    Promoted::immediate(atom_intern(name))
}

fn boolean(v: bool) -> Promoted {
    let k = known();
    Promoted::immediate(if v { k.true_a } else { k.false_a })
}

fn nil() -> Promoted {
    Promoted::immediate(NIL)
}

/// Looks at the messages of a process of this scheduler that does not run, or
/// of the current process.
fn inspect_queue(ctx: &mut ProcCtx, p: &mut Process, with_messages: bool) -> QueueInfo {
    drain_ingress(p);
    let messages = if with_messages {
        let messages: Vec<Promoted> = (p.private.iter())
            .map(|&message| promote_term(ctx, message))
            .collect();
        shared_list(ctx, &messages)
    } else {
        nil()
    };
    QueueInfo {
        len: p.private.len(),
        messages,
    }
}

/// Call this where no process runs on the scheduler.
pub(crate) fn answer_queue_requests(ctx: &mut ProcCtx) {
    let global = ctx.global;
    while let Some(request) = global.scheds[ctx.sched_id].queue_requests.pop() {
        let info = proc_ref(global, request.target).map(|cell| {
            let p = unsafe { proc_mut(cell) };
            inspect_queue(ctx, p, request.with_messages)
        });
        if let Some(cell) = proc_ref(global, request.requester) {
            let requester = unsafe { &*cell.0.get() };
            *requester.queue_reply.lock() = Some(info);
            wake(ctx, request.requester, requester);
        }
    }
}

/// The messages of a process, or None if it is dead. It can suspend the current
/// process. The result is not a GC root.
fn message_queue(ctx: &mut ProcCtx, target: usize, with_messages: bool) -> Option<QueueInfo> {
    let p = unsafe { proc_mut(proc_ref(ctx.global, target)?) };
    if p.home == ctx.sched_id {
        return Some(inspect_queue(ctx, p, with_messages));
    }
    let home = p.home;
    ctx.global.scheds[home].queue_requests.push(QueueRequest {
        target,
        requester: ctx.current,
        with_messages,
    });
    wake_sched(ctx.global, home);
    loop {
        let cell = proc_ref(ctx.global, ctx.current).expect("live current process");
        let me = unsafe { proc_mut(cell) };
        if let Some(info) = me.queue_reply.lock().take() {
            return info;
        }
        drain_ingress(me);
        park(ctx, None, || me.queue_reply.lock().is_none());
    }
}

fn registered_name_of(pid: usize) -> Option<u64> {
    let names = NAME_REGISTRY.lock().unwrap();
    names
        .as_ref()?
        .iter()
        .find(|&(_, &p)| p == pid)
        .map(|(&name, _)| name)
}

pub(crate) fn max_heap_size(ctx: &mut ProcCtx) -> Promoted {
    let pairs: [(&[u8], Promoted); 4] = [
        (b"error_logger", boolean(true)),
        (b"include_shared_binaries", boolean(false)),
        (b"kill", boolean(true)),
        (b"size", small(0)),
    ];
    shared_atom_map(ctx, &pairs)
}

fn garbage_collection(ctx: &mut ProcCtx) -> Promoted {
    let max = max_heap_size(ctx);
    let pairs: [(&[u8], Promoted); 5] = [
        (b"max_heap_size", max),
        (b"min_bin_vheap_size", small(MIN_BIN_VHEAP_SIZE)),
        (b"min_heap_size", small(MIN_HEAP_SIZE)),
        (b"fullsweep_after", small(FULLSWEEP_AFTER)),
        (b"minor_gcs", small(0)),
    ];
    let pairs = pairs.map(|(name, value)| shared_tuple(ctx, &[atom(name), value]));
    shared_list(ctx, &pairs)
}

fn initial_call(p: &Process) -> [Promoted; 3] {
    let Origin {
        module,
        function,
        arity,
        ..
    } = p.origin;
    let name = [module, function].map(Promoted::immediate);
    [name[0], name[1], small(arity)]
}

/// The value of an item. `queue` is there if an item needs it.
fn item_value(
    ctx: &mut ProcCtx,
    pid: usize,
    p: &Process,
    item: u64,
    queue: Option<QueueInfo>,
) -> Promoted {
    let pid_term = |pid: usize| Promoted::immediate(make_pid(pid));
    let atomic = |a: &AtomicU64| Promoted::immediate(a.load(Ordering::Relaxed));
    match atom_bytes(item) {
        b"registered_name" => Promoted::immediate(registered_name_of(pid).unwrap_or(NIL)),
        b"messages" => queue.map_or(nil(), |q| q.messages),
        b"message_queue_len" => small(queue.map_or(0, |q| q.len)),
        // A binary has no debug information. BEAM has the same answer for a
        // process that runs native code.
        b"current_function" | b"current_location" => Promoted::immediate(known().undefined),
        // Callers match on a list that is not empty.
        // TODO(stacktraces): the other frames.
        b"current_stacktrace" => {
            let [module, function, arity] = initial_call(p);
            let mut frames = vec![[module, function, arity, nil()]];
            if pid == ctx.current {
                let info = [atom(b"erlang"), atom(b"process_info"), small(2), nil()];
                frames.insert(0, info);
            }
            let frames: Vec<Promoted> = (frames.iter())
                .map(|frame| shared_tuple(ctx, frame))
                .collect();
            shared_list(ctx, &frames)
        }
        b"initial_call" => shared_tuple(ctx, &initial_call(p)),
        b"parent" => p
            .origin
            .parent
            .map_or(Promoted::immediate(known().undefined), pid_term),
        b"status" => match *p.state.lock() {
            PState::Running => atom(b"running"),
            PState::Runnable => atom(b"runnable"),
            PState::Waiting(_) => atom(b"waiting"),
        },
        b"links" => {
            let mut links = p.lstate.lock().links.clone();
            links.reverse();
            let mut links: Vec<Promoted> = links.into_iter().map(pid_term).collect();
            links.extend(ports_linked_to(ctx, pid));
            shared_list(ctx, &links)
        }
        b"monitors" => {
            let targets: Vec<(usize, Option<u64>)> = {
                let ls = p.lstate.lock();
                ls.monitoring.iter().map(|m| (m.pid, m.name)).collect()
            };
            let mut monitors = Vec::new();
            for (target, name) in targets {
                let object = monitored_object(ctx, target, name);
                let kind = Promoted::immediate(known().process);
                monitors.push(shared_tuple(ctx, &[kind, object]));
            }
            for port in ports_monitored_by(ctx, pid) {
                monitors.push(shared_tuple(ctx, &[atom(b"port"), port]));
            }
            shared_list(ctx, &monitors)
        }
        b"monitored_by" => {
            let watchers: Vec<Promoted> = {
                let ls = p.lstate.lock();
                ls.monitors_on_me.iter().map(|w| pid_term(w.pid)).collect()
            };
            shared_list(ctx, &watchers)
        }
        b"dictionary" => {
            let entries = p.pdict.lock().clone();
            let mut pairs = Vec::new();
            for (k, v) in entries {
                let pair = [k, v].map(|t| promote_term(ctx, t));
                pairs.push(shared_tuple(ctx, &pair));
            }
            shared_list(ctx, &pairs)
        }
        b"label" => {
            let label = dictionary_value(p, atom_intern(b"$process_label"));
            promote_term(ctx, label)
        }
        b"trap_exit" => boolean(p.lstate.lock().trap_exit),
        b"error_handler" => atom(b"error_handler"),
        b"priority" => atomic(&p.origin.priority),
        b"message_queue_data" => atomic(&p.origin.message_queue_data),
        b"group_leader" => {
            let leader = p.origin.group_leader.load(Ordering::Relaxed);
            pid_term(group_leader_id(ctx, leader))
        }
        b"reductions" => {
            let slice = if pid == ctx.current {
                REDUCTIONS_PER_SLICE - ctx.reductions
            } else {
                0
            };
            small(p.reductions.load(Ordering::Relaxed) as usize + slice.max(0) as usize)
        }
        b"memory" => small(std::mem::size_of::<Process>() + MIN_HEAP_SIZE * 8),
        b"heap_size" | b"total_heap_size" | b"min_heap_size" => small(MIN_HEAP_SIZE),
        b"min_bin_vheap_size" => small(MIN_BIN_VHEAP_SIZE),
        b"garbage_collection" => garbage_collection(ctx),
        b"stack_size" | b"catchlevel" | b"trace" => small(0),
        b"async_dist" | b"last_calls" | b"priority_messages" => boolean(false),
        b"binary" | b"sequential_trace_token" | b"suspending" => nil(),
        name => unreachable!("process_info item {}", String::from_utf8_lossy(name)),
    }
}

fn dictionary_value(p: &Process, key: u64) -> u64 {
    let pd = p.pdict.lock();
    pd.iter()
        .find(|(k, _)| mana_rt_eq_exact(*k, key) == 1)
        .map_or(known().undefined, |&(_, v)| v)
}

/// The key of a `{dictionary, Key}` item.
fn dictionary_key(item: u64) -> Option<u64> {
    match option_pair(item)? {
        (b"dictionary", key) => Some(key),
        _ => None,
    }
}

/// None if BEAM has no such item.
fn check_item(item: u64) -> Option<&'static [u8]> {
    if dictionary_key(item).is_some() {
        return Some(b"");
    }
    let name = (item & TAG_MASK == TAG_ATOM).then(|| atom_bytes(item))?;
    ITEMS.contains(&name).then_some(name)
}

/// Appends the pair of each item to the root frame. Returns false if the
/// process is dead. `items` is the index of the rooted list of items.
fn push_pairs(roots: &mut Roots, pid: usize, items: usize) -> bool {
    let names = list_items(roots.get(items)).unwrap_or_default();
    let wants = |name: &[u8]| {
        names
            .iter()
            .any(|&item| item & TAG_MASK == TAG_ATOM && atom_bytes(item) == name)
    };
    let with_messages = wants(b"messages");
    let queue = if with_messages || wants(b"message_queue_len") {
        let info = message_queue(roots.ctx, pid, with_messages);
        if info.is_none() {
            return false;
        }
        info
    } else {
        None
    };
    // Nothing below collects before the values are in the root frame.
    let Some(cell) = proc_ref(roots.ctx.global, pid) else {
        return false;
    };
    let p = unsafe { &*cell.0.get() };
    let names = list_items(roots.get(items)).unwrap_or_default();
    let mut values = Vec::with_capacity(names.len());
    for item in names {
        values.push(match dictionary_key(item) {
            Some(key) => (item, dictionary_value(p, key)),
            None => (item, item_value(roots.ctx, pid, p, item, queue).term()),
        });
    }
    for (item, value) in values {
        roots.push(item);
        roots.push(value);
    }
    true
}

fn pair_at(roots: &mut Roots, i: usize) -> u64 {
    let t = alloc_nursery(roots.ctx, 3);
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = roots.get(i);
        *t.add(2) = roots.get(i + 1);
    }
    t as u64
}

fn info_list(ctx: &mut ProcCtx, pid: usize, items: u64, skip_no_name: bool) -> u64 {
    let mut roots = Roots::new(ctx);
    let items = roots.push(items);
    let list = roots.push(NIL);
    if !push_pairs(&mut roots, pid, items) {
        return known().undefined;
    }
    let first = list + 1;
    for i in (first..roots.len()).step_by(2).rev() {
        let no_name = roots.get(i + 1) == NIL && roots.get(i) == atom_intern(b"registered_name");
        if !(no_name && skip_no_name) {
            let pair = pair_at(&mut roots, i);
            roots.prepend(list, pair);
        }
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_process_info1(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(id) = pid_id(pid) else {
        return raise_badarg(ctx);
    };
    let items: Vec<Promoted> = DEFAULT_ITEMS.iter().map(|name| atom(name)).collect();
    let items = shared_list(ctx, &items);
    info_list(ctx, id, items.term(), true)
}

#[no_mangle]
pub extern "C" fn mana_rt_process_info2(ctx: *mut ProcCtx, pid: u64, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(id) = pid_id(pid) else {
        return raise_badarg(ctx);
    };
    let is_list = item == NIL || item & TAG_MASK == TAG_CONS;
    let items = if is_list {
        list_items(item)
    } else {
        Some(vec![item])
    };
    let names = items.and_then(|items| {
        items
            .into_iter()
            .map(|item| Some((item, check_item(item)?)))
            .collect::<Option<Vec<_>>>()
    });
    let Some(names) = names else {
        return raise_badarg(ctx);
    };
    if let Some(&(item, _)) = names.iter().find(|(_, name)| UNSUPPORTED.contains(name)) {
        return raise_pair(ctx, atom_intern(b"unsupported_process_info"), item);
    }
    if is_list {
        return info_list(ctx, id, item, false);
    }
    let mut roots = Roots::new(ctx);
    let single = roots.push(item);
    let items = roots.push(NIL);
    let cell = roots.cons(single, items);
    roots.set(items, cell);
    let first = items + 1;
    if !push_pairs(&mut roots, id, items) {
        return known().undefined;
    }
    // BEAM has no pair for a process without a name.
    if roots.get(first) == atom_intern(b"registered_name") && roots.get(first + 1) == NIL {
        return NIL;
    }
    pair_at(&mut roots, first)
}

fn pid_list(ctx: &mut ProcCtx, ids: impl DoubleEndedIterator<Item = usize>) -> u64 {
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for id in ids.rev() {
        roots.prepend(list, make_pid(id));
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_processes(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let ids: Vec<usize> = {
        let procs = ctx.global.procs.read();
        let live = procs.iter().enumerate().filter(|(_, p)| p.is_some());
        live.map(|(id, _)| id).collect()
    };
    pid_list(ctx, ids.into_iter())
}

#[no_mangle]
pub extern "C" fn mana_rt_registered(ctx: *mut ProcCtx) -> u64 {
    let names: Vec<u64> = {
        let names = NAME_REGISTRY.lock().unwrap();
        names.iter().flat_map(|m| m.keys().copied()).collect()
    };
    let mut roots = Roots::new(unsafe { &mut *ctx });
    let list = roots.push(NIL);
    for name in names {
        roots.prepend(list, name);
    }
    roots.get(list)
}
