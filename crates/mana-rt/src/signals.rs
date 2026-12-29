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
    p.ingress.push(msg.term());
}

pub(crate) fn push_and_wake(ctx: &mut ProcCtx, id: usize, msg: Promoted) {
    let Some(cell) = proc_ref(ctx.global, id) else {
        return;
    };
    let p = unsafe { &*cell.0.get() };
    push(p, msg);
    wake(ctx, id, p);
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

pub(crate) fn process_death(ctx: &mut ProcCtx, pid: usize, reason: Promoted) {
    let g = ctx.global;
    let Some(cell) = proc_ref(g, pid) else {
        return;
    };
    if let Some(map) = NAME_REGISTRY.lock().unwrap().as_mut() {
        map.retain(|_, &mut p| p != pid);
    }
    let p = unsafe { proc_mut(cell) };
    let ls = {
        let dead = LinkState {
            dead: true,
            ..LinkState::default()
        };
        std::mem::replace(&mut *p.lstate.lock(), dead)
    };
    g.procs.write()[pid] = None;
    if let Some(mut coro) = p.coro.take() {
        // Frees the stack of a killed process. An unwind would cross the
        // compiled frames.
        unsafe { coro.force_reset() };
    }
    ets_owner_died(ctx, pid);
    if p.owns_sockets.load(Ordering::Acquire) {
        socket_owner_died(ctx, pid);
    }
    for (ref_id, watcher) in ls.monitors_on_me {
        let Some(cell) = proc_ref(g, watcher) else {
            continue;
        };
        let w = unsafe { proc_mut(cell) };
        let ref_term = (ref_id << 4) | REF_TAG4;
        let [tag, r, kind, from] =
            [known().down_up, ref_term, known().process, make_pid(pid)].map(Promoted::immediate);
        let msg = shared_tuple(ctx, &[tag, r, kind, from, reason]);
        {
            // As in `exit_signal`: no 'DOWN' message after `demonitor` returns.
            let mut ls = w.lstate.lock();
            let Some(i) = ls.monitoring.iter().position(|&(r, _)| r == ref_id) else {
                continue;
            };
            ls.monitoring.remove(i);
            push(w, msg);
        }
        wake(ctx, watcher, w);
    }
    for linked in ls.links {
        exit_signal(ctx, pid, linked, reason, ExitVia::Link);
    }
    for (ref_id, target) in ls.monitoring {
        if let Some(t) = proc_ref(g, target) {
            let t = unsafe { proc_mut(t) };
            t.lstate.lock().monitors_on_me.retain(|&(r, _)| r != ref_id);
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_make_ref(_ctx: *mut ProcCtx) -> u64 {
    make_ref_term()
}

#[no_mangle]
pub extern "C" fn mana_rt_link(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(id) = pid_id(pid) else { return 0 };
    let me = ctx.current;
    // This side first. If the other process dies after its side is set, its
    // death removes this entry.
    {
        let mut mine = cur_proc(ctx).lstate.lock();
        if mine.links.contains(&id) {
            return 1;
        }
        mine.links.push(id);
    }
    let linked = proc_ref(ctx.global, id).is_some_and(|cell| {
        let mut ls = unsafe { proc_mut(cell) }.lstate.lock();
        if !ls.dead && !ls.links.contains(&me) {
            ls.links.push(me);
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
    1
}

#[no_mangle]
pub extern "C" fn mana_rt_unlink(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(id) = pid_id(pid) else { return 0 };
    let me = ctx.current;
    if let Some(cell) = proc_ref(ctx.global, id) {
        unsafe { proc_mut(cell) }
            .lstate
            .lock()
            .links
            .retain(|&x| x != me);
    }
    if let Some(cell) = proc_ref(ctx.global, me) {
        unsafe { proc_mut(cell) }
            .lstate
            .lock()
            .links
            .retain(|&x| x != id);
    }
    1
}

#[no_mangle]
pub extern "C" fn mana_rt_monitor(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let r = make_ref_term();
    let ref_id = r >> 4;
    let me = ctx.current;
    let Some(id) = pid_id(pid) else { return r };
    // This side first, as in `mana_rt_link`.
    cur_proc(ctx).lstate.lock().monitoring.push((ref_id, id));
    let monitored = proc_ref(ctx.global, id).is_some_and(|cell| {
        let mut ls = unsafe { proc_mut(cell) }.lstate.lock();
        if !ls.dead {
            ls.monitors_on_me.push((ref_id, me));
        }
        !ls.dead
    });
    if !monitored {
        let mut mine = cur_proc(ctx).lstate.lock();
        mine.monitoring.retain(|&(r, _)| r != ref_id);
        drop(mine);
        let msg = shared_tuple(
            ctx,
            &[known().down_up, r, known().process, pid, known().noproc].map(Promoted::immediate),
        );
        push_and_wake(ctx, me, msg);
    }
    r
}

#[no_mangle]
pub extern "C" fn mana_rt_demonitor(ctx: *mut ProcCtx, r: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if r & 0xF != REF_TAG4 {
        return 0;
    }
    drop_alias(r);
    let ref_id = r >> 4;
    let me = ctx.current;
    let target = {
        let mecell = proc_ref(ctx.global, me).unwrap();
        let m = unsafe { proc_mut(mecell) };
        let mut ls = m.lstate.lock();
        let t = ls
            .monitoring
            .iter()
            .find(|&&(rid, _)| rid == ref_id)
            .map(|&(_, t)| t);
        ls.monitoring.retain(|&(rid, _)| rid != ref_id);
        t
    };
    if let Some(t) = target {
        if let Some(cell) = proc_ref(ctx.global, t) {
            unsafe { proc_mut(cell) }
                .lstate
                .lock()
                .monitors_on_me
                .retain(|&(rid, _)| rid != ref_id);
        }
    }
    1
}

pub(crate) static ALIASES: std::sync::Mutex<Option<std::collections::HashMap<u64, usize>>> =
    std::sync::Mutex::new(None);

/// TODO(alias-modes): every deactivation mode behaves like
/// demonitor.
#[no_mangle]
pub extern "C" fn mana_rt_monitor3(ctx: *mut ProcCtx, pid: u64, opts: u64) -> u64 {
    let r = mana_rt_monitor(ctx, pid);
    let ctxr = unsafe { &mut *ctx };
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctxr);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        if opt & TAG_MASK == TAG_BOXED && opt != 0 {
            let hp = opt as *const u64;
            let h = unsafe { *hp };
            if h & 0xff == KIND_TUPLE
                && h >> 8 == 2
                && atom_bytes(unsafe { *hp.add(1) }) == b"alias"
            {
                let mut guard = ALIASES.lock().unwrap();
                guard
                    .get_or_insert_with(Default::default)
                    .insert(r, ctxr.current);
            }
        }
        cur = unsafe { *p.add(1) };
    }
    r
}

pub(crate) fn drop_alias(r: u64) {
    if let Some(map) = ALIASES.lock().unwrap().as_mut() {
        map.remove(&r);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_demonitor_flush(ctx: *mut ProcCtx, r: u64) -> u64 {
    let res = mana_rt_demonitor(ctx, r);
    let ctx = unsafe { &mut *ctx };
    if res == 0 {
        return 0;
    }
    let me = ctx.current;
    let cell = proc_ref(ctx.global, me).unwrap();
    let p = unsafe { proc_mut(cell) };
    while let Some(m) = p.ingress.pop() {
        p.private.push_back(m);
    }
    let is_down_for = |msg: u64| -> bool {
        if msg & TAG_MASK != TAG_BOXED || msg == 0 {
            return false;
        }
        let tp = msg as *const u64;
        let h = unsafe { *tp };
        h & 0xff == KIND_TUPLE
            && h >> 8 == 5
            && unsafe { *tp.add(1) } == known().down_up
            && unsafe { *tp.add(2) } == r
    };
    let before = p.private.len();
    let mut removed_before_cursor = 0;
    let cursor = p.cursor;
    let mut i = 0;
    p.private.retain(|&m| {
        let keep = !is_down_for(m);
        if !keep && i < cursor {
            removed_before_cursor += 1;
        }
        i += 1;
        keep
    });
    p.cursor -= removed_before_cursor;
    if p.private.len() != before {
        2
    } else {
        1
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_exit2(ctx: *mut ProcCtx, pid: u64, reason: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(id) = pid_id(pid) else { return 0 };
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
    1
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

fn wait_for_message(ctx: &mut ProcCtx) {
    loop {
        let p = cur_proc(ctx);
        drain_ingress(p);
        if !p.private.is_empty() {
            return;
        }
        park(ctx, None, || true);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_hibernate0(ctx: *mut ProcCtx) -> u64 {
    wait_for_message(unsafe { &mut *ctx });
    known().ok
}

#[no_mangle]
pub extern "C" fn mana_rt_hibernate(ctx: *mut ProcCtx, m: u64, f: u64, a: u64) -> u64 {
    let ctxr = unsafe { &mut *ctx };
    let saved = ctxr.roots_head;
    let mut fr = [0u64, 1, a];
    fr[0] = saved;
    ctxr.roots_head = fr.as_ptr() as u64;
    wait_for_message(ctxr);
    let a = fr[2];
    ctxr.roots_head = saved;
    let r = mana_rt_apply3(ctx, m, f, a);
    if r == EXC_SENTINEL {
        return r;
    }
    let ctxr = unsafe { &mut *ctx };
    ctxr.exc_class = atom_intern(b"exit");
    ctxr.exc_reason = known().normal;
    EXC_SENTINEL
}
