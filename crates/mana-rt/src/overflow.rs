//! Reports the overflow of a process stack, which ends in a fault in the guard
//! page of the stack.

use super::*;

use std::cell::Cell;

/// The guard page of the running process, and its pid.
#[derive(Clone, Copy)]
struct Running {
    guard: usize,
    pid: usize,
}

const NOTHING: Running = Running { guard: 0, pid: 0 };

/// The handler runs on this stack, because the stack of the process is full.
const SIGNAL_STACK_BYTES: usize = 128 * 1024;

static PAGE_BYTES: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn page_bytes() -> usize {
    PAGE_BYTES.load(Ordering::Relaxed)
}

thread_local! {
    // Const and without a destructor, so the signal handler can read it.
    static RUNNING: Cell<Running> = const { Cell::new(NOTHING) };
}

/// Call this before the first process runs.
pub(crate) fn install_overflow_handler() {
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as usize;
    PAGE_BYTES.store(page, Ordering::Relaxed);
    for signal in [libc::SIGSEGV, libc::SIGBUS] {
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            let handler: extern "C" fn(_, _, _) = on_fault;
            action.sa_sigaction = handler as usize;
            action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    }
}

/// Call this on each scheduler thread. The thread keeps the stack to its end.
pub(crate) fn install_signal_stack() {
    let stack = Box::leak(vec![0u8; SIGNAL_STACK_BYTES].into_boxed_slice());
    unsafe {
        let mut alt: libc::stack_t = std::mem::zeroed();
        alt.ss_sp = stack.as_mut_ptr().cast();
        alt.ss_size = SIGNAL_STACK_BYTES;
        libc::sigaltstack(&alt, std::ptr::null_mut());
    }
}

/// `guard` is the lowest address of the stack of the process.
pub(crate) fn enter_stack(guard: usize, pid: usize) {
    RUNNING.set(Running { guard, pid });
}

pub(crate) fn leave_stack() {
    RUNNING.set(NOTHING);
}

/// Only async-signal-safe functions may run here.
extern "C" fn on_fault(signal: libc::c_int, info: *mut libc::siginfo_t, _: *mut libc::c_void) {
    let address = unsafe { (*info).si_addr() } as usize;
    let Running { guard, pid } = RUNNING.get();
    let page = page_bytes();
    if guard == 0 || !(guard..guard + page).contains(&address) {
        // The default action follows when this function returns.
        unsafe {
            libc::signal(signal, libc::SIG_DFL);
            libc::raise(signal);
        }
        return;
    }
    let mut digits = [0u8; 20];
    let mut first = digits.len();
    let mut rest = pid;
    loop {
        first -= 1;
        digits[first] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    for part in [
        &b"mana: stack overflow in process <0."[..],
        &digits[first..],
        b".0>\n",
    ] {
        unsafe { libc::write(libc::STDERR_FILENO, part.as_ptr().cast(), part.len()) };
    }
    unsafe { libc::_exit(70) }
}
