//! Operating system signals: `os:set_signal/2`, and the messages to
//! `erl_signal_server`.

use super::*;
use std::sync::atomic::AtomicI32;
use std::sync::OnceLock;

const SIGNALS: &[(&[u8], libc::c_int)] = &[
    (b"sighup", libc::SIGHUP),
    (b"sigquit", libc::SIGQUIT),
    (b"sigabrt", libc::SIGABRT),
    (b"sigalrm", libc::SIGALRM),
    (b"sigterm", libc::SIGTERM),
    (b"sigusr1", libc::SIGUSR1),
    (b"sigusr2", libc::SIGUSR2),
    (b"sigchld", libc::SIGCHLD),
    (b"sigstop", libc::SIGSTOP),
    (b"sigtstp", libc::SIGTSTP),
    (b"sigcont", libc::SIGCONT),
    (b"sigwinch", libc::SIGWINCH),
    #[cfg(target_os = "macos")]
    (b"siginfo", libc::SIGINFO),
];

/// The signals that BEAM handles from its start.
const HANDLED: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGQUIT, libc::SIGUSR1];

/// The write end of the pipe to the signal thread.
static PIPE: AtomicI32 = AtomicI32::new(-1);

/// Only async-signal-safe functions may run here.
extern "C" fn on_signal(signal: libc::c_int) {
    let byte = signal as u8;
    unsafe {
        let errno = errno_location();
        let saved = *errno;
        libc::write(PIPE.load(Ordering::Relaxed), (&raw const byte).cast(), 1);
        *errno = saved;
    }
}

unsafe fn errno_location() -> *mut libc::c_int {
    #[cfg(target_os = "macos")]
    return unsafe { libc::__error() };
    #[cfg(not(target_os = "macos"))]
    return unsafe { libc::__errno_location() };
}

fn set_action(signal: libc::c_int, handler: libc::sighandler_t) {
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = handler;
        // The stack of a process is too small for a handler.
        action.sa_flags = libc::SA_RESTART | libc::SA_ONSTACK;
        libc::sigemptyset(&mut action.sa_mask);
        libc::sigaction(signal, &action, std::ptr::null_mut());
    }
}

fn handler() -> libc::sighandler_t {
    let handler: extern "C" fn(libc::c_int) = on_signal;
    handler as libc::sighandler_t
}

/// Call this before the first process runs.
pub(crate) fn install_signal_handlers(notifier: Notifier) {
    let mut fds = [0; 2];
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return;
    }
    for fd in fds {
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    // A handler must not block when the pipe is full.
    unsafe { libc::fcntl(fds[1], libc::F_SETFL, libc::O_NONBLOCK) };
    PIPE.store(fds[1], Ordering::Relaxed);
    let builder = std::thread::Builder::new().name("mana-signals".into());
    let thread = builder.stack_size(64 * 1024).spawn(move || loop {
        let mut byte = 0u8;
        let n = unsafe { libc::read(fds[0], (&raw mut byte).cast(), 1) };
        if n == 1 {
            deliver(notifier, byte as libc::c_int);
        }
    });
    if thread.is_ok() {
        for signal in HANDLED {
            set_action(signal, handler());
        }
    }
}

fn deliver(notifier: Notifier, signal: libc::c_int) {
    static MESSAGES: [OnceLock<Eternal>; 64] = [const { OnceLock::new() }; 64];
    let Some((name, _)) = SIGNALS.iter().find(|(_, s)| *s == signal) else {
        return;
    };
    let server = atom_intern(b"erl_signal_server");
    let names = NAME_REGISTRY.lock().unwrap();
    let pid = names.as_ref().and_then(|names| names.get(&server).copied());
    drop(names);
    if let Some(pid) = pid {
        let msg = MESSAGES[signal as usize].get_or_init(|| {
            let msg = [
                (2 << 8) | KIND_TUPLE,
                atom_intern(b"notify"),
                atom_intern(name),
            ];
            eternal_deep_copy(msg.as_ptr() as u64)
        });
        return notifier.deliver(pid, *msg);
    }
    // The program has no `erl_signal_server`. This is what its first handler,
    // `erl_signal_handler`, does.
    match signal {
        libc::SIGTERM | libc::SIGQUIT => stop(notifier, 0),
        libc::SIGUSR1 => {
            eprintln!("Received SIGUSR1");
            stop(notifier, 1);
        }
        _ => {}
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_set_signal(ctx: *mut ProcCtx, signal: u64, option: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if signal & TAG_MASK != TAG_ATOM || option & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let name = atom_bytes(signal);
    let Some((_, signal)) = SIGNALS.iter().find(|(n, _)| *n == name) else {
        return raise_badarg(ctx);
    };
    let action = match atom_bytes(option) {
        b"default" => libc::SIG_DFL,
        b"ignore" => libc::SIG_IGN,
        b"handle" => handler(),
        _ => return raise_badarg(ctx),
    };
    set_action(*signal, action);
    known().ok
}
