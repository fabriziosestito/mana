//! The I/O reactor (mio). It serves sockets only. Files use direct
//! syscalls (TODO(io-pool)).

use super::*;
use std::os::fd::AsRawFd;

pub(crate) enum SockSource {
    Listener(mio::net::TcpListener),
    Stream(mio::net::TcpStream),
}

impl SockSource {
    pub(crate) fn fd(&self) -> std::os::fd::RawFd {
        match self {
            SockSource::Listener(l) => l.as_raw_fd(),
            SockSource::Stream(s) => s.as_raw_fd(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ActiveMode {
    Passive,
    Once,
    Always,
    /// Passive after this many messages.
    Count(u16),
}

pub(crate) struct SockEntry {
    pub(crate) source: SockSource,
    /// Several processes can accept on one listener.
    pub(crate) read_waiters: Vec<usize>,
    pub(crate) write_waiters: Vec<usize>,
    /// True if the source is registered with the poll of the reactor.
    /// Readiness is edge-triggered. The kernel re-arms the edge on new
    /// activity, and parkers only park after WouldBlock. As a result, no
    /// edge is missed.
    pub(crate) registered: bool,
    pub(crate) owner: usize,
    /// A scheduler is in `active_pump` for this socket. A second pump would
    /// reorder the messages.
    pub(crate) pumping: bool,
    /// A send in progress. The others wait, so that no two sends mix.
    pub(crate) writer: Option<usize>,
    pub(crate) opts: SockOpts,
    pub(crate) rbuf: Vec<u8>,
    pub(crate) recv_oct: u64,
    pub(crate) send_oct: u64,
}

impl SockEntry {
    pub(crate) fn new(source: SockSource, owner: usize, opts: SockOpts) -> SockEntry {
        SockEntry {
            source,
            read_waiters: Vec::new(),
            write_waiters: Vec::new(),
            registered: false,
            owner,
            pumping: false,
            writer: None,
            opts,
            rbuf: Vec::new(),
            recv_oct: 0,
            send_oct: 0,
        }
    }

    pub(crate) fn waiters(&mut self, want_read: bool) -> &mut Vec<usize> {
        if want_read {
            &mut self.read_waiters
        } else {
            &mut self.write_waiters
        }
    }

    /// Queues a wake of the waiters. True if there is one.
    pub(crate) fn wake_waiters(&mut self, idx: usize, want_read: bool) -> bool {
        let waiters = self.waiters(want_read);
        for &pid in waiters.iter() {
            IO_WAKES.push((pid, idx, want_read));
        }
        !waiters.is_empty()
    }

    /// Call this under the same `SOCKETS` lock as the syscall that returned
    /// WouldBlock. The reactor drops an edge that finds no waiter.
    pub(crate) fn arm(&mut self, idx: usize, pid: usize, want_read: bool) -> Armed {
        let waiters = self.waiters(want_read);
        if !waiters.contains(&pid) {
            waiters.push(pid);
        }
        if !self.registered {
            self.registered = true;
            REACTOR_CMDS.push(idx);
        }
        Armed {
            idx,
            pid,
            want_read,
        }
    }
}

/// Proof that `SockEntry::arm` set a waiter. `park_on_socket` consumes it.
pub(crate) struct Armed {
    idx: usize,
    pid: usize,
    want_read: bool,
}

impl Armed {
    pub(crate) fn parts(self) -> (usize, usize, bool) {
        (self.idx, self.pid, self.want_read)
    }
}

/// Lock order: the state of a process, `SOCKETS`, the old space.
pub(crate) static SOCKETS: std::sync::Mutex<Handles<SockEntry>> =
    std::sync::Mutex::new(Handles::new());

thread_local! {
    static RECV_SCRATCH: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0u8; 65536]);
}

pub(crate) fn with_recv_scratch<R>(f: impl FnOnce(&mut [u8]) -> R) -> R {
    RECV_SCRATCH.with(|c| f(&mut c.borrow_mut()[..]))
}

/// A process, the socket that it waits for, and whether it reads.
pub(crate) static IO_WAKES: SegQueue<(usize, usize, bool)> = SegQueue::new();

/// In place of the socket, for a process that waits for a host name.
pub(crate) const NO_SOCKET: usize = usize::MAX;

pub(crate) static REACTOR_CMDS: SegQueue<usize> = SegQueue::new();

pub(crate) static REACTOR_WAKER: std::sync::OnceLock<mio::Waker> = std::sync::OnceLock::new();

pub(crate) static REACTOR_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) const REACTOR_WAKE_TOKEN: mio::Token = mio::Token(usize::MAX);

pub(crate) fn ensure_reactor(notifier: Notifier) {
    if REACTOR_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::Builder::new()
        .name("mana-reactor".into())
        .spawn(move || reactor_thread(notifier))
        .expect("reactor thread");
    while REACTOR_WAKER.get().is_none() {
        std::thread::yield_now();
    }
}

pub(crate) fn reactor_wake() {
    if let Some(w) = REACTOR_WAKER.get() {
        let _ = w.wake();
    }
}

pub(crate) fn reactor_thread(notifier: Notifier) {
    let mut poll = mio::Poll::new().expect("mio poll");
    let waker = mio::Waker::new(poll.registry(), REACTOR_WAKE_TOKEN).expect("mio waker");
    REACTOR_WAKER.set(waker).ok();
    let mut events = mio::Events::with_capacity(256);
    loop {
        while let Some(idx) = REACTOR_CMDS.pop() {
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                continue;
            };
            let interests = mio::Interest::READABLE | mio::Interest::WRITABLE;
            let res = match &mut entry.source {
                SockSource::Listener(l) => poll.registry().register(l, mio::Token(idx), interests),
                SockSource::Stream(s) => poll.registry().register(s, mio::Token(idx), interests),
            };
            let _ = res; // AlreadyExists on a duplicate request is not an error.
        }
        if poll.poll(&mut events, None).is_err() {
            continue; // EINTR
        }
        let mut woke = false;
        for ev in events.iter() {
            if ev.token() == REACTOR_WAKE_TOKEN {
                continue;
            }
            let idx = ev.token().0;
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                continue;
            };
            let closed = ev.is_read_closed() || ev.is_write_closed() || ev.is_error();
            if ev.is_readable() || closed {
                woke |= entry.wake_waiters(idx, true);
                if entry.opts.active != ActiveMode::Passive {
                    IO_ACTIVE.push(idx);
                    woke = true;
                }
            }
            if ev.is_writable() || closed {
                woke |= entry.wake_waiters(idx, false);
            }
        }
        if woke {
            notifier.wake_all();
        }
    }
}

pub(crate) fn drain_io_wakes(ctx: &mut ProcCtx) {
    let global = ctx.global;
    let n = IO_WAKES.len();
    for _ in 0..n {
        let Some((pid, idx, is_read)) = IO_WAKES.pop() else {
            break;
        };
        let Some(cell) = proc_ref(global, pid) else {
            continue;
        };
        let p = unsafe { &*cell.0.get() };
        if wake(ctx, pid, p) {
            continue;
        }
        let still_waiting = SOCKETS
            .lock()
            .unwrap()
            .get_mut(idx)
            .is_some_and(|e| e.waiters(is_read).contains(&pid));
        if still_waiting {
            IO_WAKES.push((pid, idx, is_read));
            // The process can park now, after its scheduler saw an empty queue.
            wake_sched(global, p.home);
        }
    }
}
