use super::*;

/// Makes a parked process runnable. Returns false if it was not parked.
pub(crate) fn wake(ctx: &mut ProcCtx, id: usize, p: &Process) -> bool {
    {
        let mut st = p.state.lock();
        if !matches!(*st, PState::Waiting(_)) {
            return false;
        }
        *st = PState::Runnable;
    }
    if p.home == ctx.sched_id {
        ctx.run_q.push_back(id);
    } else {
        ctx.global.scheds[p.home].inject.push(id);
        wake_sched(ctx.global, p.home);
    }
    true
}

fn push(p: &Process, msg: Promoted) {
    p.dirty.store(true, Ordering::Release);
    p.ingress.push(Incoming {
        message: msg.term(),
        alias: 0,
        of_monitor: false,
    });
}

pub(crate) fn push_and_wake(ctx: &mut ProcCtx, id: usize, msg: Promoted) {
    push_all_and_wake(ctx, id, &[msg]);
}

pub(crate) fn push_all_and_wake(ctx: &mut ProcCtx, id: usize, msgs: &[Promoted]) {
    if let Some(p) = push_all(ctx, id, msgs) {
        wake(ctx, id, p);
    }
}

/// The caller must `wake` the process. This takes no lock of a process, so the caller
/// can hold the lock of a resource.
pub(crate) fn push_all(ctx: &ProcCtx, id: usize, msgs: &[Promoted]) -> Option<&'static Process> {
    let p = unsafe { &*proc_ref(ctx.global, id)?.0.get() };
    for &msg in msgs {
        push(p, msg);
    }
    Some(p)
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ExitVia {
    /// `exit/2`, or `link/1` to a dead process.
    Signal,
    /// `exit(Pid, kill)`. The target cannot trap it.
    Kill,
    /// The death of a linked process.
    Link,
}

pub(crate) fn exit_signal(
    ctx: &mut ProcCtx,
    from_pid: usize,
    target: usize,
    reason: Promoted,
    via: ExitVia,
) {
    let Some(cell) = proc_ref(ctx.global, target) else {
        return;
    };
    let p = unsafe { proc_mut(cell) };
    {
        // The lock covers the link and the message. After `unlink` returns, no
        // 'EXIT' message can arrive. The supervisor of OTP also treats a missing
        // link as proof that the message is already in its mailbox.
        let mut msg = None;
        let mut ls = loop {
            let ls = p.lstate.lock();
            if !ls.trap_exit || via == ExitVia::Kill || msg.is_some() {
                break ls;
            }
            // Not under the lock: a collection holds the old space when it
            // takes the lock.
            drop(ls);
            let [tag, from] = [known().exit_up, make_pid(from_pid)].map(Promoted::immediate);
            msg = Some(shared_tuple(ctx, &[tag, from, reason]));
        };
        if via == ExitVia::Link {
            let Some(i) = ls.links.iter().position(|&x| x == from_pid) else {
                return;
            };
            ls.links.remove(i);
        }
        if let Some(msg) = msg.filter(|_| ls.trap_exit) {
            push(p, msg);
        } else {
            let to_self = via == ExitVia::Signal && from_pid == target;
            if reason.term() == known().normal && !to_self {
                return;
            }
            ls.pending_kill.get_or_insert(reason);
        }
    }
    wake(ctx, target, p);
}

/// The exit of a linked port. The port holds the link.
pub(crate) fn port_exit_signal(ctx: &mut ProcCtx, port: Promoted, target: usize, reason: Promoted) {
    let Some(cell) = proc_ref(ctx.global, target) else {
        return;
    };
    let p = unsafe { proc_mut(cell) };
    // Not under the lock, as in `exit_signal`.
    let tag = Promoted::immediate(known().exit_up);
    let msg = shared_tuple(ctx, &[tag, port, reason]);
    let mut ls = p.lstate.lock();
    if ls.trap_exit {
        push(p, msg);
    } else if reason.term() != known().normal {
        ls.pending_kill.get_or_insert(reason);
    }
    drop(ls);
    wake(ctx, target, p);
}

/// Waits for the end of a process that an earlier signal ends, and returns
/// whether the process lives on. BEAM keeps the order of the signals between two
/// processes, so a question that follows an exit signal finds no process. The
/// call can suspend the current process.
pub(crate) fn outlives_signals(ctx: &mut ProcCtx, pid: usize) -> bool {
    let (g, me) = (ctx.global, ctx.current);
    loop {
        let Some(cell) = proc_ref(g, pid) else {
            return false;
        };
        let p = unsafe { proc_mut(cell) };
        {
            let mut ls = p.lstate.lock();
            let ends = ls.dead || ls.pending_kill.is_some() || p.closing.load(Ordering::SeqCst);
            if !ends {
                return true;
            }
            if !ls.end_waiters.contains(&me) {
                ls.end_waiters.push(me);
            }
        }
        drain_ingress(cur_proc(ctx));
        park(ctx, None, || proc_ref(g, pid).is_some());
    }
}

/// Ends a process of this scheduler. Its names and resources are gone before
/// another process can learn of the end from a message or an answer.
pub(crate) fn process_death(ctx: &mut ProcCtx, pid: usize, reason: Promoted) {
    let g = ctx.global;
    let Some(cell) = proc_ref(g, pid) else {
        return;
    };
    let p = unsafe { proc_mut(cell) };
    p.closing.store(true, Ordering::SeqCst);
    if let Some(map) = NAME_REGISTRY.lock().unwrap().as_mut() {
        map.retain(|_, &mut p| p != pid);
    }
    if let Some(mut coro) = p.coro.take() {
        // The process was killed. An unwind would cross the compiled frames.
        unsafe { coro.force_reset() };
        p.saved_roots = 0;
        ctx.free_stacks.give(coro);
    }
    ets_owner_died(ctx.into(), pid);
    if p.fixes_tables.load(Ordering::Acquire) {
        unfix_tables(pid);
    }
    if p.owns_sockets.load(Ordering::Acquire) {
        socket_owner_died(ctx, pid);
    }
    if p.owns_files.load(Ordering::Acquire) {
        file_owner_died(pid);
    }
    if p.has_ports.load(Ordering::Acquire) {
        port_owner_died(ctx, pid, reason);
    }
    let ls = {
        let dead = LinkState {
            dead: true,
            ..LinkState::default()
        };
        std::mem::replace(&mut *p.lstate.lock(), dead)
    };
    let noproc = Promoted::immediate(known().noproc);
    // As on BEAM, a process with a link and a monitor gets the exit signal first.
    for linked in ls.links {
        exit_signal(ctx, pid, linked, reason, ExitVia::Link);
    }
    for linked in ls.late_links {
        exit_signal(ctx, pid, linked, noproc, ExitVia::Link);
    }
    for Watcher {
        ref_id,
        pid: watcher,
        name,
        tag,
        late,
    } in ls.monitors_on_me
    {
        let Some(cell) = proc_ref(g, watcher) else {
            continue;
        };
        let w = unsafe { proc_mut(cell) };
        let ref_term = (ref_id << 4) | REF_TAG4;
        let object = monitored_object(ctx, pid, name);
        let reason = if late { noproc } else { reason };
        let msg = down_message(ctx, &tag, ref_term, object, reason);
        end_monitor_alias(ref_term);
        {
            // As in `exit_signal`: no 'DOWN' message after `demonitor` returns.
            let mut ls = w.lstate.lock();
            let Some(i) = ls.monitoring.iter().position(|m| m.ref_id == ref_id) else {
                continue;
            };
            ls.monitoring.remove(i);
            push(w, msg);
        }
        wake(ctx, watcher, w);
    }
    if p.has_aliases {
        ALIASES.lock().unwrap().retain(|_, alias| alias.pid != pid);
    }
    for Monitoring { ref_id, pid, .. } in ls.monitoring {
        forget_watcher(g, pid, ref_id);
    }
    retire_process(ctx, pid);
    let mut waiters = ls.end_waiters;
    waiters.append(&mut p.lstate.lock().end_waiters);
    for waiter in waiters {
        if let Some(cell) = proc_ref(g, waiter) {
            wake(ctx, waiter, unsafe { &*cell.0.get() });
        }
    }
}

fn forget_watcher(g: &Global, target: usize, ref_id: u64) {
    if let Some(cell) = proc_ref(g, target) {
        unsafe { proc_mut(cell) }
            .lstate
            .lock()
            .monitors_on_me
            .retain(|w| w.ref_id != ref_id);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_make_ref(ctx: *mut ProcCtx) -> u64 {
    new_reference(unsafe { &*ctx })
}

/// A reference that the current process can wait for.
fn new_reference(ctx: &ProcCtx) -> u64 {
    let r = make_ref_term();
    cur_proc(ctx).mailbox.mark(r);
    r
}

#[no_mangle]
pub extern "C" fn mana_rt_link(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if port_id(pid).is_some() {
        link_port(ctx, pid);
        return known().true_a;
    }
    let Some(id) = pid_id(pid) else {
        return raise_badarg(ctx);
    };
    let me = ctx.current;
    // This side first. If the other process dies after its side is set, its
    // death removes this entry.
    {
        let mut mine = cur_proc(ctx).lstate.lock();
        if id == me || mine.links.contains(&id) {
            return known().true_a;
        }
        mine.links.push(id);
    }
    let linked = proc_ref(ctx.global, id).is_some_and(|cell| {
        let p = unsafe { proc_mut(cell) };
        let mut ls = p.lstate.lock();
        let late = ls.pending_kill.is_some() || p.closing.load(Ordering::SeqCst);
        let known = ls.links.contains(&me) || ls.late_links.contains(&me);
        if !ls.dead && !known {
            let links = if late {
                &mut ls.late_links
            } else {
                &mut ls.links
            };
            links.push(me);
        }
        !ls.dead
    });
    if !linked {
        cur_proc(ctx).lstate.lock().links.retain(|&x| x != id);
        exit_signal(
            ctx,
            id,
            me,
            Promoted::immediate(known().noproc),
            ExitVia::Signal,
        );
    }
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_unlink(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if port_id(pid).is_some() {
        unlink_port(ctx, pid);
        return known().true_a;
    }
    let Some(id) = pid_id(pid) else {
        return raise_badarg(ctx);
    };
    let me = ctx.current;
    if let Some(cell) = proc_ref(ctx.global, id) {
        let mut ls = unsafe { proc_mut(cell) }.lstate.lock();
        ls.links.retain(|&x| x != me);
        ls.late_links.retain(|&x| x != me);
    }
    if let Some(cell) = proc_ref(ctx.global, me) {
        unsafe { proc_mut(cell) }
            .lstate
            .lock()
            .links
            .retain(|&x| x != id);
    }
    known().true_a
}

/// The name or pid that a 'DOWN' message shows.
pub(crate) fn monitored_object(ctx: &mut ProcCtx, pid: usize, name: Option<u64>) -> Promoted {
    match name {
        Some(name) => shared_tuple(ctx, &[name, node_name()].map(Promoted::immediate)),
        None => Promoted::immediate(make_pid(pid)),
    }
}

fn down_message(
    ctx: &mut ProcCtx,
    tag: &Block,
    r: u64,
    object: Promoted,
    reason: Promoted,
) -> Promoted {
    let [r, kind] = [r, known().process].map(Promoted::immediate);
    shared_tuple(ctx, &[Promoted::from(tag), r, kind, object, reason])
}

pub(crate) fn node_name() -> u64 {
    atom_intern(b"nonode@nohost")
}

/// The name in `Name` or `{Name, Node}`, and true if `Node` is this node.
pub(crate) fn registered_name(t: u64) -> Option<(u64, bool)> {
    if t & TAG_MASK == TAG_ATOM {
        return Some((t, true));
    }
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    let p = t as *const u64;
    let (name, node) = unsafe {
        if *p != (2 << 8) | KIND_TUPLE {
            return None;
        }
        (*p.add(1), *p.add(2))
    };
    ((name | node) & TAG_MASK == TAG_ATOM).then_some((name, node == node_name()))
}

pub(crate) fn whereis_id(name: u64) -> Option<usize> {
    let guard = NAME_REGISTRY.lock().unwrap();
    guard.as_ref().and_then(|m| m.get(&name)).copied()
}

/// Monitors a process. `name` is the registered name that the caller gave.
pub(crate) fn monitor_process(
    ctx: &mut ProcCtx,
    id: Option<usize>,
    name: Option<u64>,
    opts: MonitorOpts,
) -> u64 {
    let r = new_reference(ctx);
    if let Some(mode) = opts.alias {
        add_alias(ctx, r, mode);
    }
    let mut tag = Some(opts.tag);
    let ref_id = r >> 4;
    let me = ctx.current;
    if let Some(id) = id {
        // This side first, as in `mana_rt_link`.
        cur_proc(ctx).lstate.lock().monitoring.push(Monitoring {
            ref_id,
            pid: id,
            name,
        });
        if let Some(cell) = proc_ref(ctx.global, id) {
            let p = unsafe { proc_mut(cell) };
            let mut ls = p.lstate.lock();
            if !ls.dead {
                let late = ls.pending_kill.is_some() || p.closing.load(Ordering::SeqCst);
                ls.monitors_on_me.extend(tag.take().map(|tag| Watcher {
                    ref_id,
                    pid: me,
                    name,
                    tag,
                    late,
                }));
            }
        }
    }
    // The process is dead.
    if let Some(tag) = tag {
        let mut mine = cur_proc(ctx).lstate.lock();
        mine.monitoring.retain(|m| m.ref_id != ref_id);
        drop(mine);
        let object = monitored_object(ctx, id.unwrap_or(0), name);
        let noproc = Promoted::immediate(known().noproc);
        let msg = down_message(ctx, &tag, r, object, noproc);
        end_monitor_alias(r);
        push_and_wake(ctx, me, msg);
    }
    r
}

#[no_mangle]
pub extern "C" fn mana_rt_monitor(ctx: *mut ProcCtx, kind: u64, item: u64) -> u64 {
    mana_rt_monitor3(ctx, kind, item, NIL)
}

#[no_mangle]
pub extern "C" fn mana_rt_monitor3(ctx: *mut ProcCtx, kind: u64, item: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let no_opts = opts == NIL;
    let Some(opts) = MonitorOpts::parse(opts) else {
        return raise_badarg(ctx);
    };
    let kind: &[u8] = if kind & TAG_MASK == TAG_ATOM {
        atom_bytes(kind)
    } else {
        b""
    };
    match kind {
        b"process" => {}
        // TODO(port): an alias or a tag for the monitor of a port.
        b"port" if port_id(item).is_some() && no_opts => return monitor_port(ctx, item),
        // The offset of the runtime never changes.
        b"time_offset" if item == atom_intern(b"clock_service") => return make_ref_term(),
        _ => return raise_badarg(ctx),
    }
    if let Some(id) = pid_id(item) {
        return monitor_process(ctx, Some(id), None, opts);
    }
    match registered_name(item) {
        Some((name, true)) => monitor_process(ctx, whereis_id(name), Some(name), opts),
        _ => raise_badarg(ctx),
    }
}

/// Returns whether the monitor was active. If not, its 'DOWN' message can be in
/// the mailbox.
fn remove_monitor(ctx: &mut ProcCtx, r: u64) -> bool {
    end_monitor_alias(r);
    let me = cur_proc(ctx);
    let ref_id = r >> 4;
    let dropped = me.has_aliases
        && !me.ingress.is_empty()
        && !ALIASES.lock().unwrap().contains_key(&r)
        && drop_undelivered(me, r, true);
    let Some(target) = take_monitoring(&mut me.lstate.lock(), ref_id) else {
        // A reply on its way has not ended the monitor yet.
        return dropped || me.has_ports.load(Ordering::Acquire) && demonitor_port(r);
    };
    forget_watcher(ctx.global, target, ref_id);
    true
}

fn take_monitoring(ls: &mut LinkState, ref_id: u64) -> Option<usize> {
    let i = ls.monitoring.iter().position(|m| m.ref_id == ref_id)?;
    Some(ls.monitoring.remove(i).pid)
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AliasMode {
    /// Only `unalias/1` ends it.
    Explicit,
    /// A reply ends it.
    Reply,
    /// The end of the monitor ends it.
    Demonitor,
    /// A reply or the end of the monitor ends both.
    ReplyDemonitor,
}

struct Alias {
    pid: usize,
    mode: AliasMode,
}

/// Take this lock before the `lstate` of a process.
static ALIASES: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, Alias>>> =
    std::sync::LazyLock::new(Default::default);

fn add_alias(ctx: &mut ProcCtx, r: u64, mode: AliasMode) {
    cur_proc(ctx).has_aliases = true;
    let pid = ctx.current;
    ALIASES.lock().unwrap().insert(r, Alias { pid, mode });
}

fn end_monitor_alias(r: u64) {
    let mut aliases = ALIASES.lock().unwrap();
    let ends = |a: &Alias| matches!(a.mode, AliasMode::Demonitor | AliasMode::ReplyDemonitor);
    if aliases.get(&r).is_some_and(ends) {
        aliases.remove(&r);
    }
}

/// Sends a message to the process of an alias. The lock covers the push: no
/// message arrives after `unalias` or `demonitor` returns.
pub(crate) fn send_to_alias(ctx: &mut ProcCtx, alias: u64, msg: u64) {
    let mut msg = msg;
    let mut promoted = false;
    loop {
        let mut aliases = ALIASES.lock().unwrap();
        let Some(&Alias { pid, mode }) = aliases.get(&alias) else {
            return;
        };
        let Some(cell) = proc_ref(ctx.global, pid) else {
            return;
        };
        let p = unsafe { proc_mut(cell) };
        if p.home != ctx.sched_id && !promoted {
            // Not under the lock: a promotion takes the old space.
            drop(aliases);
            msg = promote_term(ctx, msg).term();
            promoted = true;
            continue;
        }
        if matches!(mode, AliasMode::Reply | AliasMode::ReplyDemonitor) {
            aliases.remove(&alias);
        }
        let target = if mode == AliasMode::ReplyDemonitor {
            take_monitoring(&mut p.lstate.lock(), alias >> 4)
        } else {
            None
        };
        p.dirty.store(true, Ordering::Release);
        p.ingress.push(Incoming {
            message: msg,
            alias,
            of_monitor: matches!(mode, AliasMode::Demonitor | AliasMode::ReplyDemonitor),
        });
        drop(aliases);
        wake(ctx, pid, p);
        if let Some(target) = target {
            forget_watcher(ctx.global, target, alias >> 4);
        }
        return;
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_alias(ctx: *mut ProcCtx, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut mode = AliasMode::Explicit;
    let Some(opts) = list_items(opts) else {
        return raise_badarg(ctx);
    };
    for opt in opts {
        match (opt & TAG_MASK == TAG_ATOM).then(|| atom_bytes(opt)) {
            Some(b"explicit_unalias") => mode = AliasMode::Explicit,
            Some(b"reply") => mode = AliasMode::Reply,
            // There are no priority messages.
            Some(b"priority") => {}
            _ => return raise_badarg(ctx),
        }
    }
    let r = new_reference(ctx);
    add_alias(ctx, r, mode);
    r
}

#[no_mangle]
pub extern "C" fn mana_rt_unalias(ctx: *mut ProcCtx, alias: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if alias & 0xF != REF_TAG4 {
        return raise_badarg(ctx);
    }
    let mut aliases = ALIASES.lock().unwrap();
    let active = aliases.get(&alias).is_some_and(|a| a.pid == ctx.current);
    if active {
        aliases.remove(&alias);
    }
    drop(aliases);
    // A reply on its way has not ended the alias yet.
    if drop_undelivered(cur_proc(ctx), alias, false) || active {
        known().true_a
    } else {
        known().false_a
    }
}

/// Drops the messages to an alias that ended before the process looked at its
/// mailbox, as BEAM does. Returns whether there was one. With `of_monitor`, an alias
/// that `alias/1` made does not count.
fn drop_undelivered(p: &mut Process, alias: u64, of_monitor: bool) -> bool {
    let mut dropped = false;
    while let Some(incoming) = p.ingress.pop() {
        if incoming.alias == alias && (incoming.of_monitor || !of_monitor) {
            dropped = true;
        } else {
            p.mailbox.push(incoming.message);
        }
    }
    dropped
}

/// The elements of a proper list of options.
pub(crate) fn list_items(list: u64) -> Option<Vec<u64>> {
    let mut items = Vec::new();
    let mut cur = list;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        unsafe {
            items.push(*p);
            cur = *p.add(1);
        }
    }
    (cur == NIL).then_some(items)
}

/// The name and the value of a `{Name, Value}` option.
pub(crate) fn option_pair(t: u64) -> Option<(&'static [u8], u64)> {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    let p = t as *const u64;
    let (name, value) = unsafe {
        if *p != (2 << 8) | KIND_TUPLE {
            return None;
        }
        (*p.add(1), *p.add(2))
    };
    (name & TAG_MASK == TAG_ATOM).then(|| (atom_bytes(name), value))
}

pub(crate) const PRIORITIES: &[&[u8]] = &[b"low", b"normal", b"high", b"max"];

pub(crate) const QUEUE_DATA: &[&[u8]] = &[b"on_heap", b"off_heap"];

pub(crate) fn is_one_of(t: u64, names: &[&[u8]]) -> bool {
    t & TAG_MASK == TAG_ATOM && names.contains(&atom_bytes(t))
}

pub(crate) struct MonitorOpts {
    tag: Block,
    alias: Option<AliasMode>,
}

impl MonitorOpts {
    pub(crate) fn new() -> MonitorOpts {
        MonitorOpts {
            tag: Block::copy(known().down_up),
            alias: None,
        }
    }

    fn parse(list: u64) -> Option<MonitorOpts> {
        let mut opts = MonitorOpts::new();
        for item in list_items(list)? {
            match option_pair(item)? {
                (b"tag", tag) => opts.tag = Block::copy(tag),
                (b"alias", mode) if mode & TAG_MASK == TAG_ATOM => {
                    opts.alias = Some(match atom_bytes(mode) {
                        b"explicit_unalias" => AliasMode::Explicit,
                        b"demonitor" => AliasMode::Demonitor,
                        b"reply_demonitor" => AliasMode::ReplyDemonitor,
                        _ => return None,
                    });
                }
                _ => return None,
            }
        }
        Some(opts)
    }
}

#[derive(Default)]
pub(crate) struct SpawnOpts {
    pub(crate) link: bool,
    pub(crate) monitor: Option<MonitorOpts>,
    pub(crate) priority: Option<u64>,
    pub(crate) message_queue_data: Option<u64>,
    pub(crate) max_heap_size: Option<HeapLimit>,
}

impl SpawnOpts {
    /// The options that set the first size of a heap have no effect, and
    /// `process_info` only reports the priority.
    pub(crate) fn parse(list: u64) -> Option<SpawnOpts> {
        let mut opts = SpawnOpts::default();
        for item in list_items(list)? {
            if is_one_of(item, &[b"link"]) {
                opts.link = true;
                continue;
            }
            if is_one_of(item, &[b"monitor"]) {
                opts.monitor = Some(MonitorOpts::new());
                continue;
            }
            let (name, value) = option_pair(item)?;
            let size = value & TAG_MASK == TAG_SMALL && value as i64 >= 0;
            let valid = match name {
                b"monitor" => {
                    opts.monitor = Some(MonitorOpts::parse(value)?);
                    true
                }
                b"priority" => {
                    opts.priority = Some(value);
                    is_one_of(value, PRIORITIES)
                }
                b"message_queue_data" => {
                    opts.message_queue_data = Some(value);
                    is_one_of(value, QUEUE_DATA)
                }
                b"async_dist" => is_one_of(value, &[b"true", b"false"]),
                b"fullsweep_after" | b"min_heap_size" | b"min_bin_vheap_size" => size,
                b"max_heap_size" => {
                    opts.max_heap_size = Some(HeapLimit::parse(value)?);
                    true
                }
                _ => false,
            };
            if !valid {
                return None;
            }
        }
        Some(opts)
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_demonitor(ctx: *mut ProcCtx, r: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (mut flush, mut info) = (false, false);
    let mut cur = opts;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        match (opt & TAG_MASK == TAG_ATOM).then(|| atom_bytes(opt)) {
            Some(b"flush") => flush = true,
            Some(b"info") => info = true,
            _ => return raise_badarg(ctx),
        }
        cur = unsafe { *p.add(1) };
    }
    if cur != NIL || r & 0xF != REF_TAG4 {
        return raise_badarg(ctx);
    }
    let active = remove_monitor(ctx, r);
    if flush && !active {
        flush_down(cur_proc(ctx), r);
    }
    if active || !info {
        known().true_a
    } else {
        known().false_a
    }
}

pub(crate) fn demonitor_flush(ctx: &mut ProcCtx, r: u64) {
    if !remove_monitor(ctx, r) {
        flush_down(cur_proc(ctx), r);
    }
}

fn flush_down(p: &mut Process, r: u64) {
    remove_messages(p, Some(r), |msg: u64| -> bool {
        if msg & TAG_MASK != TAG_BOXED || msg == 0 {
            return false;
        }
        let tp = msg as *const u64;
        let h = unsafe { *tp };
        h & 0xff == KIND_TUPLE && h >> 8 == 5 && unsafe { *tp.add(2) } == r
    });
}

/// See `Mailbox::remove_all`.
pub(crate) fn remove_messages(
    p: &mut Process,
    reference: Option<u64>,
    gone: impl FnMut(u64) -> bool,
) {
    drain_ingress(p);
    p.mailbox.remove_all(reference, gone);
}

#[no_mangle]
pub extern "C" fn mana_rt_exit2(ctx: *mut ProcCtx, pid: u64, reason: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if port_id(pid).is_some() {
        let reason = promote_term(ctx, reason);
        exit_port(ctx, pid, reason);
        return known().true_a;
    }
    let Some(id) = pid_id(pid) else {
        return raise_badarg(ctx);
    };
    let reason = promote_term(ctx, reason);
    if reason.term() == known().kill {
        let killed = Promoted::immediate(known().killed);
        exit_signal(ctx, ctx.current, id, killed, ExitVia::Kill);
    } else {
        exit_signal(ctx, ctx.current, id, reason, ExitVia::Signal);
    }
    if id == ctx.current && cur_proc(ctx).lstate.lock().pending_kill.is_some() {
        suspend_current(ctx); // The scheduler ends the process.
    }
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_trap_exit(ctx: *mut ProcCtx, flag: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let cell = proc_ref(ctx.global, ctx.current).unwrap();
    let p = unsafe { proc_mut(cell) };
    let mut ls = p.lstate.lock();
    let prev = ls.trap_exit;
    ls.trap_exit = flag == known().true_a;
    if prev {
        known().true_a
    } else {
        known().false_a
    }
}

pub(crate) fn wait_for_message(ctx: &mut ProcCtx) {
    loop {
        let p = cur_proc(ctx);
        drain_ingress(p);
        if !p.mailbox.is_empty() {
            return;
        }
        park(ctx, None, || true);
    }
}

/// Whether a hibernating process has a message. If not, the scheduler parks it,
/// because the process has no stack to wait on.
pub(crate) fn end_hibernation(ctx: &mut ProcCtx, pid: usize, p: &mut Process) -> bool {
    drain_ingress(p);
    if !p.mailbox.is_empty() {
        p.hibernating = false;
        return true;
    }
    *p.state.lock() = PState::Waiting(None);
    // As in `park`: an event before the change of the state woke nothing.
    if !p.ingress.is_empty() || p.lstate.lock().pending_kill.is_some() {
        wake(ctx, pid, p);
    }
    false
}

#[no_mangle]
pub extern "C" fn mana_rt_hibernate0(ctx: *mut ProcCtx) -> u64 {
    wait_for_message(unsafe { &mut *ctx });
    known().ok
}

/// Returns only to raise. The scheduler takes the stack, with its handlers, and
/// `m:f` becomes the first call of the process.
#[no_mangle]
pub extern "C" fn mana_rt_hibernate(ctx: *mut ProcCtx, m: u64, f: u64, a: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let atoms = [m, f].iter().all(|t| t & TAG_MASK == TAG_ATOM);
    if !atoms || proper_list_len(a, usize::MAX).is_none() {
        return raise_badarg(ctx);
    }
    let call = [
        Promoted::immediate(m),
        Promoted::immediate(f),
        promote_term(ctx, a),
    ];
    let call = shared_tuple(ctx, &call);
    let p = cur_proc(ctx);
    p.pending_closure = Some(call);
    p.hibernating = true;
    suspend_current(ctx);
    unreachable!("a hibernating process keeps no stack")
}
