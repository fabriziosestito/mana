use super::*;

pub(crate) fn sock_handle(ctx: &mut ProcCtx, idx: usize) -> u64 {
    let p = alloc_nursery(ctx, 3);
    unsafe {
        *p = (2 << 8) | KIND_TUPLE;
        *p.add(1) = atom_intern(b"mana_socket");
        *p.add(2) = ((idx as u64) << 3) | TAG_SMALL;
    }
    p as u64
}

pub(crate) fn sock_resolve(t: u64) -> Option<usize> {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    unsafe {
        let p = t as *const u64;
        if *p != (2 << 8) | KIND_TUPLE {
            return None;
        }
        let tag = *p.add(1);
        if tag & TAG_MASK != TAG_ATOM || atom_bytes(tag) != b"mana_socket" {
            return None;
        }
        let idx = *p.add(2);
        if idx & TAG_MASK != TAG_SMALL {
            return None;
        }
        Some((idx as i64 >> 3) as usize)
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TcpOpts {
    pub(crate) binary: bool,
    pub(crate) active: ActiveMode,
    pub(crate) exit_on_close: bool,
}

pub(crate) fn parse_tcp_opts(mut cur: u64) -> Result<TcpOpts, ()> {
    let mut o = TcpOpts {
        binary: false,
        active: ActiveMode::Always,
        exit_on_close: true,
    };
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK == TAG_ATOM {
            match atom_bytes(h) {
                b"binary" => o.binary = true,
                b"list" => o.binary = false,
                _ => {}
            }
        } else if h & TAG_MASK == TAG_BOXED && h != 0 {
            unsafe {
                let t = h as *const u64;
                if *t == (2 << 8) | KIND_TUPLE && *t.add(1) & TAG_MASK == TAG_ATOM {
                    let v = *t.add(2);
                    match atom_bytes(*t.add(1)) {
                        b"mode" => {
                            if v & TAG_MASK == TAG_ATOM {
                                match atom_bytes(v) {
                                    b"binary" => o.binary = true,
                                    b"list" => o.binary = false,
                                    _ => return Err(()),
                                }
                            }
                        }
                        b"active" => {
                            o.active = if v & TAG_MASK == TAG_ATOM {
                                match atom_bytes(v) {
                                    b"false" => ActiveMode::Passive,
                                    b"once" => ActiveMode::Once,
                                    b"true" => ActiveMode::Always,
                                    _ => return Err(()),
                                }
                            } else {
                                return Err(());
                            }
                        }
                        b"exit_on_close" => {
                            o.exit_on_close = match v {
                                _ if v == known().true_a => true,
                                _ if v == known().false_a => false,
                                _ => return Err(()),
                            }
                        }
                        b"packet" => {
                            // TODO(packet): other packet modes.
                            let raw = (v & TAG_MASK == TAG_SMALL && v >> 3 == 0)
                                || (v & TAG_MASK == TAG_ATOM
                                    && matches!(atom_bytes(v), b"raw" | b"0"));
                            if !raw {
                                return Err(());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        cur = unsafe { *p.add(1) };
    }
    Ok(o)
}

enum Host {
    Address(std::net::IpAddr),
    Name(String),
}

fn host_of(t: u64) -> Result<Host, ()> {
    use std::net::{IpAddr, Ipv4Addr};
    if t & TAG_MASK == TAG_BOXED && t != 0 {
        unsafe {
            let p = t as *const u64;
            if *p == (4 << 8) | KIND_TUPLE {
                let mut o = [0u8; 4];
                for (i, b) in o.iter_mut().enumerate() {
                    let v = *p.add(1 + i);
                    if v & TAG_MASK != TAG_SMALL {
                        return Err(());
                    }
                    let v = v as i64 >> 3;
                    if !(0..=255).contains(&v) {
                        return Err(());
                    }
                    *b = v as u8;
                }
                let ip = Ipv4Addr::new(o[0], o[1], o[2], o[3]);
                return Ok(Host::Address(IpAddr::V4(ip)));
            }
        }
        return Err(());
    }
    let mut bytes = Vec::new();
    if t & TAG_MASK == TAG_ATOM {
        bytes.extend_from_slice(atom_bytes(t));
    } else if chardata_flatten(t, &mut bytes).is_err() {
        return Err(());
    }
    let name = String::from_utf8(bytes).map_err(|_| ())?;
    if name == "localhost" {
        return Ok(Host::Address(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    }
    Ok(name.parse().map_or(Host::Name(name), Host::Address))
}

/// The IPv4 addresses of a host name, or the reason of the error. The lookup
/// blocks, so it has its own thread.
fn resolve(
    ctx: &mut ProcCtx,
    name: String,
    deadline: Option<std::time::Instant>,
) -> Result<Vec<std::net::IpAddr>, &'static [u8]> {
    use std::net::ToSocketAddrs;
    let found = std::sync::Arc::new(std::sync::OnceLock::new());
    let (pid, notifier) = (ctx.current, Notifier::new(ctx.global));
    let answer = found.clone();
    let lookup = move || {
        let addresses: Vec<_> = (name.as_str(), 0)
            .to_socket_addrs()
            .map(|a| a.map(|a| a.ip()).filter(|ip| ip.is_ipv4()).collect())
            .unwrap_or_default();
        let _ = answer.set(addresses);
        IO_WAKES.push((pid, NO_SOCKET, true));
        notifier.wake_all();
    };
    std::thread::Builder::new()
        .name("mana-resolver".into())
        .spawn(lookup)
        .map_err(|_| b"system_limit".as_slice())?;
    while found.get().is_none() {
        if deadline.is_some_and(|dl| std::time::Instant::now() >= dl) {
            return Err(b"timeout");
        }
        drain_ingress(cur_proc(ctx));
        park(ctx, deadline, || found.get().is_none());
    }
    match found.get() {
        Some(addresses) if !addresses.is_empty() => Ok(addresses.clone()),
        _ => Err(b"nxdomain"),
    }
}

pub(crate) fn timeout_deadline(t: u64) -> Result<Option<std::time::Instant>, ()> {
    if t & TAG_MASK == TAG_ATOM && atom_bytes(t) == b"infinity" {
        return Ok(None);
    }
    if t & TAG_MASK == TAG_SMALL && (t as i64 >> 3) >= 0 {
        let ms = (t as i64 >> 3) as u64;
        return Ok(Some(
            std::time::Instant::now() + std::time::Duration::from_millis(ms),
        ));
    }
    Err(())
}

pub(crate) fn closed_err(ctx: &mut ProcCtx) -> u64 {
    pair_term(ctx, b"error", atom_intern(b"closed"))
}

/// Parks until the socket is ready. The caller then retries its syscall, or
/// sees the close. Returns false on timeout.
pub(crate) fn park_on_socket(
    ctx: &mut ProcCtx,
    armed: Armed,
    deadline: Option<std::time::Instant>,
) -> bool {
    let (idx, pid, want_read) = armed.parts();
    ensure_reactor(Notifier::new(ctx.global));
    reactor_wake();
    let expired = || deadline.is_some_and(|dl| std::time::Instant::now() >= dl);
    if expired() {
        clear_waiter(idx, pid, want_read);
        return false;
    }
    // Only a message that arrives after this drain skips the park. An
    // undrained message makes every retry skip it, and the caller spins.
    drain_ingress(cur_proc(ctx));
    // A close before the park frees the entry, and its wake is lost on a
    // process that still runs.
    let waiter_present = || {
        let mut tab = SOCKETS.lock().unwrap();
        let entry = tab.get_mut(idx);
        entry.is_some_and(|e| e.waiters(want_read).contains(&pid))
    };
    if !park(ctx, deadline, waiter_present) {
        clear_waiter(idx, pid, want_read);
        return true;
    }
    if expired() {
        clear_waiter(idx, pid, want_read);
        return false;
    }
    true
}

pub(crate) fn clear_waiter(idx: usize, pid: usize, want_read: bool) {
    let mut tab = SOCKETS.lock().unwrap();
    if let Some(entry) = tab.get_mut(idx) {
        entry.waiters(want_read).retain(|&w| w != pid);
    }
}

/// Waits until no other process sends on the socket. `Err` holds the result of
/// the BIF. Call `end_write` after the last `send_all`.
fn begin_write(ctx: &mut ProcCtx, idx: usize) -> Result<(), u64> {
    // `process_death` ends the write of a killed process.
    cur_proc(ctx).owns_sockets.store(true, Ordering::Release);
    loop {
        let armed = {
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return Err(closed_err(ctx));
            };
            if entry.writer.is_none() {
                entry.writer = Some(ctx.current);
                entry.write_waiters.retain(|&w| w != ctx.current);
                return Ok(());
            }
            entry.arm(idx, ctx.current, false)
        };
        park_on_socket(ctx, armed, None);
    }
}

fn end_write(ctx: &ProcCtx, idx: usize, pid: usize) {
    let woke = {
        let mut tab = SOCKETS.lock().unwrap();
        match tab.get_mut(idx) {
            Some(entry) if entry.writer == Some(pid) => {
                entry.writer = None;
                entry.write_waiters.retain(|&w| w != pid);
                entry.wake_waiters(idx, false)
            }
            _ => false,
        }
    };
    if woke {
        Notifier::new(ctx.global).wake_all();
    }
}

/// Sends all of `data`. `Err` holds the result of the BIF.
fn send_all(ctx: &mut ProcCtx, idx: usize, data: &[u8]) -> Result<(), u64> {
    let mut off = 0usize;
    loop {
        let step: Result<Result<usize, Armed>, std::io::Error> = {
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return Err(closed_err(ctx));
            };
            let SockSource::Stream(s) = &mut entry.source else {
                drop(tab);
                return Err(raise_badarg(ctx));
            };
            match s.write(&data[off..]) {
                Ok(k) => {
                    entry.send_oct += k as u64;
                    OUTPUT_BYTES.fetch_add(k as u64, Ordering::Relaxed);
                    Ok(Ok(k))
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    Ok(Err(entry.arm(idx, ctx.current, false)))
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => Err(e),
            }
        };
        match step {
            Ok(Ok(k)) => {
                off += k;
                if off == data.len() {
                    clear_waiter(idx, ctx.current, false);
                    return Ok(());
                }
            }
            Ok(Err(armed)) => {
                park_on_socket(ctx, armed, None);
            }
            Err(e) => {
                clear_waiter(idx, ctx.current, false);
                if e.kind() == std::io::ErrorKind::BrokenPipe
                    || e.kind() == std::io::ErrorKind::ConnectionReset
                {
                    return Err(closed_err(ctx));
                }
                return Err(err_tuple(ctx, &e));
            }
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_sendfile(
    ctx: *mut ProcCtx,
    fd_t: u64,
    sock: u64,
    off_t: u64,
    len_t: u64,
    _opts: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let file = match raw_file(fd_t) {
        Some(Ok(file)) => file,
        Some(Err(e)) => return err_tuple(ctx, &e),
        None => return pair_term(ctx, b"error", known().badarg),
    };
    let Some(sidx) = sock_resolve(sock) else {
        return raise_badarg(ctx);
    };
    if off_t & TAG_MASK != TAG_SMALL
        || len_t & TAG_MASK != TAG_SMALL
        || (off_t as i64 >> 3) < 0
        || (len_t as i64 >> 3) < 0
    {
        return raise_badarg(ctx);
    }
    let base = (off_t as i64 >> 3) as u64;
    let want = (len_t as i64 >> 3) as u64;
    if let Err(r) = begin_write(ctx, sidx) {
        return r;
    }
    let sent = send_file(ctx, &file, sidx, base, want);
    end_write(ctx, sidx, ctx.current);
    match sent {
        Ok(sent) => pair_term(ctx, b"ok", (sent << 3) | TAG_SMALL),
        Err(r) => r,
    }
}

/// Sends `want` bytes, or up to the end of the file if `want` is 0. Returns the
/// number of bytes. `Err` holds the result of the BIF.
fn send_file(
    ctx: &mut ProcCtx,
    file: &std::fs::File,
    sidx: usize,
    base: u64,
    want: u64,
) -> Result<u64, u64> {
    use std::os::unix::fs::FileExt;
    let mut sent = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if want > 0 && sent == want {
            break;
        }
        let cap = if want > 0 {
            std::cmp::min(buf.len() as u64, want - sent) as usize
        } else {
            buf.len()
        };
        let n = match file.read_at(&mut buf[..cap], base + sent) {
            Ok(n) => n,
            Err(e) => return Err(err_tuple(ctx, &e)),
        };
        if n == 0 {
            break; // EOF: return {ok, Sent} with the real count, like BEAM.
        }
        send_all(ctx, sidx, &buf[..n])?;
        sent += n as u64;
    }
    Ok(sent)
}

pub(crate) fn addr_tuple(ctx: &mut ProcCtx, addr: std::net::SocketAddr) -> u64 {
    let small = |v: i64| ((v << 3) as u64) | TAG_SMALL;
    let ip = match addr.ip() {
        std::net::IpAddr::V4(v4) => v4.octets(),
        std::net::IpAddr::V6(_) => [0, 0, 0, 0], // TODO(ipv6): return the real IPv6 address.
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    let a = alloc_nursery(ctx, 5);
    unsafe {
        *a = (4 << 8) | KIND_TUPLE;
        for (i, o) in ip.iter().enumerate() {
            *a.add(1 + i) = small(*o as i64);
        }
    }
    fr[2] = a as u64;
    let pair = alloc_nursery(ctx, 3);
    unsafe {
        *pair = (2 << 8) | KIND_TUPLE;
        *pair.add(1) = fr[2];
        *pair.add(2) = small(addr.port() as i64);
    }
    ctx.roots_head = saved;
    pair as u64
}

/// Returns `{ok, Socket}` or an `{error, Reason}`.
fn connect_to(
    ctx: &mut ProcCtx,
    addr: std::net::SocketAddr,
    opts: TcpOpts,
    deadline: Option<std::time::Instant>,
) -> Result<u64, u64> {
    let stream = match mio::net::TcpStream::connect(addr) {
        Ok(s) => s,
        Err(e) => return Err(err_tuple(ctx, &e)),
    };
    // Passive until the connect completes. The active pump reads the
    // socket, and that read consumes SO_ERROR.
    let passive = TcpOpts {
        active: ActiveMode::Passive,
        ..opts
    };
    let idx = insert_socket(ctx, SockSource::Stream(stream), passive);
    loop {
        let armed = {
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return Err(closed_err(ctx));
            };
            let SockSource::Stream(s) = &mut entry.source else {
                drop(tab);
                return Err(closed_err(ctx));
            };
            match s.peer_addr() {
                Ok(_) => {
                    entry.active = opts.active;
                    entry.write_waiters.clear();
                    drop(tab);
                    ensure_registered_active(ctx, idx);
                    if opts.active != ActiveMode::Passive {
                        IO_ACTIVE.push(idx);
                    }
                    let h = sock_handle(ctx, idx);
                    return Ok(pair_term(ctx, b"ok", h));
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotConnected
                        || e.raw_os_error() == Some(libc::EINPROGRESS) =>
                {
                    // A refused connect also reports NotConnected
                    // from peer_addr. The verdict lives in SO_ERROR.
                    if let Ok(Some(err)) = s.take_error() {
                        tab.remove(idx);
                        drop(tab);
                        return Err(err_tuple(ctx, &err));
                    }
                    entry.arm(idx, ctx.current, false)
                }
                Err(_) => {
                    let e = s
                        .take_error()
                        .ok()
                        .flatten()
                        .unwrap_or_else(|| std::io::Error::from(std::io::ErrorKind::Other));
                    tab.remove(idx);
                    drop(tab);
                    return Err(err_tuple(ctx, &e));
                }
            }
        };
        if !park_on_socket(ctx, armed, deadline) {
            let mut tab = SOCKETS.lock().unwrap();
            tab.remove(idx);
            drop(tab);
            return Err(pair_term(ctx, b"error", atom_intern(b"timeout")));
        }
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_tcp(ctx: *mut ProcCtx, op: u64, a: u64, b: u64, c: u64, d: u64) -> u64 {
    use std::io::Read;
    let ctx = unsafe { &mut *ctx };
    match op {
        T_CONNECT => {
            let Ok(host) = host_of(a) else {
                ctx.exc_class = atom_intern(b"exit");
                ctx.exc_reason = known().badarg;
                return EXC_SENTINEL;
            };
            if b & TAG_MASK != TAG_SMALL {
                return raise_badarg(ctx);
            }
            let port = (b as i64 >> 3) as u16;
            let Ok(opts) = parse_tcp_opts(c) else {
                return raise_badarg(ctx);
            };
            let Ok(deadline) = timeout_deadline(d) else {
                return raise_badarg(ctx);
            };
            let addresses = match host {
                Host::Address(ip) => vec![ip],
                Host::Name(name) => match resolve(ctx, name, deadline) {
                    Ok(addresses) => addresses,
                    Err(reason) => return pair_term(ctx, b"error", atom_intern(reason)),
                },
            };
            let mut failure = NIL;
            for ip in addresses {
                let addr = std::net::SocketAddr::new(ip, port);
                match connect_to(ctx, addr, opts, deadline) {
                    Ok(connected) => return connected,
                    Err(error) => failure = error,
                }
            }
            failure
        }
        T_LISTEN => {
            if a & TAG_MASK != TAG_SMALL {
                return raise_badarg(ctx);
            }
            let port = (a as i64 >> 3) as u16;
            let Ok(opts) = parse_tcp_opts(b) else {
                return raise_badarg(ctx);
            };
            let addr = std::net::SocketAddr::new(
                std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
                port,
            );
            match mio::net::TcpListener::bind(addr) {
                Ok(l) => {
                    let idx = insert_socket(ctx, SockSource::Listener(l), opts);
                    let h = sock_handle(ctx, idx);
                    pair_term(ctx, b"ok", h)
                }
                Err(e) => err_tuple(ctx, &e),
            }
        }
        T_ACCEPT => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let Ok(deadline) = timeout_deadline(b) else {
                return raise_badarg(ctx);
            };
            loop {
                let accepted: Result<Result<usize, Armed>, std::io::Error> = {
                    let mut tab = SOCKETS.lock().unwrap();
                    let Some(entry) = tab.get_mut(idx) else {
                        drop(tab);
                        return closed_err(ctx);
                    };
                    let opts = TcpOpts {
                        binary: entry.binary,
                        active: entry.active,
                        exit_on_close: entry.exit_on_close,
                    };
                    let SockSource::Listener(l) = &mut entry.source else {
                        drop(tab);
                        return raise_badarg(ctx);
                    };
                    match l.accept() {
                        Ok((stream, _)) => {
                            drop(tab);
                            let i = insert_socket(ctx, SockSource::Stream(stream), opts);
                            Ok(Ok(i))
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            Ok(Err(entry.arm(idx, ctx.current, true)))
                        }
                        Err(e) => Err(e),
                    }
                };
                match accepted {
                    Ok(Ok(i)) => {
                        clear_waiter(idx, ctx.current, true);
                        ensure_registered_active(ctx, i);
                        let h = sock_handle(ctx, i);
                        return pair_term(ctx, b"ok", h);
                    }
                    Err(e) => {
                        clear_waiter(idx, ctx.current, true);
                        return err_tuple(ctx, &e);
                    }
                    Ok(Err(armed)) => {
                        if !park_on_socket(ctx, armed, deadline) {
                            return pair_term(ctx, b"error", atom_intern(b"timeout"));
                        }
                    }
                }
            }
        }
        T_RECV => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            if b & TAG_MASK != TAG_SMALL || (b as i64 >> 3) < 0 {
                return raise_badarg(ctx);
            }
            let want = (b as i64 >> 3) as usize;
            let Ok(deadline) = timeout_deadline(c) else {
                return raise_badarg(ctx);
            };
            loop {
                enum Step {
                    Done(Vec<u8>, bool),
                    Closed,
                    Park(Armed),
                    Retry,
                    Err(std::io::Error),
                }
                let step = {
                    let mut tab = SOCKETS.lock().unwrap();
                    let Some(entry) = tab.get_mut(idx) else {
                        drop(tab);
                        return closed_err(ctx);
                    };
                    let binary = entry.binary;
                    if want > 0 && entry.rbuf.len() >= want {
                        let rest = entry.rbuf.split_off(want);
                        let data = std::mem::replace(&mut entry.rbuf, rest);
                        Step::Done(data, binary)
                    } else if want == 0 && !entry.rbuf.is_empty() {
                        let data = std::mem::take(&mut entry.rbuf);
                        Step::Done(data, binary)
                    } else {
                        let SockSource::Stream(s) = &mut entry.source else {
                            drop(tab);
                            return raise_badarg(ctx);
                        };
                        match with_recv_scratch(|chunk| {
                            s.read(chunk).inspect(|&k| {
                                entry.recv_oct += k as u64;
                                INPUT_BYTES.fetch_add(k as u64, Ordering::Relaxed);
                                entry.rbuf.extend_from_slice(&chunk[..k]);
                            })
                        }) {
                            Ok(0) => Step::Closed,
                            Ok(_) => {
                                if want == 0 || entry.rbuf.len() >= want {
                                    let take = if want == 0 { entry.rbuf.len() } else { want };
                                    let rest = entry.rbuf.split_off(take);
                                    let data = std::mem::replace(&mut entry.rbuf, rest);
                                    Step::Done(data, binary)
                                } else {
                                    // Readiness is edge-triggered: only
                                    // WouldBlock promises another edge.
                                    Step::Retry
                                }
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                Step::Park(entry.arm(idx, ctx.current, true))
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Step::Retry,
                            Err(e) => Step::Err(e),
                        }
                    }
                };
                match step {
                    Step::Done(data, binary) => {
                        clear_waiter(idx, ctx.current, true);
                        let term = if binary {
                            bytes_to_new_bin(ctx, &data)
                        } else {
                            bytes_to_byte_list(ctx, &data)
                        };
                        return pair_term(ctx, b"ok", term);
                    }
                    Step::Closed => {
                        clear_waiter(idx, ctx.current, true);
                        peer_closed(ctx, idx);
                        return closed_err(ctx);
                    }
                    Step::Err(e) => {
                        clear_waiter(idx, ctx.current, true);
                        return err_tuple(ctx, &e);
                    }
                    Step::Retry => {}
                    Step::Park(armed) => {
                        if !park_on_socket(ctx, armed, deadline) {
                            return pair_term(ctx, b"error", atom_intern(b"timeout"));
                        }
                    }
                }
            }
        }
        T_SEND => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let mut data = Vec::new();
            if iolist_flatten(b, &mut data).is_err() {
                return raise_badarg(ctx);
            }
            if let Err(r) = begin_write(ctx, idx) {
                return r;
            }
            let sent = send_all(ctx, idx, &data);
            end_write(ctx, idx, ctx.current);
            match sent {
                Ok(()) => atom_intern(b"ok"),
                Err(r) => r,
            }
        }
        T_CLOSE => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            close_socket(ctx, idx);
            atom_intern(b"ok")
        }
        T_SHUTDOWN => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let how = if b & TAG_MASK == TAG_ATOM {
                match atom_bytes(b) {
                    b"read" => std::net::Shutdown::Read,
                    b"write" => std::net::Shutdown::Write,
                    b"read_write" => std::net::Shutdown::Both,
                    _ => return raise_badarg(ctx),
                }
            } else {
                return raise_badarg(ctx);
            };
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return closed_err(ctx);
            };
            let SockSource::Stream(s) = &mut entry.source else {
                drop(tab);
                return raise_badarg(ctx);
            };
            let res = s.shutdown(how);
            drop(tab);
            match res {
                Ok(()) => atom_intern(b"ok"),
                Err(e) => err_tuple(ctx, &e),
            }
        }
        T_SETOPTS => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let Ok(opts) = parse_tcp_opts(b) else {
                return raise_badarg(ctx);
            };
            let has_mode_opt = |mut cur: u64, name: &[u8]| -> bool {
                while cur & TAG_MASK == TAG_CONS {
                    let p = (cur & !TAG_MASK) as *const u64;
                    let h = unsafe { *p };
                    if h & TAG_MASK == TAG_ATOM && atom_bytes(h) == name {
                        return true;
                    }
                    if h & TAG_MASK == TAG_BOXED && h != 0 {
                        unsafe {
                            let t = h as *const u64;
                            if *t == (2 << 8) | KIND_TUPLE
                                && *t.add(1) & TAG_MASK == TAG_ATOM
                                && atom_bytes(*t.add(1)) == name
                            {
                                return true;
                            }
                        }
                    }
                    cur = unsafe { *p.add(1) };
                }
                false
            };
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return closed_err(ctx);
            };
            let mut activated = false;
            if has_mode_opt(b, b"active") {
                let was = entry.active;
                entry.active = opts.active;
                activated = was == ActiveMode::Passive && opts.active != ActiveMode::Passive;
            }
            if has_mode_opt(b, b"exit_on_close") {
                entry.exit_on_close = opts.exit_on_close;
            }
            if has_mode_opt(b, b"binary") {
                entry.binary = true;
            }
            if has_mode_opt(b, b"list") {
                entry.binary = false;
            }
            drop(tab);
            if activated {
                ensure_registered_active(ctx, idx);
                IO_ACTIVE.push(idx);
                Notifier::new(ctx.global).wake_all();
            }
            atom_intern(b"ok")
        }
        T_CONTROLLING => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            if b & 0xF != PID_TAG4 {
                return raise_badarg(ctx);
            }
            let pid = (b >> 4) as usize;
            let owner = SOCKETS.lock().unwrap().get(idx).map(|e| e.owner);
            let Some(owner) = owner else {
                return closed_err(ctx);
            };
            if owner != ctx.current {
                return pair_term(ctx, b"error", atom_intern(b"not_owner"));
            }
            if !mark_socket_owner(ctx, pid) {
                return pair_term(ctx, b"error", atom_intern(b"badarg"));
            }
            if let Some(entry) = SOCKETS.lock().unwrap().get_mut(idx) {
                entry.owner = pid;
            }
            if proc_ref(ctx.global, pid).is_none() {
                close_socket(ctx, idx); // It died before it was the owner.
            }
            atom_intern(b"ok")
        }
        T_PEERNAME | T_SOCKNAME | T_PORT => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let addr = {
                let mut tab = SOCKETS.lock().unwrap();
                let Some(entry) = tab.get_mut(idx) else {
                    drop(tab);
                    return closed_err(ctx);
                };
                match (&entry.source, op) {
                    (SockSource::Stream(s), T_PEERNAME) => s.peer_addr(),
                    (SockSource::Stream(s), _) => s.local_addr(),
                    (SockSource::Listener(_), T_PEERNAME) => {
                        drop(tab);
                        return raise_badarg(ctx);
                    }
                    (SockSource::Listener(l), _) => l.local_addr(),
                }
            };
            match addr {
                Ok(sa) => {
                    if op == T_PORT {
                        let small = ((sa.port() as i64) << 3) as u64 | TAG_SMALL;
                        pair_term(ctx, b"ok", small)
                    } else {
                        let t = addr_tuple(ctx, sa);
                        pair_term(ctx, b"ok", t)
                    }
                }
                Err(e) => err_tuple(ctx, &e),
            }
        }
        T_GETSTAT => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let (recv_oct, send_oct) = {
                let tab = SOCKETS.lock().unwrap();
                let Some(entry) = tab.get(idx) else {
                    drop(tab);
                    return closed_err(ctx);
                };
                (entry.recv_oct, entry.send_oct)
            };
            let stats: [(&[u8], u64); 8] = [
                (b"recv_oct", recv_oct),
                (b"recv_cnt", 0),
                (b"recv_max", 0),
                (b"recv_avg", 0),
                (b"send_oct", send_oct),
                (b"send_cnt", 0),
                (b"send_max", 0),
                (b"send_avg", 0),
            ];
            let saved = ctx.roots_head;
            let mut fr = [0u64, 2, NIL, NIL];
            fr[0] = saved;
            ctx.roots_head = fr.as_ptr() as u64;
            for (name, v) in stats.iter().rev() {
                let t = alloc_nursery(ctx, 3);
                unsafe {
                    *t = (2 << 8) | KIND_TUPLE;
                    *t.add(1) = atom_intern(name);
                    *t.add(2) = ((*v as i64) << 3) as u64 | TAG_SMALL;
                }
                fr[3] = t as u64;
                let cell = alloc_nursery(ctx, 2);
                unsafe {
                    *cell = fr[3];
                    *cell.add(1) = fr[2];
                }
                fr[2] = cell as u64 | TAG_CONS;
            }
            let list = fr[2];
            ctx.roots_head = saved;
            pair_term(ctx, b"ok", list)
        }
        T_GETOPTS => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let (active, binary) = {
                let tab = SOCKETS.lock().unwrap();
                let Some(entry) = tab.get(idx) else {
                    drop(tab);
                    return closed_err(ctx);
                };
                (entry.active, entry.binary)
            };
            let mut wanted: Vec<&'static [u8]> = Vec::new();
            let mut cur = b;
            while cur & TAG_MASK == TAG_CONS {
                let p = (cur & !TAG_MASK) as *const u64;
                let o = unsafe { *p };
                if o & TAG_MASK == TAG_ATOM {
                    match atom_bytes(o) {
                        b"active" => wanted.push(b"active"),
                        b"mode" => wanted.push(b"mode"),
                        b"packet" => wanted.push(b"packet"),
                        b"nodelay" => wanted.push(b"nodelay"),
                        b"keepalive" => wanted.push(b"keepalive"),
                        b"reuseaddr" => wanted.push(b"reuseaddr"),
                        _ => {}
                    }
                }
                cur = unsafe { *p.add(1) };
            }
            let saved = ctx.roots_head;
            let mut fr = [0u64, 2, NIL, NIL];
            fr[0] = saved;
            ctx.roots_head = fr.as_ptr() as u64;
            for name in wanted.iter().rev() {
                let val = match *name {
                    b"active" => match active {
                        ActiveMode::Passive => known().false_a,
                        ActiveMode::Once => atom_intern(b"once"),
                        ActiveMode::Always => known().true_a,
                    },
                    b"mode" => {
                        if binary {
                            atom_intern(b"binary")
                        } else {
                            atom_intern(b"list")
                        }
                    }
                    b"packet" => TAG_SMALL,
                    _ => known().true_a,
                };
                let t = alloc_nursery(ctx, 3);
                unsafe {
                    *t = (2 << 8) | KIND_TUPLE;
                    *t.add(1) = atom_intern(name);
                    *t.add(2) = val;
                }
                fr[3] = t as u64;
                let cell = alloc_nursery(ctx, 2);
                unsafe {
                    *cell = fr[3];
                    *cell.add(1) = fr[2];
                }
                fr[2] = cell as u64 | TAG_CONS;
            }
            let list = fr[2];
            ctx.roots_head = saved;
            pair_term(ctx, b"ok", list)
        }
        _ => raise_badarg(ctx),
    }
}

pub(crate) static IO_ACTIVE: SegQueue<usize> = SegQueue::new();

pub(crate) fn shared_sock_handle(ctx: &mut ProcCtx, idx: usize) -> Promoted {
    shared_tuple(
        ctx,
        &[atom_intern(b"mana_socket"), ((idx as u64) << 3) | TAG_SMALL].map(Promoted::immediate),
    )
}

pub(crate) fn ensure_registered_active(ctx: &mut ProcCtx, idx: usize) {
    let mut need = false;
    {
        let mut tab = SOCKETS.lock().unwrap();
        if let Some(e) = tab.get_mut(idx) {
            if e.active != ActiveMode::Passive && !e.registered {
                e.registered = true;
                need = true;
            }
        }
    }
    if need {
        REACTOR_CMDS.push(idx);
        ensure_reactor(Notifier::new(ctx.global));
        reactor_wake();
    }
}

pub(crate) fn drain_io_active(ctx: &mut ProcCtx) {
    let n = IO_ACTIVE.len();
    for _ in 0..n {
        let Some(idx) = IO_ACTIVE.pop() else { break };
        active_pump(ctx, idx);
    }
}

fn insert_socket(ctx: &mut ProcCtx, source: SockSource, opts: TcpOpts) -> usize {
    cur_proc(ctx).owns_sockets.store(true, Ordering::Release);
    let entry = SockEntry::new(source, ctx.current, opts);
    SOCKETS.lock().unwrap().insert(entry)
}

/// False if the process is dead.
fn mark_socket_owner(ctx: &ProcCtx, pid: usize) -> bool {
    proc_ref(ctx.global, pid).is_some_and(|cell| {
        let p = unsafe { &*cell.0.get() };
        let ls = p.lstate.lock();
        p.owns_sockets.store(true, Ordering::Release);
        !ls.dead
    })
}

fn peer_closed(ctx: &ProcCtx, idx: usize) {
    let close = SOCKETS
        .lock()
        .unwrap()
        .get(idx)
        .is_some_and(|e| e.exit_on_close);
    if close {
        close_socket(ctx, idx);
    }
}

fn close_socket(ctx: &ProcCtx, idx: usize) {
    // The drop of the source closes the fd. epoll deregisters it on close.
    let entry = SOCKETS.lock().unwrap().remove(idx);
    if let Some(mut entry) = entry {
        entry.wake_waiters(idx, true);
        entry.wake_waiters(idx, false);
        Notifier::new(ctx.global).wake_all();
    }
}

pub(crate) fn socket_owner_died(ctx: &ProcCtx, pid: usize) {
    let used: Vec<(usize, bool)> = {
        let tab = SOCKETS.lock().unwrap();
        let used = tab
            .iter()
            .filter(|(_, e)| e.owner == pid || e.writer == Some(pid));
        used.map(|(idx, e)| (idx, e.owner == pid)).collect()
    };
    for (idx, owned) in used {
        if owned {
            close_socket(ctx, idx);
        } else {
            end_write(ctx, idx, pid);
        }
    }
}

/// A sender that never stops must not hold the scheduler.
const PUMP_READS: usize = 16;

pub(crate) fn active_pump(ctx: &mut ProcCtx, idx: usize) {
    use std::io::Read;
    enum Ev {
        Data(Vec<u8>, bool),
        Closed,
    }
    for round in 0.. {
        let (ev, owner) = {
            let mut tab = SOCKETS.lock().unwrap();
            let Some(entry) = tab.get_mut(idx) else {
                return;
            };
            if round == 0 && entry.pumping {
                return; // The other pump reads until the socket blocks.
            }
            entry.pumping = false;
            if entry.active == ActiveMode::Passive {
                return;
            }
            if round == PUMP_READS {
                IO_ACTIVE.push(idx);
                wake_sched(ctx.global, ctx.sched_id);
                return;
            }
            let SockSource::Stream(s) = &mut entry.source else {
                return;
            };
            let read = if entry.rbuf.is_empty() {
                with_recv_scratch(|chunk| s.read(chunk).map(|k| chunk[..k].to_vec())).inspect(
                    |data| {
                        entry.recv_oct += data.len() as u64;
                        INPUT_BYTES.fetch_add(data.len() as u64, Ordering::Relaxed);
                    },
                )
            } else {
                Ok(std::mem::take(&mut entry.rbuf))
            };
            let ev = match read {
                Ok(data) if !data.is_empty() => {
                    if entry.active == ActiveMode::Once {
                        entry.active = ActiveMode::Passive;
                    }
                    Ev::Data(data, entry.binary)
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                    entry.pumping = true;
                    continue;
                }
                Ok(_) | Err(_) => {
                    entry.active = ActiveMode::Passive;
                    Ev::Closed
                }
            };
            entry.pumping = true;
            (ev, entry.owner)
        };
        let handle = shared_sock_handle(ctx, idx);
        let msg = match ev {
            Ev::Data(bytes, binary) => {
                let payload = if binary {
                    shared_bin(ctx, &bytes)
                } else {
                    shared_byte_list(ctx, &bytes)
                };
                let tag = Promoted::immediate(atom_intern(b"tcp"));
                shared_tuple(ctx, &[tag, handle, payload])
            }
            Ev::Closed => {
                peer_closed(ctx, idx);
                let tag = Promoted::immediate(atom_intern(b"tcp_closed"));
                shared_tuple(ctx, &[tag, handle])
            }
        };
        push_and_wake(ctx, owner, msg);
    }
}
