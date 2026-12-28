//! The I/O reactor (mio). It serves sockets only. Files use direct
//! syscalls (TODO(io-pool)).

use super::*;

pub(crate) enum SockSource {
    Listener(mio::net::TcpListener),
    Stream(mio::net::TcpStream),
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ActiveMode {
    Passive,
    Once,
    Always,
}

pub(crate) struct SockEntry {
    pub(crate) source: SockSource,
    pub(crate) read_waiter: Option<usize>,
    pub(crate) write_waiter: Option<usize>,
    /// True if the source is registered with the poll of the reactor.
    /// Readiness is edge-triggered. The kernel re-arms the edge on new
    /// activity, and parkers only park after WouldBlock. As a result, no
    /// edge is missed.
    pub(crate) registered: bool,
    pub(crate) owner: usize,
    pub(crate) active: ActiveMode,
    pub(crate) binary: bool,
    pub(crate) rbuf: Vec<u8>,
    pub(crate) recv_oct: u64,
    pub(crate) send_oct: u64,
}

impl SockEntry {
    pub(crate) fn waiter(&mut self, want_read: bool) -> &mut Option<usize> {
        if want_read {
            &mut self.read_waiter
        } else {
            &mut self.write_waiter
        }
    }

    /// Call this under the same `SOCKETS` lock as the syscall that returned
    /// WouldBlock. The reactor drops an edge that finds no waiter.
    pub(crate) fn arm(&mut self, idx: usize, pid: usize, want_read: bool) -> Armed {
        *self.waiter(want_read) = Some(pid);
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

pub(crate) struct SocketTable {
    pub(crate) slots: Vec<Option<SockEntry>>,
    pub(crate) free: Vec<usize>,
}

impl SocketTable {
    pub(crate) fn insert(&mut self, e: SockEntry) -> usize {
        match self.free.pop() {
            Some(i) => {
                self.slots[i] = Some(e);
                i
            }
            None => {
                self.slots.push(Some(e));
                self.slots.len() - 1
            }
        }
    }
}

/// Lock order: the state of a process, then `SOCKETS`.
pub(crate) static SOCKETS: std::sync::Mutex<SocketTable> = std::sync::Mutex::new(SocketTable {
    slots: Vec::new(),
    free: Vec::new(),
});

thread_local! {
    static RECV_SCRATCH: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0u8; 65536]);
}

pub(crate) fn with_recv_scratch<R>(f: impl FnOnce(&mut [u8]) -> R) -> R {
    RECV_SCRATCH.with(|c| f(&mut c.borrow_mut()[..]))
}

pub(crate) static IO_WAKES: SegQueue<(usize, usize, bool)> = SegQueue::new();

pub(crate) static REACTOR_CMDS: SegQueue<usize> = SegQueue::new();

pub(crate) static REACTOR_WAKER: std::sync::OnceLock<mio::Waker> = std::sync::OnceLock::new();

pub(crate) static REACTOR_STARTED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

pub(crate) const REACTOR_WAKE_TOKEN: mio::Token = mio::Token(usize::MAX);

pub(crate) fn ensure_reactor(g: &'static Global) {
    if REACTOR_STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    std::thread::Builder::new()
        .name("mana-reactor".into())
        .spawn(move || reactor_thread(g))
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

pub(crate) fn reactor_thread(g: &'static Global) {
    let mut poll = mio::Poll::new().expect("mio poll");
    let waker = mio::Waker::new(poll.registry(), REACTOR_WAKE_TOKEN).expect("mio waker");
    REACTOR_WAKER.set(waker).ok();
    let mut events = mio::Events::with_capacity(256);
    loop {
        while let Some(idx) = REACTOR_CMDS.pop() {
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.slots.get_mut(idx).and_then(|s| s.as_mut()) else {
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
            let Some(entry) = tab.slots.get_mut(idx).and_then(|s| s.as_mut()) else {
                continue;
            };
            let closed = ev.is_read_closed() || ev.is_write_closed() || ev.is_error();
            if ev.is_readable() || closed {
                if let Some(pid) = entry.read_waiter {
                    IO_WAKES.push((pid, idx, true));
                    woke = true;
                } else if entry.active != ActiveMode::Passive {
                    IO_ACTIVE.push(idx);
                    woke = true;
                }
            }
            if ev.is_writable() || closed {
                if let Some(pid) = entry.write_waiter {
                    IO_WAKES.push((pid, idx, false));
                    woke = true;
                }
            }
        }
        if woke {
            for s in 0..g.n_scheds {
                wake_sched(g, s);
            }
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
        let mut st = p.state.lock();
        if matches!(*st, PState::Waiting(_)) {
            *st = PState::Runnable;
            drop(st);
            if p.home == ctx.sched_id {
                ctx.run_q.push_back(pid);
            } else {
                global.scheds[p.home].inject.push(pid);
                wake_sched(global, p.home);
            }
            continue;
        }
        drop(st);
        let tab = SOCKETS.lock().unwrap();
        let still_waiting = tab
            .slots
            .get(idx)
            .and_then(|s| s.as_ref())
            .is_some_and(|e| {
                if is_read {
                    e.read_waiter == Some(pid)
                } else {
                    e.write_waiter == Some(pid)
                }
            });
        drop(tab);
        if still_waiting {
            IO_WAKES.push((pid, idx, is_read));
        }
    }
}
