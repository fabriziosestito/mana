use super::*;

#[no_mangle]
pub extern "C" fn mana_rt_spawn_link(ctx: *mut ProcCtx, closure: u64) -> u64 {
    let opts = SpawnOpts {
        link: true,
        ..SpawnOpts::default()
    };
    spawn_fun(unsafe { &mut *ctx }, closure, opts).unwrap_or(0)
}

#[no_mangle]
pub extern "C" fn mana_rt_spawn_monitor(ctx: *mut ProcCtx, closure: u64) -> u64 {
    // Unlike the other spawn functions, this one checks the arity.
    if fun_arity(closure) != Some(0) {
        return 0;
    }
    let opts = SpawnOpts {
        monitor: Some(MonitorOpts::new()),
        ..SpawnOpts::default()
    };
    spawn_fun(unsafe { &mut *ctx }, closure, opts).unwrap_or(0)
}

/// Returns `None` if `fun` is not a fun. A wrong arity is an error of the new
/// process.
fn spawn_fun(ctx: &mut ProcCtx, fun: u64, opts: SpawnOpts) -> Option<u64> {
    fun_arity(fun)?;
    let closure = promote_term(ctx, fun);
    let origin = Origin::fun(Some(ctx.current));
    Some(spawn_process(ctx, closure, origin, opts))
}

pub(crate) fn spawn_mfa_inner(
    ctx: &mut ProcCtx,
    m: u64,
    f: u64,
    args: u64,
    opts: SpawnOpts,
) -> u64 {
    let mfa = [m, f, args].map(|t| promote_term(ctx, t));
    let pending = shared_tuple(ctx, &mfa);
    let origin = Origin {
        module: m,
        function: f,
        arity: proper_list_len(args, usize::MAX).unwrap_or(0),
        ..Origin::fun(Some(ctx.current))
    };
    spawn_process(ctx, pending, origin, opts)
}

/// `closure` is a fun or an `{M, F, Args}` tuple. Returns the pid,
/// or `{Pid, Ref}` with `monitor`.
fn spawn_process(ctx: &mut ProcCtx, closure: Promoted, mut origin: Origin, opts: SpawnOpts) -> u64 {
    if let Some(priority) = opts.priority {
        origin.priority = AtomicU64::new(priority);
    }
    if let Some(data) = opts.message_queue_data {
        origin.message_queue_data = AtomicU64::new(data);
    }
    if let Some(limit) = opts.max_heap_size {
        origin.max_heap_size = ProcessLimit::new(limit);
    }
    let parent = &cur_proc(ctx).origin;
    origin.group_leader = AtomicU64::new(parent.group_leader.load(Ordering::Relaxed));
    let global = ctx.global;
    let home = if global.n_scheds == 1 {
        0
    } else {
        global.spawn_rr.fetch_add(1, Ordering::Relaxed) % global.n_scheds
    };
    let id = register_process(
        global,
        Process::new(
            home,
            make_coroutine(global, home, new_stack(STACK_BYTES)),
            Some(closure),
            origin,
        ),
    );
    let pid = make_pid(id);
    // Before the process is in a queue: it can exit as soon as it runs.
    if opts.link {
        mana_rt_link(ctx, pid);
    }
    let monitor_ref = opts
        .monitor
        .map(|opts| monitor_process(ctx, Some(id), None, opts));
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
    let opts = SpawnOpts {
        link: true,
        ..SpawnOpts::default()
    };
    spawn_mfa_inner(ctx, m, f, args, opts)
}

#[no_mangle]
pub extern "C" fn mana_rt_spawn_monitor_mfa(ctx: *mut ProcCtx, m: u64, f: u64, args: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let is_atom = |t: u64| t & TAG_MASK == TAG_ATOM;
    if !is_atom(m) || !is_atom(f) || proper_list_len(args, usize::MAX).is_none() {
        return raise_badarg(ctx);
    }
    let opts = SpawnOpts {
        monitor: Some(MonitorOpts::new()),
        ..SpawnOpts::default()
    };
    spawn_mfa_inner(ctx, m, f, args, opts)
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
    let Some(opts) = SpawnOpts::parse(opts) else {
        return raise_badarg(ctxr);
    };
    spawn_mfa_inner(ctxr, m, f, args, opts)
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

/// `erlang:erase/0`
#[no_mangle]
pub extern "C" fn mana_rt_pd_erase_all(ctx: *mut ProcCtx) -> u64 {
    let all = mana_rt_pd_get_all(ctx);
    cur_proc(unsafe { &*ctx }).pdict.lock().clear();
    all
}

/// `erlang:get_keys/1`: the keys of a value.
#[no_mangle]
pub extern "C" fn mana_rt_pd_keys_of(ctx: *mut ProcCtx, v: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let keys: Vec<u64> = cur_proc(ctx)
        .pdict
        .lock()
        .iter()
        .filter(|&&(_, x)| mana_rt_eq_exact(x, v) == 1)
        .map(|&(k, _)| k)
        .collect();
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for &k in &keys {
        roots.push(k);
    }
    for i in 0..keys.len() {
        let key = roots.get(list + 1 + i);
        roots.prepend(list, key);
    }
    roots.get(list)
}

pub(crate) fn is_proc_lib(p: &Process) -> bool {
    let key = atom_intern(b"$initial_call");
    p.pdict.lock().iter().any(|&(k, _)| k == key)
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
    let mut guard = NAME_REGISTRY.lock().unwrap();
    let map = guard.get_or_insert_with(Default::default);
    if !is_open(ctx.global, id) || map.contains_key(&name) || map.values().any(|&p| p == id) {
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
    match whereis_id(name) {
        Some(id) if proc_ref(ctx.global, id).is_some() => make_pid(id),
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
pub extern "C" fn mana_rt_spawn_opt_fun(ctx: *mut ProcCtx, fun: u64, opts: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let Some(opts) = SpawnOpts::parse(opts) else {
        return raise_badarg(ctxr);
    };
    spawn_fun(ctxr, fun, opts).unwrap_or_else(|| raise_badarg(ctxr))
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
    spawn_fun(unsafe { &mut *ctx }, closure, SpawnOpts::default()).unwrap_or(0)
}

/// Returns the message.
#[no_mangle]
pub extern "C" fn mana_rt_send(ctx: *mut ProcCtx, dest: u64, msg: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let target = if let Some(id) = pid_id(dest) {
        Some(id)
    } else if dest & 0xF == REF_TAG4 {
        send_to_alias(ctx, dest, msg);
        None
    } else if port_id(dest).is_some() {
        port_message(ctx, dest, msg);
        None
    } else {
        match registered_name(dest) {
            Some((name, true)) => {
                let id = whereis_id(name);
                // Only the form without a node needs the name to exist.
                if id.is_none() && dest & TAG_MASK == TAG_ATOM {
                    return raise_badarg(ctx);
                }
                id
            }
            Some((_, false)) => None,
            None => return raise_badarg(ctx),
        }
    };
    if let Some(id) = target {
        deliver(ctx, id, msg);
    }
    msg
}

#[no_mangle]
pub extern "C" fn mana_rt_send3(ctx: *mut ProcCtx, dest: u64, msg: u64, opts: u64) -> u64 {
    let mut cur = opts;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        if opt != atom_intern(b"noconnect") && opt != atom_intern(b"nosuspend") {
            break;
        }
        cur = unsafe { *p.add(1) };
    }
    if cur != NIL {
        return raise_badarg(unsafe { &mut *ctx });
    }
    match mana_rt_send(ctx, dest, msg) {
        EXC_SENTINEL => EXC_SENTINEL,
        _ => known().ok,
    }
}

fn deliver(ctx: &mut ProcCtx, id: usize, msg: u64) {
    let Some(cell) = proc_ref(ctx.global, id) else {
        return;
    };
    let p = unsafe { &*cell.0.get() };
    let msg = if p.home == ctx.sched_id {
        msg
    } else {
        promote_term(ctx, msg).term()
    };
    p.dirty.store(true, Ordering::Release);
    p.ingress.push(Incoming {
        message: msg,
        alias: 0,
    });
    wake(ctx, id, p);
}

#[allow(clippy::mut_from_ref)]
pub(crate) fn cur_proc(ctx: &ProcCtx) -> &mut Process {
    debug_assert!(ctx.current_cell != 0);
    unsafe { proc_mut(&*(ctx.current_cell as *const ProcessCell)) }
}

pub(crate) fn drain_ingress(p: &mut Process) {
    while let Some(incoming) = p.ingress.pop() {
        p.private.push_back(incoming.message);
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
    let ms = match timeout & TAG_MASK {
        TAG_SMALL => u64::try_from((timeout as i64) >> 3)
            .ok()
            .filter(|&ms| ms <= MAX_TIMEOUT_MS)
            .map(Some),
        _ if timeout == atom_intern(b"infinity") => Some(None),
        _ => None,
    };
    let Some(ms) = ms else {
        end_receive(p);
        ctx.exc_class = atom_error();
        ctx.exc_reason = atom_intern(b"timeout_value");
        return EXC_SENTINEL;
    };
    let deadline = p
        .recv_deadline
        .or_else(|| Instant::now().checked_add(Duration::from_millis(ms?)));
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

#[no_mangle]
pub extern "C" fn mana_rt_node1(ctx: *mut ProcCtx, t: u64) -> u64 {
    if matches!(t & 0xF, PID_TAG4 | REF_TAG4) || sock_resolve(t).is_some() {
        return node_name();
    }
    raise_badarg(unsafe { &mut *ctx })
}
