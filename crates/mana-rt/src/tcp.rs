use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd, RawFd};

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

enum Host {
    Address(IpAddr),
    Name(String),
}

fn host_of(t: u64) -> Option<Host> {
    if let Some(ip) = ip_of(t) {
        return Some(Host::Address(ip));
    }
    let mut bytes = Vec::new();
    if t & TAG_MASK == TAG_ATOM {
        bytes.extend_from_slice(atom_bytes(t));
    } else if t & TAG_MASK != TAG_CONS || chardata_flatten(t, &mut bytes).is_err() {
        return None;
    }
    String::from_utf8(bytes).ok().map(Host::Name)
}

/// The addresses of a host, or the reason of the error.
fn addresses(
    ctx: &mut ProcCtx,
    host: Host,
    family: Option<Family>,
    deadline: Option<Instant>,
) -> Result<Vec<IpAddr>, &'static [u8]> {
    let fits = |ip: IpAddr| family.is_none_or(|f| f == Family::of(ip));
    let name = match host {
        Host::Address(ip) if fits(ip) => return Ok(vec![ip]),
        Host::Address(_) => return Err(b"eafnosupport"),
        Host::Name(name) => name,
    };
    if name == "localhost" {
        return Ok(vec![match family {
            Some(Family::V6) => Ipv6Addr::LOCALHOST.into(),
            _ => Ipv4Addr::LOCALHOST.into(),
        }]);
    }
    match name.parse() {
        Ok(ip) if fits(ip) => Ok(vec![ip]),
        Ok(_) => Err(b"nxdomain"),
        Err(_) => resolve(ctx, name, family.unwrap_or(Family::V4), deadline),
    }
}

/// The addresses of a host name. The lookup blocks, so it has its own thread.
fn resolve(
    ctx: &mut ProcCtx,
    name: String,
    family: Family,
    deadline: Option<Instant>,
) -> Result<Vec<IpAddr>, &'static [u8]> {
    use std::net::ToSocketAddrs;
    let found = std::sync::Arc::new(std::sync::OnceLock::new());
    let (pid, notifier) = (ctx.current, Notifier::new(ctx.global));
    let answer = found.clone();
    let lookup = move || {
        let wanted = |ip: &IpAddr| Family::of(*ip) == family;
        let addresses: Vec<_> = (name.as_str(), 0)
            .to_socket_addrs()
            .map(|a| a.map(|a| a.ip()).filter(wanted).collect())
            .unwrap_or_default();
        let _ = answer.set(addresses);
        IO_WAKES.push(pid);
        notifier.wake_all();
    };
    std::thread::Builder::new()
        .name("mana-resolver".into())
        .spawn(lookup)
        .map_err(|_| b"system_limit".as_slice())?;
    while found.get().is_none() {
        if deadline.is_some_and(|dl| Instant::now() >= dl) {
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

fn check(status: i32) -> Result<i32, std::io::Error> {
    match status {
        -1 => Err(std::io::Error::last_os_error()),
        status => Ok(status),
    }
}

/// Takes a new socket and makes it nonblocking.
unsafe fn own_socket(fd: RawFd) -> Result<OwnedFd, std::io::Error> {
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    unsafe {
        check(libc::fcntl(fd.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC))?;
        check(libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK))?;
    }
    #[cfg(target_vendor = "apple")]
    unsafe {
        let on: i32 = 1;
        // It fails for an accepted socket whose peer is gone. Such a socket has
        // the option from the listener.
        libc::setsockopt(
            fd.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_NOSIGPIPE,
            (&raw const on).cast(),
            size_of_val(&on) as libc::socklen_t,
        );
    }
    Ok(fd)
}

/// A nonblocking socket with the options and the local address of `open`.
fn open_socket(
    family: Family,
    open: &OpenOpts,
) -> Result<(OwnedFd, SockOpts, Applied), std::io::Error> {
    let (domain, any) = match family {
        Family::V4 => (libc::AF_INET, Some(Ipv4Addr::UNSPECIFIED.into())),
        Family::V6 => (libc::AF_INET6, Some(Ipv6Addr::UNSPECIFIED.into())),
        Family::Local => (libc::AF_UNIX, None),
    };
    let fd = unsafe { own_socket(check(libc::socket(domain, libc::SOCK_STREAM, 0))?)? };
    let mut opts = SockOpts::default();
    let applied = opts
        .apply(fd.as_raw_fd(), &open.opts)
        .map_err(|()| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let local = match &open.addr {
        Some(LocalAddr::Path(path)) => Some(EndPoint::Local(path.clone())),
        Some(LocalAddr::Ip(ip)) => Some(EndPoint::Inet((*ip, open.port).into())),
        None => any
            .filter(|_| open.port != 0)
            .map(|ip: IpAddr| EndPoint::Inet((ip, open.port).into())),
    };
    if let Some(local) = local {
        local.with_raw(|addr, len| unsafe { libc::bind(fd.as_raw_fd(), addr, len) })?;
    }
    Ok((fd, opts, applied))
}

/// The stream, and whether it is connected.
fn start_connect(
    fd: OwnedFd,
    addr: &EndPoint,
) -> Result<(mio::net::TcpStream, bool), std::io::Error> {
    let status = addr.with_raw(|addr, len| unsafe { libc::connect(fd.as_raw_fd(), addr, len) });
    let connected = status.is_ok();
    match status {
        Err(e) if e.raw_os_error() != Some(libc::EINPROGRESS) => return Err(e),
        _ => {}
    }
    let stream = unsafe { mio::net::TcpStream::from_raw_fd(fd.into_raw_fd()) };
    Ok((stream, connected))
}

fn start_listen(open: &OpenOpts) -> Result<(mio::net::TcpListener, SockOpts), std::io::Error> {
    let (fd, opts, _) = open_socket(open.family.unwrap_or(Family::V4), open)?;
    check(unsafe { libc::listen(fd.as_raw_fd(), open.backlog) })?;
    let listener = unsafe { mio::net::TcpListener::from_raw_fd(fd.into_raw_fd()) };
    Ok((listener, opts))
}

/// The `accept` of mio rejects the address of a local socket.
fn accept_stream(listener: RawFd) -> Result<mio::net::TcpStream, std::io::Error> {
    let none = std::ptr::null_mut();
    let fd = unsafe { own_socket(check(libc::accept(listener, none, none.cast()))?)? };
    inherit_kernel_opts(listener, fd.as_raw_fd());
    Ok(unsafe { mio::net::TcpStream::from_raw_fd(fd.into_raw_fd()) })
}

fn port_of(t: u64) -> Option<u16> {
    let small = t & TAG_MASK == TAG_SMALL;
    small.then(|| u16::try_from(t as i64 >> 3).ok()).flatten()
}

fn exit_badarg(ctx: &mut ProcCtx) -> u64 {
    ctx.exc_class = atom_intern(b"exit");
    ctx.exc_reason = known().badarg;
    EXC_SENTINEL
}

/// What the call of a function of the internet modules without a clause for its
/// arguments becomes in `gen_tcp:connect/3`.
fn exit_function_clause(ctx: &mut ProcCtx) -> u64 {
    let reason = [atom_intern(b"function_clause"), NIL].map(Promoted::immediate);
    ctx.exc_class = atom_intern(b"exit");
    ctx.exc_reason = shared_tuple(ctx, &reason).term();
    EXC_SENTINEL
}

fn raise_function_clause(ctx: &mut ProcCtx) -> u64 {
    raise_atom(ctx, b"function_clause")
}

fn sock_err(ctx: &mut ProcCtx, reason: &[u8]) -> u64 {
    pair_term(ctx, b"error", atom_intern(reason))
}

/// The result of `connect` and `listen` for a list with a bad option.
fn bad_open_option(ctx: &mut ProcCtx, e: OptError) -> u64 {
    match e {
        OptError::Invalid => exit_badarg(ctx),
        OptError::Unsupported(option) => raise_unsupported_option(ctx, option),
    }
}

/// The result of `setopts` and `getopts` for a list with a bad option.
fn bad_option(ctx: &mut ProcCtx, e: OptError) -> u64 {
    match e {
        OptError::Invalid => pair_term(ctx, b"error", atom_intern(b"einval")),
        OptError::Unsupported(option) => raise_unsupported_option(ctx, option),
    }
}

pub(crate) fn timeout_deadline(t: u64) -> Result<Option<Instant>, ()> {
    if t & TAG_MASK == TAG_ATOM && atom_bytes(t) == b"infinity" {
        return Ok(None);
    }
    if t & TAG_MASK == TAG_SMALL && (t as i64 >> 3) >= 0 {
        let ms = (t as i64 >> 3) as u64;
        return Ok(Some(Instant::now() + std::time::Duration::from_millis(ms)));
    }
    Err(())
}

pub(crate) fn closed_err(ctx: &mut ProcCtx) -> u64 {
    pair_term(ctx, b"error", atom_intern(b"closed"))
}

/// Parks until the socket is ready. The caller then retries its syscall, or
/// sees the close. Returns false on timeout.
pub(crate) fn park_on_socket(ctx: &mut ProcCtx, armed: Armed, deadline: Option<Instant>) -> bool {
    let (idx, pid, want_read) = armed.parts();
    ensure_reactor(Notifier::new(ctx.global));
    reactor_wake();
    let expired = || deadline.is_some_and(|dl| Instant::now() >= dl);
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
        let mut tab = SOCKETS.lock();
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
    let mut tab = SOCKETS.lock();
    if let Some(entry) = tab.get_mut(idx) {
        entry.waiters(want_read).retain(|&w| w != pid);
    }
}

/// Waits until no other process sends on the socket. `Err` holds the result of
/// the BIF. Call `end_write` after the last `send_all`.
fn begin_write(ctx: &mut ProcCtx, idx: usize) -> Result<(), u64> {
    // `process_death` ends the write of a killed process.
    cur_proc(ctx).owns_sockets.store(true, Ordering::Release);
    let deadline = send_deadline(idx);
    loop {
        let armed = {
            let mut tab = SOCKETS.lock();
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
        if !park_on_socket(ctx, armed, deadline) {
            return Err(send_timed_out(ctx, idx));
        }
    }
}

fn send_deadline(idx: usize) -> Option<Instant> {
    let tab = SOCKETS.lock();
    let timeout = tab.get(idx)?.opts.send_timeout?;
    Some(Instant::now() + timeout)
}

fn send_timed_out(ctx: &mut ProcCtx, idx: usize) -> u64 {
    let mut remove = false;
    let mut woke = false;
    if let Some(entry) = SOCKETS.lock().get_mut(idx) {
        if entry.opts.send_timeout_close {
            remove = entry.opts.active != ActiveMode::Passive;
            woke = !remove && entry.disconnect();
        }
    }
    if remove {
        close_socket(ctx, idx);
    }
    if woke {
        Notifier::new(ctx.global).wake_all();
    }
    pair_term(ctx, b"error", atom_intern(b"timeout"))
}

/// The reason of a failed read or write. BEAM hides a reset of the peer unless
/// the program asks for it with `show_econnreset`.
fn socket_error(e: &std::io::Error, show_econnreset: bool) -> u64 {
    match e.raw_os_error() {
        Some(libc::EPIPE) => atom_intern(b"closed"),
        Some(libc::ECONNRESET) if !show_econnreset => atom_intern(b"closed"),
        _ => posix_atom(e),
    }
}

fn end_write(ctx: &ProcCtx, idx: usize, pid: usize) {
    let woke = {
        let mut tab = SOCKETS.lock();
        match tab.get_mut(idx) {
            Some(entry) if entry.writer == Some(pid) => {
                entry.writer = None;
                entry.write_waiters.retain(|&w| w != pid);
                entry.wake_waiters(false)
            }
            _ => false,
        }
    };
    if woke {
        Notifier::new(ctx.global).wake_all();
    }
}

/// Sends all of `data`. `Err` holds the result of the BIF. After a timeout or
/// the death of the process, the reactor sends the rest, so that the peer never
/// gets a part of a message.
fn send_all(ctx: &mut ProcCtx, idx: usize, data: &[u8]) -> Result<(), u64> {
    let deadline = send_deadline(idx);
    let mut unsent = Some(data);
    loop {
        let armed = {
            let mut tab = SOCKETS.lock();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return Err(closed_err(ctx));
            };
            if !matches!(entry.source, SockSource::Stream(_)) {
                entry.write_waiters.retain(|&w| w != ctx.current);
                let reason = entry.send_reason.take();
                drop(tab);
                let reason = reason.unwrap_or_else(|| atom_intern(b"enotconn"));
                return Err(pair_term(ctx, b"error", reason));
            }
            if let (Some(data), None) = (unsent.take(), &entry.send_error) {
                entry.send(idx, data);
            }
            if let Some(e) = entry.send_error.take() {
                entry.write_waiters.retain(|&w| w != ctx.current);
                let mut reason = match e.raw_os_error() {
                    // Some systems give EPIPE after a reset.
                    Some(libc::EPIPE) if !entry.write_shut && entry.opts.show_econnreset => {
                        atom_intern(b"econnreset")
                    }
                    _ => socket_error(&e, entry.opts.show_econnreset),
                };
                entry.recv_reason = Some(reason);
                let active = entry.opts.active != ActiveMode::Passive;
                let removes = active && entry.opts.exit_on_close;
                let woke = entry.disconnect();
                drop(tab);
                if woke {
                    Notifier::new(ctx.global).wake_all();
                }
                if active {
                    tell_closed(ctx, idx);
                }
                if removes {
                    reason = atom_intern(b"closed");
                }
                return Err(pair_term(ctx, b"error", reason));
            }
            if entry.output.is_empty() {
                entry.write_waiters.retain(|&w| w != ctx.current);
                return Ok(());
            }
            entry.arm(idx, ctx.current, false)
        };
        if !park_on_socket(ctx, armed, deadline) {
            return Err(send_timed_out(ctx, idx));
        }
    }
}

fn count_sent(idx: usize, len: usize) {
    if let Some(entry) = SOCKETS.lock().get_mut(idx) {
        if matches!(entry.source, SockSource::Stream(_)) {
            entry.sent.add(len);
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
    if let Ok(sent) = sent {
        count_sent(sidx, sent as usize);
    }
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

fn connect_host(
    ctx: &mut ProcCtx,
    host: Host,
    port: u16,
    open: &OpenOpts,
    deadline: Option<Instant>,
) -> u64 {
    let addresses = match addresses(ctx, host, open.family, deadline) {
        Ok(addresses) => addresses,
        Err(reason) => return sock_err(ctx, reason),
    };
    let mut failure = NIL;
    for ip in addresses {
        match connect_to(ctx, &EndPoint::Inet((ip, port).into()), open, deadline) {
            Ok(connected) => return connected,
            Err(error) => failure = error,
        }
    }
    failure
}

/// Returns `{ok, Socket}` or an `{error, Reason}`.
fn connect_to(
    ctx: &mut ProcCtx,
    addr: &EndPoint,
    open: &OpenOpts,
    deadline: Option<Instant>,
) -> Result<u64, u64> {
    let family = match addr {
        EndPoint::Inet(addr) => Family::of(addr.ip()),
        EndPoint::Local(_) => Family::Local,
    };
    let opened = open_socket(family, open)
        .and_then(|(fd, opts, applied)| Ok((start_connect(fd, addr)?, opts, applied)));
    let ((stream, connected), mut opts, applied) = match opened {
        Ok(opened) => opened,
        Err(e) => return Err(err_tuple(ctx, &e)),
    };
    // Passive until the connect completes. The active pump reads the
    // socket, and that read consumes SO_ERROR.
    let active = std::mem::replace(&mut opts.active, ActiveMode::Passive);
    let idx = insert_socket(ctx, SockSource::Stream(stream), opts);
    loop {
        let armed = {
            let mut tab = SOCKETS.lock();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return Err(closed_err(ctx));
            };
            let SockSource::Stream(s) = &mut entry.source else {
                drop(tab);
                return Err(closed_err(ctx));
            };
            let state = match connected {
                true => Ok(()),
                false => EndPoint::of_peer(s.as_raw_fd()).map(drop),
            };
            match state {
                Ok(()) => {
                    entry.opts.active = active;
                    entry.write_waiters.clear();
                    drop(tab);
                    ensure_registered_active(ctx, idx);
                    if active != ActiveMode::Passive {
                        IO_ACTIVE.push(idx);
                    }
                    if applied.used_up {
                        send_passive(ctx, ctx.current, idx);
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
            let mut tab = SOCKETS.lock();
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
            let path = local_path(a);
            let host = host_of(a);
            if path.is_none() && host.is_none() {
                return exit_badarg(ctx);
            }
            let Some(port) = port_of(b) else {
                return exit_badarg(ctx);
            };
            let open = match parse_open_opts(c, false) {
                Ok(open) => open,
                Err(e) => return bad_open_option(ctx, e),
            };
            let Ok(deadline) = timeout_deadline(d) else {
                return raise_badarg(ctx);
            };
            let path = match (path, host) {
                (Some(path), _) if port == 0 => path.unwrap_or_default(),
                (None, Some(host)) if open.family != Some(Family::Local) => {
                    return connect_host(ctx, host, port, &open, deadline);
                }
                _ => return exit_function_clause(ctx),
            };
            let addr = EndPoint::Local(path);
            let internet = !matches!(open.family, None | Some(Family::Local));
            if internet || addr.with_raw(|_, _| 0).is_err() {
                return exit_badarg(ctx);
            }
            connect_to(ctx, &addr, &open, deadline).unwrap_or_else(|error| error)
        }
        T_LISTEN => {
            let Some(port) = port_of(a) else {
                return exit_badarg(ctx);
            };
            let mut open = match parse_open_opts(b, true) {
                Ok(open) => open,
                Err(e) => return bad_open_option(ctx, e),
            };
            if port != 0 {
                if open.family == Some(Family::Local) {
                    return raise_function_clause(ctx);
                }
                open.port = port;
            }
            match start_listen(&open) {
                Ok((listener, opts)) => {
                    let idx = insert_socket(ctx, SockSource::Listener(listener), opts);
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
                    let mut tab = SOCKETS.lock();
                    let Some(entry) = tab.get_mut(idx) else {
                        drop(tab);
                        return closed_err(ctx);
                    };
                    let opts = entry.opts.clone();
                    let SockSource::Listener(l) = &entry.source else {
                        drop(tab);
                        return sock_err(ctx, b"einval");
                    };
                    match accept_stream(l.as_raw_fd()) {
                        Ok(stream) => {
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
            if !SOCKETS.lock().contains(idx) {
                return closed_err(ctx);
            }
            if b & TAG_MASK != TAG_SMALL || (b as i64 >> 3) < 0 {
                return raise_function_clause(ctx);
            }
            let want = (b as i64 >> 3) as usize;
            let Ok(deadline) = timeout_deadline(c) else {
                return raise_function_clause(ctx);
            };
            let me = ctx.current;
            // `process_death` ends the read of a killed process.
            cur_proc(ctx).owns_sockets.store(true, Ordering::Release);
            loop {
                enum Step {
                    Done(Vec<u8>, Form),
                    Park(Armed),
                    Retry,
                    Err(u64),
                }
                let step = {
                    let mut tab = lock_settled(idx);
                    let Some(entry) = tab.get_mut(idx) else {
                        drop(tab);
                        return closed_err(ctx);
                    };
                    if let Some(reason) = recv_refusal(entry, me, want) {
                        entry.end_read(me);
                        drop(tab);
                        return pair_term(ctx, b"error", reason);
                    }
                    let form = Form::of(&entry.opts);
                    let limit = entry.opts.read_limit();
                    // The number of bytes to return, if the buffer has them.
                    let ready = |len: usize| match want {
                        0 if len > 0 => Some(len.min(limit)),
                        0 => None,
                        _ => (len >= want).then_some(want),
                    };
                    let take = |rbuf: &mut Vec<u8>, n: usize| {
                        let rest = rbuf.split_off(n);
                        std::mem::replace(rbuf, rest)
                    };
                    let step = if let Some(n) = ready(entry.rbuf.len()) {
                        Step::Done(take(&mut entry.rbuf, n), form)
                    } else {
                        let SockSource::Stream(s) = &mut entry.source else {
                            unreachable!("recv_refusal checks it");
                        };
                        match with_recv_scratch(|chunk| {
                            s.read(chunk).inspect(|&k| {
                                INPUT_BYTES.fetch_add(k as u64, Ordering::Relaxed);
                                entry.rbuf.extend_from_slice(&chunk[..k]);
                            })
                        }) {
                            Ok(0) => Step::Err(atom_intern(b"closed")),
                            Ok(_) => match ready(entry.rbuf.len()) {
                                Some(n) => Step::Done(take(&mut entry.rbuf, n), form),
                                // Readiness is edge-triggered: only
                                // WouldBlock promises another edge.
                                None => Step::Retry,
                            },
                            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                Step::Park(entry.arm(idx, ctx.current, true))
                            }
                            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => Step::Retry,
                            Err(e) => Step::Err(socket_error(&e, entry.opts.show_econnreset)),
                        }
                    };
                    match &step {
                        Step::Park(_) => entry.reader = Some(me),
                        Step::Retry => {}
                        Step::Done(data, _) => {
                            entry.received.add(data.len());
                            entry.end_read(me);
                        }
                        Step::Err(reason) => {
                            entry.end_read(me);
                            entry.rbuf.clear();
                            if *reason == atom_intern(b"closed") {
                                entry.send_reason = Some(*reason);
                            }
                            if entry.opts.exit_on_close && entry.disconnect() {
                                Notifier::new(ctx.global).wake_all();
                            }
                        }
                    }
                    step
                };
                match step {
                    Step::Done(data, form) => {
                        let term = match form {
                            Form::Binary => bytes_to_new_bin(ctx, &data),
                            Form::List => bytes_to_byte_list(ctx, &data),
                            Form::Header(_) => form.shared(ctx, &data).term(),
                        };
                        return pair_term(ctx, b"ok", term);
                    }
                    Step::Err(reason) => return pair_term(ctx, b"error", reason),
                    Step::Retry => {}
                    Step::Park(armed) => {
                        if !park_on_socket(ctx, armed, deadline) {
                            if let Some(entry) = SOCKETS.lock().get_mut(idx) {
                                entry.end_read(me);
                            }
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
            if !SOCKETS.lock().contains(idx) {
                return closed_err(ctx);
            }
            let mut data = Vec::new();
            // The BIF that writes to a port also takes one byte.
            match small_int(b).map(u8::try_from) {
                Some(Ok(byte)) => data.push(byte),
                None if iolist_flatten(b, &mut data).is_ok() => {}
                _ => return sock_err(ctx, b"einval"),
            }
            if let Err(r) = begin_write(ctx, idx) {
                return r;
            }
            count_sent(idx, data.len());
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
            close_and_flush(ctx, idx);
            atom_intern(b"ok")
        }
        T_SHUTDOWN => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let how = match (b & TAG_MASK == TAG_ATOM).then(|| atom_bytes(b)) {
                Some(b"read") => Some(std::net::Shutdown::Read),
                Some(b"write") => Some(std::net::Shutdown::Write),
                Some(b"read_write") => Some(std::net::Shutdown::Both),
                _ => None,
            };
            let mut tab = SOCKETS.lock();
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return closed_err(ctx);
            };
            let res = match (how, &mut entry.source) {
                (None, _) => {
                    drop(tab);
                    return raise_function_clause(ctx);
                }
                (Some(how), SockSource::Stream(s)) => {
                    let done = s.shutdown(how);
                    entry.write_shut |= done.is_ok() && how != std::net::Shutdown::Read;
                    done
                }
                _ => Err(std::io::Error::from_raw_os_error(libc::ENOTCONN)),
            };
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
            let Some(items) = list_elems(b) else {
                return raise_badarg(ctx);
            };
            let closed_or_bad = OptError::Invalid;
            let mut tab = lock_settled(idx);
            let Some(entry) = tab.get_mut(idx) else {
                drop(tab);
                return bad_option(ctx, closed_or_bad);
            };
            let applied = parse_opts(&items).and_then(|opts| {
                let fd = entry.source.fd();
                entry.opts.apply(fd, &opts).map_err(|()| closed_or_bad)
            });
            let owner = entry.owner;
            let always = entry.opts.active == ActiveMode::Always
                && matches!(entry.source, SockSource::Stream(_));
            // Under the lock: a process that finds the socket passive also finds the
            // message.
            let told = match &applied {
                Ok(applied) if applied.used_up => {
                    let message = passive_message(ctx, idx);
                    push_all(ctx, owner, &[message])
                }
                _ => None,
            };
            drop(tab);
            let applied = match applied {
                Ok(applied) => applied,
                Err(e) => return bad_option(ctx, e),
            };
            if let Some(process) = told {
                wake(ctx, owner, process);
            }
            if applied.activated {
                start_active(ctx, idx, always);
            }
            atom_intern(b"ok")
        }
        T_CONTROLLING => {
            let (Some(idx), Some(pid)) = (sock_resolve(a), pid_id(b)) else {
                return raise_function_clause(ctx);
            };
            controlling_process(ctx, idx, pid)
        }
        T_PEERNAME | T_SOCKNAME | T_PORT => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let addr = {
                let tab = SOCKETS.lock();
                tab.get(idx).map(|entry| match (&entry.source, op) {
                    (SockSource::Closed, T_PEERNAME) => {
                        Err(std::io::Error::from_raw_os_error(libc::ENOTCONN))
                    }
                    (source, T_PEERNAME) => EndPoint::of_peer(source.fd()),
                    (source, _) => EndPoint::of_socket(source.fd()),
                })
            };
            match addr {
                Some(Ok(addr)) => {
                    let parts = addr.parts(ctx);
                    let result = match op {
                        T_PORT => parts[1],
                        _ => shared_tuple(ctx, &parts),
                    };
                    pair_term(ctx, b"ok", result.term())
                }
                Some(Err(e)) => err_tuple(ctx, &e),
                None => sock_err(ctx, b"einval"),
            }
        }
        T_GETSTAT => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            // `inet:getstat/1` has no list.
            let items = match b {
                0 => Some(STATS.iter().map(|name| atom_intern(name)).collect()),
                items => list_elems(items),
            };
            let Some(items) = items else {
                return raise_function_clause(ctx);
            };
            let stats: Option<Vec<Promoted>> = {
                let tab = lock_settled(idx);
                tab.get(idx).and_then(|entry| {
                    let pair = |&item: &u64| {
                        let value = Promoted::immediate(small_term(entry.stat(item)?));
                        Some(shared_tuple(ctx, &[Promoted::immediate(item), value]))
                    };
                    items.iter().map(pair).collect()
                })
            };
            match stats {
                Some(stats) => {
                    let list = shared_list(ctx, &stats);
                    pair_term(ctx, b"ok", list.term())
                }
                None => sock_err(ctx, b"einval"),
            }
        }
        T_GETOPTS => {
            let Some(idx) = sock_resolve(a) else {
                return raise_badarg(ctx);
            };
            let Some(items) = list_elems(b) else {
                return raise_badarg(ctx);
            };
            let answers = {
                let tab = lock_settled(idx);
                match tab.get(idx) {
                    Some(entry) => entry.opts.answers(ctx, entry.source.fd(), &items),
                    None => Err(OptError::Invalid),
                }
            };
            match answers {
                Ok(list) => pair_term(ctx, b"ok", list.term()),
                Err(e) => bad_option(ctx, e),
            }
        }
        _ => raise_badarg(ctx),
    }
}

/// The items of `inet:getstat/1`, in the order of `inet:stats/0`.
const STATS: [&[u8]; 10] = [
    b"recv_oct",
    b"recv_cnt",
    b"recv_max",
    b"recv_avg",
    b"recv_dvi",
    b"send_oct",
    b"send_cnt",
    b"send_max",
    b"send_avg",
    b"send_pend",
];

impl SockEntry {
    fn stat(&self, item: u64) -> Option<i64> {
        if item & TAG_MASK != TAG_ATOM {
            return None;
        }
        Some(match atom_bytes(item) {
            b"recv_oct" => self.received.octets as i64,
            b"recv_cnt" => self.received.count as i64,
            b"recv_max" => self.received.max as i64,
            b"recv_avg" => self.received.average as i64,
            b"recv_dvi" => self.received.deviation.abs() as i64,
            b"send_oct" => self.sent.octets as i64,
            b"send_cnt" => self.sent.count as i64,
            b"send_max" => self.sent.max as i64,
            b"send_avg" => self.sent.average as i64,
            b"send_pend" => self.output.len() as i64,
            _ => return None,
        })
    }

    fn end_read(&mut self, pid: usize) {
        self.read_waiters.retain(|&w| w != pid);
        if self.reader == Some(pid) {
            self.reader = None;
        }
    }
}

/// `gen_tcp` does not read more at once.
const MAX_RECV: usize = 0x400_0000;

/// The reason that `gen_tcp:recv` of `want` bytes fails before it reads.
fn recv_refusal(entry: &mut SockEntry, pid: usize, want: usize) -> Option<u64> {
    let reason: &[u8] = match entry.source {
        SockSource::Closed => {
            if let Some(reason) = entry.recv_reason.take() {
                entry.send_reason = None;
                return Some(reason);
            }
            b"enotconn"
        }
        SockSource::Listener(_) => b"enotconn",
        SockSource::Stream(_) if entry.reader == Some(pid) => return None,
        _ if entry.opts.active != ActiveMode::Passive => b"einval",
        _ if want > MAX_RECV => b"enomem",
        _ if entry.reader.is_some() => b"ealready",
        _ => return None,
    };
    Some(atom_intern(reason))
}

/// The lock of the sockets, at a moment when no message of this socket is on its way
/// to the owner. A caller that reads or changes the mode under this lock agrees with
/// what is in the mailbox. A pump does not block, so the wait is short.
fn lock_settled(idx: usize) -> parking_lot::MutexGuard<'static, Handles<SockEntry>> {
    loop {
        let tab = SOCKETS.lock();
        if !tab.get(idx).is_some_and(|e| e.pumping) {
            return tab;
        }
        drop(tab);
        std::thread::yield_now();
    }
}

/// Sends the rest of the data and the end of a disconnected socket to its owner. A pump
/// stops after `PUMP_READS`, so one call may not be enough.
fn tell_closed(ctx: &mut ProcCtx, idx: usize) {
    loop {
        active_pump(ctx, idx);
        let tab = lock_settled(idx);
        let waits = |e: &SockEntry| !e.told_closed && e.opts.active != ActiveMode::Passive;
        if !tab.get(idx).is_some_and(waits) {
            return;
        }
    }
}

/// Starts to send messages after the mode of a passive socket has changed.
fn start_active(ctx: &mut ProcCtx, idx: usize, always: bool) {
    ensure_registered_active(ctx, idx);
    // BEAM reads before it returns only for `once` and a count. Mint
    // relies on it to see that the peer has closed the socket.
    if always {
        IO_ACTIVE.push(idx);
        Notifier::new(ctx.global).wake_all();
    } else {
        active_pump(ctx, idx);
        // Another scheduler can be in the pump of this socket.
        drop(lock_settled(idx));
    }
}

/// The steps of `inet:tcp_controlling_process/2`. The socket is passive while the
/// messages move, so that no new one goes in front of them.
fn controlling_process(ctx: &mut ProcCtx, idx: usize, pid: usize) -> u64 {
    let active = {
        let mut tab = SOCKETS.lock();
        let Some(entry) = tab.get_mut(idx) else {
            drop(tab);
            return closed_err(ctx);
        };
        if entry.owner == pid {
            return known().ok;
        }
        if entry.owner != ctx.current {
            drop(tab);
            return sock_err(ctx, b"not_owner");
        }
        std::mem::replace(&mut entry.opts.active, ActiveMode::Passive)
    };
    // A pump that took data before the change still sends it to this process.
    drop(lock_settled(idx));
    let (tcp, tcp_closed) = (atom_intern(b"tcp"), atom_intern(b"tcp_closed"));
    let mut moved = Vec::new();
    let mut closed = false;
    remove_messages(cur_proc(ctx), None, |msg| {
        let ours = match tuple_elems(msg) {
            Some(&[tag, socket, _]) => tag == tcp && sock_resolve(socket) == Some(idx),
            Some(&[tag, socket]) if tag == tcp_closed && sock_resolve(socket) == Some(idx) => {
                closed = true;
                true
            }
            _ => false,
        };
        if ours {
            moved.push(msg);
        }
        ours
    });
    let moved: Vec<Promoted> = moved.into_iter().map(|m| promote_term(ctx, m)).collect();
    push_all_and_wake(ctx, pid, &moved);
    if closed {
        return known().ok;
    }
    // On BEAM too, a failure here loses the messages and leaves the socket passive.
    if !mark_socket_owner(ctx, pid) {
        return sock_err(ctx, b"badarg");
    }
    let always = {
        let mut tab = SOCKETS.lock();
        let Some(entry) = tab.get_mut(idx) else {
            return known().ok;
        };
        entry.owner = pid;
        entry.opts.active = active;
        active == ActiveMode::Always && matches!(entry.source, SockSource::Stream(_))
    };
    if !is_open(ctx.global, pid) {
        close_socket(ctx, idx); // It died before it was the owner.
    } else if active != ActiveMode::Passive {
        start_active(ctx, idx, always);
    }
    known().ok
}

/// How the bytes of a socket look to the program.
#[derive(Clone, Copy)]
enum Form {
    Binary,
    List,
    /// A list of this many bytes with a binary as its tail.
    Header(usize),
}

impl Form {
    fn of(opts: &SockOpts) -> Form {
        match opts.header {
            _ if !opts.binary => Form::List,
            0 => Form::Binary,
            n => Form::Header(n),
        }
    }

    fn shared(self, ctx: &mut ProcCtx, bytes: &[u8]) -> Promoted {
        match self {
            Form::Binary => shared_bin(ctx, bytes),
            Form::Header(n) if n <= bytes.len() => {
                let rest = shared_bin(ctx, &bytes[n..]);
                shared_bytes_onto(ctx, &bytes[..n], rest)
            }
            Form::List | Form::Header(_) => shared_byte_list(ctx, bytes),
        }
    }
}

/// Tells the owner that the socket sends no more messages.
fn passive_message(ctx: &mut ProcCtx, idx: usize) -> Promoted {
    let tag = Promoted::immediate(atom_intern(b"tcp_passive"));
    let handle = shared_sock_handle(ctx, idx);
    shared_tuple(ctx, &[tag, handle])
}

fn send_passive(ctx: &mut ProcCtx, owner: usize, idx: usize) {
    let msg = passive_message(ctx, idx);
    push_and_wake(ctx, owner, msg);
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
        let mut tab = SOCKETS.lock();
        if let Some(e) = tab.get_mut(idx) {
            if e.opts.active != ActiveMode::Passive && !e.registered {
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

fn insert_socket(ctx: &mut ProcCtx, source: SockSource, opts: SockOpts) -> usize {
    cur_proc(ctx).owns_sockets.store(true, Ordering::Release);
    let entry = SockEntry::new(source, ctx.current, opts);
    SOCKETS.lock().insert(entry)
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

/// `gen_tcp:close/1` also removes the `tcp_closed` message of the socket. No message
/// comes after it.
fn close_and_flush(ctx: &ProcCtx, idx: usize) {
    let entry = lock_settled(idx).remove(idx);
    if let Some(entry) = entry {
        end_socket(ctx, entry);
    }
    remove_messages(cur_proc(ctx), None, |msg| match tuple_elems(msg) {
        Some(&[tag, socket]) => {
            tag == atom_intern(b"tcp_closed") && sock_resolve(socket) == Some(idx)
        }
        _ => false,
    });
}

fn close_socket(ctx: &ProcCtx, idx: usize) {
    let entry = SOCKETS.lock().remove(idx);
    if let Some(entry) = entry {
        end_socket(ctx, entry);
    }
}

/// Wakes the processes that wait for a socket that is no longer in the table. The
/// drop of the source closes the fd. epoll deregisters it on close.
fn end_socket(ctx: &ProcCtx, mut entry: SockEntry) {
    entry.wake_waiters(true);
    entry.wake_waiters(false);
    Notifier::new(ctx.global).wake_all();
}

pub(crate) fn socket_owner_died(ctx: &ProcCtx, pid: usize) {
    let used: Vec<(usize, bool)> = {
        let mut tab = SOCKETS.lock();
        tab.iter_mut().for_each(|(_, e)| e.end_read(pid));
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
    for round in 0.. {
        let (bytes, form, last, owner) = {
            let mut tab = SOCKETS.lock();
            let Some(entry) = tab.get_mut(idx) else {
                return;
            };
            if round == 0 && entry.pumping {
                return; // The other pump reads until the socket blocks.
            }
            entry.pumping = false;
            if entry.opts.active == ActiveMode::Passive {
                return;
            }
            if round == PUMP_READS {
                IO_ACTIVE.push(idx);
                wake_sched(ctx.global, ctx.sched_id);
                return;
            }
            let limit = entry.opts.read_limit();
            let ended = matches!(entry.source, SockSource::Closed);
            if entry.told_closed && (!ended || entry.recv_reason.is_none()) {
                return;
            }
            let read = if let SockSource::Listener(_) = entry.source {
                return;
            } else if ended {
                Ok(Vec::new())
            } else if let (true, SockSource::Stream(s)) = (entry.rbuf.is_empty(), &mut entry.source)
            {
                with_recv_scratch(|chunk| {
                    let size = chunk.len().min(limit);
                    s.read(&mut chunk[..size]).map(|k| chunk[..k].to_vec())
                })
                .inspect(|data| {
                    INPUT_BYTES.fetch_add(data.len() as u64, Ordering::Relaxed);
                })
            } else {
                let rest = entry.rbuf.split_off(limit.min(entry.rbuf.len()));
                Ok(std::mem::replace(&mut entry.rbuf, rest))
            };
            let (bytes, last) = match read {
                Ok(data) if !data.is_empty() => {
                    let (next, last) = match entry.opts.active {
                        ActiveMode::Once => (ActiveMode::Passive, false),
                        ActiveMode::Count(1) => (ActiveMode::Passive, true),
                        ActiveMode::Count(n) => (ActiveMode::Count(n - 1), false),
                        mode => (mode, false),
                    };
                    entry.opts.active = next;
                    entry.received.add(data.len());
                    (data, last)
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {
                    entry.pumping = true;
                    continue;
                }
                read => {
                    let closed = atom_intern(b"closed");
                    let reason = match read {
                        Err(e) => socket_error(&e, entry.opts.show_econnreset),
                        Ok(_) => entry.recv_reason.take().unwrap_or(closed),
                    };
                    if !ended && reason == closed {
                        entry.send_reason = Some(closed);
                    }
                    let first = !std::mem::replace(&mut entry.told_closed, true);
                    let (owner, remove) = (entry.owner, entry.opts.exit_on_close);
                    let handle = shared_sock_handle(ctx, idx);
                    let mut messages = Vec::new();
                    if reason != closed {
                        let error = [atom_intern(b"tcp_error"), reason].map(Promoted::immediate);
                        messages.push(shared_tuple(ctx, &[error[0], handle, error[1]]));
                    }
                    if first {
                        let tag = Promoted::immediate(atom_intern(b"tcp_closed"));
                        messages.push(shared_tuple(ctx, &[tag, handle]));
                    }
                    // One step under the lock: a process that finds the socket closed
                    // also finds the message.
                    let process = push_all(ctx, owner, &messages);
                    let removed = if remove { tab.remove(idx) } else { None };
                    drop(tab);
                    if let Some(entry) = removed {
                        end_socket(ctx, entry);
                    }
                    if let Some(process) = process {
                        wake(ctx, owner, process);
                    }
                    return;
                }
            };
            entry.pumping = true;
            (bytes, Form::of(&entry.opts), last, entry.owner)
        };
        let handle = shared_sock_handle(ctx, idx);
        let payload = form.shared(ctx, &bytes);
        let tag = Promoted::immediate(atom_intern(b"tcp"));
        let msg = shared_tuple(ctx, &[tag, handle, payload]);
        push_and_wake(ctx, owner, msg);
        if last {
            send_passive(ctx, owner, idx);
        }
    }
}
