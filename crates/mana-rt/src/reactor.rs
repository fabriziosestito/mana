//! The I/O reactor (mio). It serves sockets only. Files use direct
//! syscalls (TODO(io-pool)).

use super::*;
use std::collections::VecDeque;
use std::io::Write;
use std::os::fd::AsRawFd;

pub(crate) enum SockSource {
    Listener(mio::net::TcpListener),
    Stream(mio::net::TcpStream),
    /// The connection has ended, and the socket lives until the program closes it.
    Closed,
}

impl SockSource {
    pub(crate) fn fd(&self) -> std::os::fd::RawFd {
        match self {
            SockSource::Listener(l) => l.as_raw_fd(),
            SockSource::Stream(s) => s.as_raw_fd(),
            SockSource::Closed => -1,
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

/// What `inet:getstat/1` tells about the messages in one direction.
#[derive(Default)]
pub(crate) struct Traffic {
    pub(crate) octets: u64,
    pub(crate) count: u64,
    pub(crate) max: u64,
    pub(crate) average: f64,
    pub(crate) deviation: f64,
}

impl Traffic {
    /// The formulas of `inet_input_count` in BEAM.
    pub(crate) fn add(&mut self, len: usize) {
        self.octets += len as u64;
        self.count += 1;
        self.max = self.max.max(len as u64);
        let (len, count) = (len as f64, self.count as f64);
        self.average += (len - self.average) / count;
        self.deviation += (len - self.average - self.deviation) / count;
    }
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
    /// A `gen_tcp:recv` that waits. A second one is an error.
    pub(crate) reader: Option<usize>,
    /// The reason for the next recv or send after the connection has ended. The
    /// calls after it get `enotconn`.
    pub(crate) recv_reason: Option<u64>,
    pub(crate) send_reason: Option<u64>,
    /// The program has ended its side with `gen_tcp:shutdown/2`.
    pub(crate) write_shut: bool,
    /// The owner gets one `tcp_closed` message at most.
    pub(crate) told_closed: bool,
    pub(crate) opts: SockOpts,
    pub(crate) rbuf: Vec<u8>,
    /// What the kernel has not taken yet. Only the reactor writes it.
    pub(crate) output: VecDeque<u8>,
    /// The error of a write in the reactor, for the next send.
    pub(crate) send_error: Option<std::io::Error>,
    pub(crate) received: Traffic,
    pub(crate) sent: Traffic,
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
            reader: None,
            recv_reason: None,
            send_reason: None,
            write_shut: false,
            told_closed: false,
            opts,
            rbuf: Vec::new(),
            output: VecDeque::new(),
            send_error: None,
            received: Traffic::default(),
            sent: Traffic::default(),
        }
    }

    pub(crate) fn waiters(&mut self, want_read: bool) -> &mut Vec<usize> {
        if want_read {
            &mut self.read_waiters
        } else {
            &mut self.write_waiters
        }
    }

    /// Closes the connection and keeps the socket. True if a process waits for
    /// it: the caller then wakes the schedulers.
    pub(crate) fn disconnect(&mut self, idx: usize) -> bool {
        // The drop of the source closes the fd.
        self.source = SockSource::Closed;
        self.rbuf.clear();
        self.output.clear();
        self.wake_waiters(idx, true) | self.wake_waiters(idx, false)
    }

    /// Queues a wake of the waiters. True if there is one.
    pub(crate) fn wake_waiters(&mut self, idx: usize, want_read: bool) -> bool {
        let waiters = self.waiters(want_read);
        for &pid in waiters.iter() {
            IO_WAKES.push((pid, idx, want_read));
        }
        !waiters.is_empty()
    }

    /// Writes `data` after the queued output, and queues what the kernel does not
    /// take.
    pub(crate) fn send(&mut self, idx: usize, mut data: &[u8]) {
        while self.output.is_empty() && self.send_error.is_none() && !data.is_empty() {
            match self.write(data) {
                0 => break,
                sent => data = &data[sent..],
            }
        }
        if self.send_error.is_none() && !data.is_empty() {
            self.output.extend(data);
            self.register(idx);
        }
    }

    /// Writes the queued output. True if none is left.
    fn flush(&mut self) -> bool {
        while !self.output.is_empty() {
            let mut output = std::mem::take(&mut self.output);
            let sent = self.write(output.as_slices().0);
            if self.send_error.is_some() {
                break;
            }
            output.drain(..sent);
            self.output = output;
            if sent == 0 {
                return false;
            }
        }
        true
    }

    /// The number of bytes that the kernel took. It is 0 if the socket is full or
    /// has an error.
    fn write(&mut self, data: &[u8]) -> usize {
        let SockSource::Stream(stream) = &mut self.source else {
            return 0;
        };
        loop {
            match stream.write(data) {
                Ok(sent) => {
                    OUTPUT_BYTES.fetch_add(sent as u64, Ordering::Relaxed);
                    return sent;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    if e.kind() != std::io::ErrorKind::WouldBlock {
                        self.send_error = Some(e);
                    }
                    return 0;
                }
            }
        }
    }

    fn register(&mut self, idx: usize) {
        if !self.registered {
            self.registered = true;
            REACTOR_CMDS.push(idx);
        }
    }

    /// Call this under the same `SOCKETS` lock as the syscall that returned
    /// WouldBlock. The reactor drops an edge that finds no waiter.
    pub(crate) fn arm(&mut self, idx: usize, pid: usize, want_read: bool) -> Armed {
        let waiters = self.waiters(want_read);
        if !waiters.contains(&pid) {
            waiters.push(pid);
        }
        self.register(idx);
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
                SockSource::Closed => continue,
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
            if (ev.is_writable() || closed) && entry.flush() {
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
