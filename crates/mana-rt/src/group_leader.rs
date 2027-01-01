//! The group leader of a process: the I/O server that its output goes to. The
//! runtime writes the output itself while the leader is its own server.

use super::*;

/// The server of the runtime. It starts when a program asks for its pid.
static SERVER: Mutex<Option<usize>> = Mutex::new(None);

/// The process that `Origin::group_leader` stands for.
pub(crate) fn group_leader_id(ctx: &mut ProcCtx, leader: u64) -> usize {
    if let Some(id) = pid_id(leader) {
        return id;
    }
    *SERVER.lock().get_or_insert_with(|| start_server(ctx))
}

fn start_server(ctx: &mut ProcCtx) -> usize {
    let (global, home) = (ctx.global, ctx.sched_id);
    let coro = make_native_coroutine(global, home, serve);
    let origin = Origin {
        module: atom_intern(b"group"),
        function: atom_intern(b"server"),
        arity: 1,
        ..Origin::fun(None)
    };
    let id = register_process(global, Process::new(home, Some(coro), None, origin));
    ctx.run_q.push_back(id);
    id
}

#[no_mangle]
pub extern "C" fn mana_rt_group_leader(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let leader = cur_proc(ctx).origin.group_leader.load(Ordering::Relaxed);
    make_pid(group_leader_id(ctx, leader))
}

#[no_mangle]
pub extern "C" fn mana_rt_set_group_leader(ctx: *mut ProcCtx, leader: u64, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (Some(leader_id), Some(id)) = (pid_id(leader), pid_id(pid)) else {
        return raise_badarg(ctx);
    };
    // A process that has sent its exit signals can still be in the table.
    let Some(cell) = proc_ref(ctx.global, id).filter(|_| is_open(ctx.global, id)) else {
        return raise_badarg(ctx);
    };
    let own = *SERVER.lock() == Some(leader_id);
    let leader = if own { 0 } else { leader };
    let p = unsafe { &*cell.0.get() };
    p.origin.group_leader.store(leader, Ordering::Relaxed);
    known().true_a
}

/// The leader of the current process, if it is not the server of the runtime.
pub(crate) fn other_leader(ctx: &ProcCtx) -> Option<usize> {
    pid_id(cur_proc(ctx).origin.group_leader.load(Ordering::Relaxed))
}

/// `io:put_chars/1` with another group leader: a request of the I/O protocol.
/// It suspends the current process.
pub(crate) fn leader_put_chars(ctx: &mut ProcCtx, leader: usize, text: &[u8]) -> u64 {
    if leader == ctx.current {
        return raise_badarg(ctx);
    }
    let chars = shared_bin(ctx, text);
    let [put_chars, unicode, io_request] =
        [&b"put_chars"[..], b"unicode", b"io_request"].map(|a| Promoted::immediate(atom_intern(a)));
    let request = shared_tuple(ctx, &[put_chars, unicode, chars]);
    let me = Promoted::immediate(make_pid(ctx.current));
    // The death of the leader must not collect the request: nothing suspends
    // before the push.
    let monitor = monitor_process(ctx, Some(leader), None, MonitorOpts::new());
    let message = [io_request, me, Promoted::immediate(monitor), request];
    let message = shared_tuple(ctx, &message);
    push_and_wake(ctx, leader, message);
    let reply = atom_intern(b"io_reply");
    let is_reply = |t: &[u64]| t.len() == 3 && t[0] == reply && t[1] == monitor;
    match await_reply(ctx, monitor, is_reply) {
        Some(fields) if fields[2] == known().ok => known().ok,
        Some(_) => raise_badarg(ctx),
        None => {
            ctx.exc_class = atom_error();
            ctx.exc_reason = atom_intern(b"terminated");
            EXC_SENTINEL
        }
    }
}

/// Waits for the reply of a process under `monitor` and ends the monitor. None
/// is the death of the process.
pub(crate) fn await_reply(
    ctx: &mut ProcCtx,
    monitor: u64,
    is_reply: impl Fn(&[u64]) -> bool,
) -> Option<&'static [u64]> {
    let is_down = |t: &[u64]| t.len() == 5 && t[0] == known().down_up && t[1] == monitor;
    loop {
        let p = cur_proc(ctx);
        drain_ingress(p);
        let ends = |&m: &u64| tuple_elems(m).is_some_and(|t| is_reply(t) || is_down(t));
        let answer = p.mailbox.iter().position(ends);
        if let Some(answer) = answer.and_then(|i| p.mailbox.remove(i)) {
            let fields = tuple_elems(answer).unwrap_or_default();
            if is_down(fields) {
                return None;
            }
            demonitor_flush(ctx, monitor);
            return Some(fields);
        }
        park(ctx, None, || true);
    }
}

/// The body of the server.
fn serve(ctx: &mut ProcCtx) -> u64 {
    loop {
        wait_for_message(ctx);
        let Some(message) = cur_proc(ctx).mailbox.remove(0) else {
            continue;
        };
        let Some(&[tag, from, reply_as, request]) = tuple_elems(message) else {
            continue;
        };
        let Some(client) = pid_id(from) else {
            continue;
        };
        if tag != atom_intern(b"io_request") {
            continue;
        }
        let mut roots = Roots::new(ctx);
        let reply_as = roots.push(reply_as);
        let request = roots.push(request);
        let reply = answer(&mut roots, request);
        let reply_as = roots.get(reply_as);
        let fields = [
            Promoted::immediate(atom_intern(b"io_reply")),
            promote_term(roots.ctx, reply_as),
            reply,
        ];
        let reply = shared_tuple(roots.ctx, &fields);
        push_and_wake(roots.ctx, client, reply);
    }
}

fn error(ctx: &mut ProcCtx, reason: &[u8]) -> Promoted {
    let fields = [atom_error(), atom_intern(reason)];
    shared_tuple(ctx, &fields.map(Promoted::immediate))
}

/// The reply to the request at `request` in the root frame.
fn answer(roots: &mut Roots, request: usize) -> Promoted {
    let ok = Promoted::immediate(known().ok);
    let term = roots.get(request);
    if term == atom_intern(b"getopts") {
        let pair = |ctx: &mut ProcCtx, name: &[u8], value: u64| {
            let fields = [atom_intern(name), value];
            shared_tuple(ctx, &fields.map(Promoted::immediate))
        };
        let options = [
            pair(roots.ctx, b"binary", known().true_a),
            pair(roots.ctx, b"encoding", atom_intern(b"unicode")),
        ];
        return shared_list(roots.ctx, &options);
    }
    let fields = tuple_elems(term).unwrap_or_default();
    let name: &[u8] = match fields.first() {
        Some(&name) if name & TAG_MASK == TAG_ATOM => atom_bytes(name),
        _ => b"",
    };
    match (name, fields) {
        (b"setopts", [_, _]) => ok,
        (b"put_chars", &[_, chars]) => put_chars(roots.ctx, atom_intern(b"latin1"), chars),
        (b"put_chars", &[_, encoding, chars]) => put_chars(roots.ctx, encoding, chars),
        (b"put_chars", &[_, encoding, module, function, args]) => {
            match mana_rt_apply3(roots.ctx, module, function, args) {
                EXC_SENTINEL => error(roots.ctx, b"put_chars"),
                chars => put_chars(roots.ctx, encoding, chars),
            }
        }
        (b"requests", &[_, requests]) => {
            let mut reply = ok;
            let first = roots.len();
            for request in list_items(requests).unwrap_or_default() {
                roots.push(request);
            }
            for i in first..roots.len() {
                reply = answer(roots, i);
                let failed = tuple_elems(reply.term()).is_some_and(|t| t[0] == atom_error());
                if failed {
                    break;
                }
            }
            roots.truncate(first);
            reply
        }
        // The server does not read the standard input.
        (b"get_chars" | b"get_line" | b"get_until" | b"get_password" | b"get_geometry", _) => {
            error(roots.ctx, b"enotsup")
        }
        _ => error(roots.ctx, b"request"),
    }
}

fn put_chars(ctx: &mut ProcCtx, encoding: u64, chars: u64) -> Promoted {
    let mut text = Vec::new();
    let valid = if encoding == atom_intern(b"latin1") {
        let mut bytes = Vec::new();
        let valid = iolist_flatten(chars, &mut bytes).is_ok();
        text.extend(bytes.iter().map(|&b| b as char).collect::<String>().bytes());
        valid
    } else {
        chardata_flatten(chars, &mut text).is_ok() && std::str::from_utf8(&text).is_ok()
    };
    if !valid {
        return error(ctx, b"put_chars");
    }
    match write_device(atom_intern(b"standard_io"), &text) {
        Ok(()) => Promoted::immediate(known().ok),
        Err(_) => error(ctx, b"terminated"),
    }
}
