//! The start and the end of the program: the servers that BEAM starts with its
//! applications, exit statuses, `erlang:halt`, `init:stop`, and the
//! `System.at_exit/1` hooks. The statuses are those of `Kernel.CLI.run/1`.

use super::*;
use std::sync::atomic::{AtomicBool, AtomicI64};

/// The name, the module, and the argument of the servers that the program
/// calls. With `Event`, the module is the first handler of a `gen_event`. With
/// `Own`, `Module:start()` starts the server.
struct Server {
    behaviour: Behaviour,
    name: u64,
    module: u64,
    arg: u64,
}

#[derive(PartialEq)]
enum Behaviour {
    Server,
    Event,
    Own,
}

static SERVERS: Mutex<Vec<Server>> = Mutex::new(Vec::new());

/// Whether the program contains the logger of OTP and Elixir.
pub(crate) static HAS_LOGGER: AtomicBool = AtomicBool::new(false);

/// The terms are atoms or `[]`.
#[no_mangle]
pub extern "C" fn mana_rt_add_server(_: *mut ProcCtx, name: u64, module: u64, arg: u64) -> u64 {
    SERVERS.lock().push(Server {
        behaviour: Behaviour::Server,
        name,
        module,
        arg,
    });
    NIL
}

#[no_mangle]
pub extern "C" fn mana_rt_add_event_manager(
    _: *mut ProcCtx,
    name: u64,
    module: u64,
    arg: u64,
) -> u64 {
    SERVERS.lock().push(Server {
        behaviour: Behaviour::Event,
        name,
        module,
        arg,
    });
    NIL
}

#[no_mangle]
pub extern "C" fn mana_rt_add_own_server(_: *mut ProcCtx, name: u64, module: u64, arg: u64) -> u64 {
    SERVERS.lock().push(Server {
        behaviour: Behaviour::Own,
        name,
        module,
        arg,
    });
    NIL
}

/// The call `{local, Name}`, then `args`. Returns whether it answers `ok`.
fn start(ctx: &mut ProcCtx, module: &[u8], function: &[u8], name: u64, args: &[u64]) -> bool {
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for &arg in args.iter().rev() {
        roots.prepend(list, arg);
    }
    let local = tuple_term(roots.ctx, &[atom_intern(b"local"), name]);
    roots.prepend(list, local);
    let list = roots.get(list);
    let started = mana_rt_apply3(roots.ctx, atom_intern(module), atom_intern(function), list);
    started != EXC_SENTINEL && tuple_elems(started).is_some_and(|t| t[0] == known().ok)
}

/// Starts the servers from the main process, before the entry.
pub(crate) fn start_servers(ctx: &mut ProcCtx) {
    let servers = std::mem::take(&mut *SERVERS.lock());
    seed_ac_tab(ctx);
    // `kernel` sets this at its start, for `os:cmd`.
    let shell = os_text_to_list(ctx, b"/bin/sh");
    let key = atom_intern(b"kernel_os_cmd_shell");
    unsafe {
        let _ = mana_rt_pt_put(ctx.into(), Arg::from_raw(key), Arg::from_raw(shell));
    }
    for server in servers {
        let Server {
            name, module, arg, ..
        } = server;
        let started = match server.behaviour {
            Behaviour::Server => start(ctx, b"gen_server", b"start", name, &[module, arg, NIL]),
            Behaviour::Event => {
                start(ctx, b"gen_event", b"start", name, &[]) && add_handler(ctx, name, module, arg)
            }
            Behaviour::Own => mana_rt_apply3(ctx, module, atom_intern(b"start"), NIL) == known().ok,
        };
        if !started {
            eprintln!("mana: cannot start the server {}", term_text(name));
            exit(1);
        }
        if name == atom_intern(b"logger") {
            HAS_LOGGER.store(true, Ordering::Relaxed);
        }
    }
    if HAS_LOGGER.load(Ordering::Relaxed) && call_logger(ctx, b"ready") != known().ok {
        eprintln!("mana: cannot start the logger");
        exit(1);
    }
}

fn call_logger(ctx: &mut ProcCtx, function: &[u8]) -> u64 {
    let module = atom_intern(b"Elixir.Mana.Logger");
    mana_rt_apply3(ctx, module, atom_intern(function), NIL)
}

fn add_handler(ctx: &mut ProcCtx, name: u64, handler: u64, arg: u64) -> bool {
    let mut roots = Roots::new(ctx);
    let args = roots.push(NIL);
    for t in [arg, handler, name] {
        roots.prepend(args, t);
    }
    let args = roots.get(args);
    let (module, function) = (atom_intern(b"gen_event"), atom_intern(b"add_handler"));
    mana_rt_apply3(roots.ctx, module, function, args) == known().ok
}

/// The status of the first `init:stop` in a program without applications to
/// stop, or a negative number. The program ends when a process next gives up its
/// scheduler.
static STOP: AtomicI64 = AtomicI64::new(-1);

fn set_stop(status: i64) {
    let _ = STOP.compare_exchange(-1, status, Ordering::Relaxed, Ordering::Relaxed);
}

/// `{stop, {stop, Status}}`, the message of `init:stop/1` to the process
/// `init`. The process is `Mana.Init`, which stops the applications.
fn stop_message(ctx: &mut ProcCtx, status: Promoted) -> Promoted {
    let stop = Promoted::immediate(atom_intern(b"stop"));
    let reason = shared_tuple(ctx, &[stop, status]);
    shared_tuple(ctx, &[stop, reason])
}

/// Whether `init:stop` has stopped the applications. From then on, the end of
/// the main process does not change the status.
pub(crate) fn init_ends_program() -> bool {
    let registered = |name: &[u8]| whereis_id(atom_intern(name)).is_some();
    registered(b"init") && !registered(b"application_controller")
}

pub(crate) fn exit_if_stopped() {
    let status = STOP.load(Ordering::Relaxed);
    if status >= 0 {
        exit(status);
    }
}

fn exit(status: i64) -> ! {
    let _ = std::io::stdout().flush();
    std::process::exit(status as i32)
}

/// The status that `erlang:halt/1` and `init:stop/1` take. A string is the
/// slogan of a crash.
fn halt_status(t: u64) -> Option<i64> {
    if t & TAG_MASK == TAG_SMALL {
        return Some(t as i64 >> 3).filter(|s| *s >= 0);
    }
    let mut slogan = Vec::new();
    if t != NIL && t & TAG_MASK != TAG_CONS || chardata_flatten(t, &mut slogan).is_err() {
        return None;
    }
    eprintln!("{}", String::from_utf8_lossy(&slogan));
    Some(1)
}

#[no_mangle]
pub extern "C" fn mana_rt_halt(ctx: *mut ProcCtx, status: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let known_opts = list_elems(opts).is_some_and(|opts| {
        opts.iter()
            .all(|&o| matches!(option_pair(o), Some((b"flush" | b"flush_timeout", _))))
    });
    if !known_opts {
        return raise_badarg(ctx);
    }
    if status == atom_intern(b"abort") {
        let _ = std::io::stdout().flush();
        std::process::abort();
    }
    match halt_status(status) {
        Some(status) => exit(status),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_init_stop(ctx: *mut ProcCtx, status: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let byte = |t: &u64| t & TAG_MASK == TAG_SMALL && (0..256).contains(&(*t as i64 >> 3));
    let valid = match status & TAG_MASK {
        TAG_SMALL => status as i64 >= 0,
        _ => list_elems(status).is_some_and(|slogan| slogan.iter().all(byte)),
    };
    if !valid {
        return raise_badarg(ctx);
    }
    if let Some(init) = whereis_id(atom_intern(b"init")) {
        let status = promote_term(ctx, status);
        let message = stop_message(ctx, status);
        push_and_wake(ctx, init, message);
    } else if let Some(status) = halt_status(status) {
        set_stop(status);
    }
    known().ok
}

/// `init:stop/0` for a thread that is not a scheduler.
pub(crate) fn stop(notifier: Notifier) {
    let Some(init) = whereis_id(atom_intern(b"init")) else {
        return halt(notifier, 0);
    };
    let [stop, zero] = [atom_intern(b"stop"), TAG_SMALL];
    let reason = [(2 << 8) | KIND_TUPLE, stop, zero];
    let message = [(2 << 8) | KIND_TUPLE, stop, reason.as_ptr() as u64];
    notifier.deliver(init, Block::copy(message.as_ptr() as u64));
}

/// `erlang:halt/1` for a thread that is not a scheduler.
pub(crate) fn halt(notifier: Notifier, status: i64) {
    set_stop(status);
    notifier.wake_all();
}

/// Prints the pending exception.
pub(crate) fn print_uncaught(ctx: &ProcCtx) {
    eprintln!(
        "** exception {}: {}",
        term_text(ctx.exc_class),
        term_text(ctx.exc_reason)
    );
}

/// The logger can have messages when a signal ends the main process. Prints the
/// pending exception and lets the process of `Mana.Logger` end the program after
/// it has written them. Returns false if there is no such process.
pub(crate) fn halt_after_logs(ctx: &mut ProcCtx) -> bool {
    let Some(logger) = whereis_id(atom_intern(b"mana_logger")) else {
        return false;
    };
    print_uncaught(ctx);
    let halt = Promoted::immediate(atom_intern(b"halt"));
    let message = shared_tuple(ctx, &[halt, Promoted::immediate((1 << 3) | TAG_SMALL)]);
    push_and_wake(ctx, logger, message);
    true
}

/// The main process, or a process that it is linked to, was killed.
#[no_mangle]
pub extern "C" fn mana_rt_uncaught(ctx: *mut ProcCtx) -> ! {
    print_uncaught(unsafe { &*ctx });
    exit(1);
}

/// The status after the entry or a hook returned `v`, or `None` if it returned
/// normally.
fn exit_status(ctx: &ProcCtx, v: u64) -> Option<i64> {
    if v != EXC_SENTINEL {
        return None;
    }
    if ctx.exc_class != atom_intern(b"exit") || !exit_reason_is_quiet(ctx.exc_reason) {
        print_uncaught(ctx);
        return Some(1);
    }
    match tuple_elems(ctx.exc_reason) {
        Some([_, status]) if status & TAG_MASK == TAG_SMALL => Some(*status as i64 >> 3),
        _ => Some(0),
    }
}

/// Inserts a row, or a list of rows. It never collects.
pub(crate) fn ets_insert_raw(ctx: &mut ProcCtx, tab: u64, row: u64) {
    unsafe {
        let _ = mana_rt_ets_insert(ctx.into(), Arg::from_raw(tab), Arg::from_raw(row), 0);
    }
}

/// The value of a setting in the table `elixir_config`.
fn elixir_setting(ctx: &mut ProcCtx, key: &[u8]) -> Option<u64> {
    let rows = unsafe {
        let tab = Arg::from_raw(atom_intern(b"elixir_config"));
        let key = Arg::from_raw(atom_intern(key));
        mana_rt_ets_lookup(ctx.into(), tab, key).raw()
    };
    match tuple_elems(*list_elems(rows)?.first()?) {
        Some([_, value]) => Some(*value),
        _ => None,
    }
}

/// Runs the hooks of `System.at_exit/1` after the entry returned `v`, and ends
/// the program unless its status is 0.
pub(crate) fn finish_entry(ctx: &mut ProcCtx, v: u64) -> u64 {
    let ended = exit_status(ctx, v);
    if ended.is_none() && elixir_setting(ctx, b"no_halt") == Some(known().true_a) {
        loop {
            drain_ingress(cur_proc(ctx));
            park(ctx, None, || true);
        }
    }
    let mut status = ended.unwrap_or(0);
    let mut roots = Roots::new(ctx);
    let hooks = roots.push(NIL);
    loop {
        let set = elixir_setting(roots.ctx, b"at_exit").unwrap_or(NIL);
        if set == NIL {
            break;
        }
        roots.set(hooks, set);
        let row = [(2 << 8) | KIND_TUPLE, atom_intern(b"at_exit"), NIL];
        let tab = atom_intern(b"elixir_config");
        ets_insert_raw(roots.ctx, tab, row.as_ptr() as u64);
        while roots.get(hooks) & TAG_MASK == TAG_CONS {
            let args = alloc_nursery(roots.ctx, 2);
            let cell = (roots.get(hooks) & !TAG_MASK) as *const u64;
            let hook = unsafe {
                *args = ((status << 3) as u64) | TAG_SMALL;
                *args.add(1) = NIL;
                *cell
            };
            roots.set(hooks, unsafe { *cell.add(1) });
            let v = mana_rt_apply_fun(roots.ctx, hook, args as u64 | TAG_CONS);
            status = exit_status(roots.ctx, v).unwrap_or(status);
        }
    }
    if HAS_LOGGER.load(Ordering::Relaxed) {
        // The status is final, so the exit signal of a linked process comes too late.
        cur_proc(roots.ctx).lstate.lock().trap_exit = true;
        call_logger(roots.ctx, b"flush");
    }
    if status != 0 {
        exit(status);
    }
    NIL
}
