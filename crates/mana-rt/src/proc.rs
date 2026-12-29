use super::*;

#[no_mangle]
pub extern "C" fn mana_rt_spawn_link(ctx: *mut ProcCtx, closure: u64) -> u64 {
    spawn_fun(unsafe { &mut *ctx }, closure, true, false).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn mana_rt_spawn_monitor(ctx: *mut ProcCtx, closure: u64) -> u64 {
    spawn_fun(unsafe { &mut *ctx }, closure, false, true).unwrap_or(0)
}

/// Returns `None` if `fun` is not a fun of arity 0.
fn spawn_fun(ctx: &mut ProcCtx, fun: u64, link: bool, monitor: bool) -> Option<u64> {
    if fun & TAG_MASK != TAG_BOXED || fun == 0 {
        return None;
    }
    let header = unsafe { *(fun as *const u64) };
    if header & 0xff != KIND_FUN || (header >> 8) & 0xff != 0 {
        return None;
    }
    let closure = promote_term(ctx, fun);
    Some(spawn_process(ctx, closure, link, monitor))
}

pub(crate) fn spawn_mfa_inner(
    ctx: &mut ProcCtx,
    m: u64,
    f: u64,
    args: u64,
    link: bool,
    monitor: bool,
) -> u64 {
    let mfa = [m, f, args].map(|t| promote_term(ctx, t));
    let pending = shared_tuple(ctx, &mfa);
    spawn_process(ctx, pending, link, monitor)
}

/// `closure` is a fun of arity 0 or an `{M, F, Args}` tuple. Returns the pid,
/// or `{Pid, Ref}` with `monitor`.
fn spawn_process(ctx: &mut ProcCtx, closure: Promoted, link: bool, monitor: bool) -> u64 {
    let global = ctx.global;
    let home = if global.n_scheds == 1 {
        0
    } else {
        global.spawn_rr.fetch_add(1, Ordering::Relaxed) % global.n_scheds
    };
    let id = register_process(
        global,
        Process::new(home, make_coroutine(global, home), Some(closure)),
    );
    let pid = make_pid(id);
    // Before the process is in a queue: it can exit as soon as it runs.
    if link {
        mana_rt_link(ctx, pid);
    }
    let monitor_ref = monitor.then(|| mana_rt_monitor(ctx, pid));
    if home == ctx.sched_id {
        ctx.run_q.push_back(id);
    } else {
        global.scheds[home].inject.push(id);
        wake_sched(global, home);
    }
    match monitor_ref {
        Some(r) => shared_tuple(ctx, &[pid, r].map(Promoted::immediate)).term(),
        None => pid,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_spawn_link_mfa(ctx: *mut ProcCtx, m: u64, f: u64, args: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM || f & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    spawn_mfa_inner(ctx, m, f, args, true, false)
}

#[no_mangle]
pub extern "C" fn mana_rt_spawn_opt_mfa(
    ctx: *mut ProcCtx,
    m: u64,
    f: u64,
    args: u64,
    opts: u64,
) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    if m & TAG_MASK != TAG_ATOM || f & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctxr);
    }
    let (mut link, mut monitor) = (false, false);
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctxr);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        if opt & TAG_MASK == TAG_ATOM {
            match atom_bytes(opt) {
                b"link" => link = true,
                b"monitor" => monitor = true,
                _ => {}
            }
        } else if opt & TAG_MASK == TAG_BOXED && opt != 0 {
            let hp = opt as *const u64;
            let h = unsafe { *hp };
            if h & 0xff == KIND_TUPLE && h >> 8 == 2 {
                let tag = unsafe { *hp.add(1) };
                if tag & TAG_MASK == TAG_ATOM && atom_bytes(tag) == b"monitor" {
                    monitor = true;
                }
            }
        }
        cur = unsafe { *p.add(1) };
    }
    spawn_mfa_inner(ctxr, m, f, args, link, monitor)
}

#[no_mangle]
pub extern "C" fn mana_rt_pd_put(ctx: *mut ProcCtx, k: u64, v: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let [k, v] = [k, v].map(|t| promote_term(ctx, t).term());
    let cell = proc_ref(ctx.global, ctx.current).expect("live current process");
    let p = unsafe { proc_mut(cell) };
    let mut pd = p.pdict.lock();
    match pd.iter_mut().find(|(ek, _)| mana_rt_eq_exact(*ek, k) == 1) {
        Some(e) => std::mem::replace(&mut e.1, v),
        None => {
            pd.push((k, v));
            known().undefined
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_pd_get(ctx: *mut ProcCtx, k: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let cell = proc_ref(ctx.global, ctx.current).expect("live current process");
    let p = unsafe { proc_mut(cell) };
    let pd = p.pdict.lock();
    pd.iter()
        .find(|(ek, _)| mana_rt_eq_exact(*ek, k) == 1)
        .map(|&(_, v)| v)
        .unwrap_or(known().undefined)
}

#[no_mangle]
pub extern "C" fn mana_rt_pd_erase(ctx: *mut ProcCtx, k: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let cell = proc_ref(ctx.global, ctx.current).expect("live current process");
    let p = unsafe { proc_mut(cell) };
    let mut pd = p.pdict.lock();
    match pd.iter().position(|(ek, _)| mana_rt_eq_exact(*ek, k) == 1) {
        Some(i) => pd.remove(i).1,
        None => known().undefined,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_pd_keys(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let cell = proc_ref(ctx.global, ctx.current).expect("live current process");
    let p = unsafe { proc_mut(cell) };
    let keys: Vec<u64> = p.pdict.lock().iter().map(|&(k, _)| k).collect();
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for k in keys {
        roots.push(k);
    }
    for i in (list + 1..roots.len()).rev() {
        let cell = roots.cons(i, list);
        roots.set(list, cell);
    }
    roots.get(list)
}

pub(crate) fn pdict_to_list(ctx: &mut ProcCtx, pid: usize) -> u64 {
    let entries: Vec<(u64, u64)> = match proc_ref(ctx.global, pid) {
        Some(cell) => unsafe { proc_mut(cell) }.pdict.lock().clone(),
        None => Vec::new(),
    };
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    let pair = roots.push(NIL);
    for &(k, v) in &entries {
        roots.push(k);
        roots.push(v);
    }
    for i in (0..entries.len()).rev() {
        let t = alloc_nursery(roots.ctx, 3);
        unsafe {
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = roots.get(pair + 1 + 2 * i);
            *t.add(2) = roots.get(pair + 2 + 2 * i);
        }
        roots.set(pair, t as u64);
        let cell = roots.cons(pair, list);
        roots.set(list, cell);
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_pd_get_all(ctx: *mut ProcCtx) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let cur = ctxr.current;
    pdict_to_list(ctxr, cur)
}

pub(crate) static NAME_REGISTRY: std::sync::Mutex<Option<std::collections::HashMap<u64, usize>>> =
    std::sync::Mutex::new(None);

#[no_mangle]
pub extern "C" fn mana_rt_register(ctx: *mut ProcCtx, name: u64, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if name & TAG_MASK != TAG_ATOM || atom_bytes(name) == b"undefined" || pid & 0xF != PID_TAG4 {
        return raise_badarg(ctx);
    }
    let id = (pid >> 4) as usize;
    if proc_ref(ctx.global, id).is_none() {
        return raise_badarg(ctx);
    }
    let mut guard = NAME_REGISTRY.lock().unwrap();
    let map = guard.get_or_insert_with(Default::default);
    if map.contains_key(&name) || map.values().any(|&p| p == id) {
        return raise_badarg(ctx);
    }
    map.insert(name, id);
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_whereis(ctx: *mut ProcCtx, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if name & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let guard = NAME_REGISTRY.lock().unwrap();
    match guard.as_ref().and_then(|m| m.get(&name)) {
        Some(&id) if proc_ref(ctx.global, id).is_some() => make_pid(id),
        _ => known().undefined,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_unregister(ctx: *mut ProcCtx, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut guard = NAME_REGISTRY.lock().unwrap();
    match guard.as_mut().and_then(|m| m.remove(&name)) {
        Some(_) => known().true_a,
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_process_info2(ctx: *mut ProcCtx, pid: u64, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if pid & 0xF != PID_TAG4 {
        return raise_badarg(ctx);
    }
    if item == NIL || item & TAG_MASK == TAG_CONS {
        return process_info_list(ctx, pid, item);
    }
    if item & TAG_MASK != TAG_ATOM || !PROCESS_INFO_ITEMS.contains(&atom_bytes(item)) {
        return raise_badarg(ctx);
    }
    let id = (pid >> 4) as usize;
    let Some(cell) = proc_ref(ctx.global, id) else {
        return known().undefined;
    };
    let p = unsafe { proc_mut(cell) };
    match atom_bytes(item) {
        b"registered_name" => {
            let guard = NAME_REGISTRY.lock().unwrap();
            let name = guard
                .as_ref()
                .and_then(|m| m.iter().find(|&(_, &p)| p == id).map(|(&n, _)| n));
            drop(guard);
            match name {
                Some(n) => {
                    let t = alloc_nursery(ctx, 3);
                    unsafe {
                        *t = (2 << 8) | KIND_TUPLE;
                        *t.add(1) = item;
                        *t.add(2) = n;
                    }
                    t as u64
                }
                None => NIL, // BEAM returns [] for an unnamed live process.
            }
        }
        b"dictionary" => {
            let saved = ctx.roots_head;
            let mut fr = [0u64, 1, 0];
            fr[0] = saved;
            ctx.roots_head = fr.as_ptr() as u64;
            fr[2] = pdict_to_list(ctx, id);
            let t = alloc_nursery(ctx, 3);
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = item;
                *t.add(2) = fr[2];
            }
            ctx.roots_head = saved;
            t as u64
        }
        b"trap_exit" => {
            let v = if p.lstate.lock().trap_exit {
                known().true_a
            } else {
                known().false_a
            };
            let t = alloc_nursery(ctx, 3);
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = item;
                *t.add(2) = v;
            }
            t as u64
        }
        b"links" => {
            let links = p.lstate.lock().links.clone();
            let saved = ctx.roots_head;
            let mut fr = [saved, 1, NIL];
            ctx.roots_head = fr.as_ptr() as u64;
            for linked in links {
                let cell = alloc_nursery(ctx, 2);
                unsafe {
                    *cell = make_pid(linked);
                    *cell.add(1) = fr[2];
                }
                fr[2] = cell as u64 | TAG_CONS;
            }
            let t = alloc_nursery(ctx, 3);
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = item;
                *t.add(2) = fr[2];
            }
            ctx.roots_head = saved;
            t as u64
        }
        b"current_stacktrace" => {
            // TODO(stacktraces): the runtime does not build stacktraces.
            let t = alloc_nursery(ctx, 3);
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = item;
                *t.add(2) = NIL;
            }
            t as u64
        }
        b"message_queue_len" => {
            let n = p.private.len() + p.ingress.len();
            let t = alloc_nursery(ctx, 3);
            unsafe {
                *t = (2 << 8) | KIND_TUPLE;
                *t.add(1) = item;
                *t.add(2) = ((n as u64) << 3) | TAG_SMALL;
            }
            t as u64
        }
        // TODO(process-info): the items that the runtime does not track.
        _ => known().undefined,
    }
}

/// The items of BEAM. Any other item is a badarg.
const PROCESS_INFO_ITEMS: &[&[u8]] = &[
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

fn process_info_list(ctx: &mut ProcCtx, pid: u64, items: u64) -> u64 {
    let mut names = Vec::new();
    let mut cur = items;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let item = unsafe { *p };
        if item & TAG_MASK != TAG_ATOM || !PROCESS_INFO_ITEMS.contains(&atom_bytes(item)) {
            return raise_badarg(ctx);
        }
        names.push(item);
        cur = unsafe { *p.add(1) };
    }
    if cur != NIL {
        return raise_badarg(ctx);
    }
    let id = (pid >> 4) as usize;
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for &item in names.iter().rev() {
        let info = mana_rt_process_info2(roots.ctx, pid, item);
        let pair = if type_rank(info) == 5 {
            info
        } else {
            shared_tuple(roots.ctx, &[item, info].map(Promoted::immediate)).term()
        };
        roots.prepend(list, pair);
    }
    if proc_ref(roots.ctx.global, id).is_none() {
        return known().undefined;
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_spawn_opt_fun(ctx: *mut ProcCtx, fun: u64, opts: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let (mut link, mut monitor) = (false, false);
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctxr);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        if opt & TAG_MASK == TAG_ATOM {
            match atom_bytes(opt) {
                b"link" => link = true,
                b"monitor" => monitor = true,
                _ => {}
            }
        } else if opt & TAG_MASK == TAG_BOXED && opt != 0 {
            let hp = opt as *const u64;
            let h = unsafe { *hp };
            if h & 0xff == KIND_TUPLE
                && h >> 8 == 2
                && atom_bytes(unsafe { *hp.add(1) }) == b"monitor"
            {
                monitor = true;
            }
        }
        cur = unsafe { *p.add(1) };
    }
    spawn_fun(ctxr, fun, link, monitor).unwrap_or_else(|| raise_badarg(ctxr))
}

#[no_mangle]
pub extern "C" fn mana_rt_yield(ctx: *mut ProcCtx) {
    let ctx = unsafe { &mut *ctx };
    suspend_current(ctx);
}

#[no_mangle]
pub extern "C" fn mana_rt_self(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &*ctx };
    make_pid(ctx.current)
}

#[no_mangle]
pub extern "C" fn mana_rt_spawn(ctx: *mut ProcCtx, closure: u64) -> u64 {
    spawn_fun(unsafe { &mut *ctx }, closure, false, false).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn mana_rt_send(ctx: *mut ProcCtx, pid: u64, msg: u64) {
    let mut pid = pid;
    if pid & 0xF == REF_TAG4 {
        let target = ALIASES
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|m| m.get(&pid).copied());
        match target {
            Some(t) => pid = make_pid(t),
            None => return,
        }
    } else if pid & TAG_MASK == TAG_ATOM {
        let ctxr = unsafe { &mut *ctx };
        match mana_rt_whereis(ctxr as *mut ProcCtx, pid) {
            p if p & 0xF == PID_TAG4 => pid = p,
            _ => return, // TODO(send-name): BEAM raises badarg here. This code returns instead.
        }
    }
    let Some(id) = pid_id(pid) else { return };
    let ctx = unsafe { &mut *ctx };
    let global = ctx.global;
    let Some(cell) = proc_ref(global, id) else {
        return;
    };
    let p = unsafe { &*cell.0.get() };
    let msg = if p.home == ctx.sched_id {
        msg
    } else {
        promote_term(ctx, msg).term()
    };
    p.dirty.store(true, Ordering::Release);
    p.ingress.push(msg);
    wake(ctx, id, p);
}

#[allow(clippy::mut_from_ref)]
pub(crate) fn cur_proc(ctx: &ProcCtx) -> &mut Process {
    debug_assert!(ctx.current_cell != 0);
    unsafe { proc_mut(&*(ctx.current_cell as *const ProcessCell)) }
}

pub(crate) fn drain_ingress(p: &mut Process) {
    while let Some(m) = p.ingress.pop() {
        p.private.push_back(m);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_recv_ready(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &*ctx };
    let p = cur_proc(ctx);
    p.recv_scanning = true;
    if p.private.len() <= p.cursor {
        drain_ingress(p);
    }
    (p.private.len() > p.cursor) as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_recv_peek(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &*ctx };
    let p = cur_proc(ctx);
    if p.private.len() > p.cursor {
        p.private[p.cursor]
    } else {
        NIL
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_recv_next(ctx: *mut ProcCtx) {
    let ctx = unsafe { &*ctx };
    cur_proc(ctx).cursor += 1;
}

#[no_mangle]
pub extern "C" fn mana_rt_recv_remove(ctx: *mut ProcCtx) {
    let ctx = unsafe { &*ctx };
    let p = cur_proc(ctx);
    let c = p.cursor;
    p.private.remove(c);
    end_receive(p);
}

/// The messages that a receive skipped are visible to the next one.
fn end_receive(p: &mut Process) {
    p.cursor = 0;
    p.recv_scanning = false;
    p.recv_deadline = None;
}

#[no_mangle]
pub extern "C" fn mana_rt_recv_wait(ctx: *mut ProcCtx, timeout: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let p = cur_proc(ctx);
    // An unmatched message restarts the wait, but not its time.
    let deadline = p.recv_deadline.or_else(|| {
        if timeout & TAG_MASK != TAG_SMALL {
            return None;
        }
        let ms = u64::try_from((timeout as i64) >> 3).unwrap_or(0);
        Instant::now().checked_add(Duration::from_millis(ms))
    });
    p.recv_deadline = deadline;
    loop {
        let p = cur_proc(ctx);
        drain_ingress(p);
        // A receive without clauses never looks at the mailbox. It must not
        // return for a message.
        if p.recv_scanning && p.private.len() > p.cursor {
            return 0;
        }
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
            end_receive(p);
            return 1;
        }
        park(ctx, deadline, || true);
    }
}
