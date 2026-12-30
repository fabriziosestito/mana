//! The options of a socket: the lists of `gen_tcp:connect/3`, `gen_tcp:listen/2`
//! and `inet:setopts/2`, and the answers of `inet:getopts/2`.

use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::os::fd::RawFd;

/// The options that the runtime keeps. The kernel keeps the others.
#[derive(Clone)]
pub(crate) struct SockOpts {
    pub(crate) binary: bool,
    pub(crate) active: ActiveMode,
    /// Close the socket when the peer closes its side.
    pub(crate) exit_on_close: bool,
    /// The number of bytes that come as a list before a binary.
    pub(crate) header: usize,
    pub(crate) show_econnreset: bool,
    pub(crate) send_timeout: Option<Duration>,
    pub(crate) send_timeout_close: bool,
    buffer: usize,
    /// The program chose the size, so it limits a read.
    buffer_set: bool,
    packet_size: i64,
    // A send ends when the kernel has the data. There is no queue for the rest
    // to act on.
    delay_send: bool,
    watermarks: [i64; WATERMARKS.len()],
}

const DEFAULT_BUFFER: usize = 9216;

const WATERMARKS: [&[u8]; 4] = [
    b"high_watermark",
    b"low_watermark",
    b"high_msgq_watermark",
    b"low_msgq_watermark",
];

impl Default for SockOpts {
    fn default() -> SockOpts {
        SockOpts {
            binary: false,
            active: ActiveMode::Always,
            exit_on_close: true,
            header: 0,
            show_econnreset: false,
            send_timeout: None,
            send_timeout_close: false,
            buffer: DEFAULT_BUFFER,
            buffer_set: false,
            packet_size: 0,
            delay_send: false,
            watermarks: [8192, 4096, 8192, 4096],
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Bool,
    Int,
    Linger,
}

impl Kind {
    fn size(self) -> usize {
        match self {
            Kind::Bool | Kind::Int => size_of::<i32>(),
            Kind::Linger => size_of::<libc::linger>(),
        }
    }
}

/// An option that the kernel keeps.
pub(crate) struct KernelOpt {
    name: &'static [u8],
    kind: Kind,
    /// The level and the number. None if the system does not have the option:
    /// BEAM then ignores a new value and answers with the default.
    id: Option<(i32, i32)>,
    /// A failure of the kernel is the `einval` of the program.
    strict: bool,
}

const fn kernel(name: &'static [u8], kind: Kind, level: i32, opt: i32) -> KernelOpt {
    KernelOpt {
        name,
        kind,
        id: Some((level, opt)),
        strict: false,
    }
}

const fn strict(opt: KernelOpt) -> KernelOpt {
    KernelOpt {
        strict: true,
        ..opt
    }
}

#[cfg(target_os = "linux")]
const PRIORITY: Option<(i32, i32)> = Some((libc::SOL_SOCKET, libc::SO_PRIORITY));
#[cfg(not(target_os = "linux"))]
const PRIORITY: Option<(i32, i32)> = None;

#[cfg(target_os = "linux")]
const REUSEPORT_LB: Option<(i32, i32)> = Some((libc::SOL_SOCKET, libc::SO_REUSEPORT));
#[cfg(not(target_os = "linux"))]
const REUSEPORT_LB: Option<(i32, i32)> = None;

const NODELAY: KernelOpt = kernel(b"nodelay", Kind::Bool, libc::IPPROTO_TCP, libc::TCP_NODELAY);
const KEEPALIVE: KernelOpt = kernel(
    b"keepalive",
    Kind::Bool,
    libc::SOL_SOCKET,
    libc::SO_KEEPALIVE,
);
const RECBUF: KernelOpt = kernel(b"recbuf", Kind::Int, libc::SOL_SOCKET, libc::SO_RCVBUF);
const TOS: KernelOpt = strict(kernel(b"tos", Kind::Int, libc::IPPROTO_IP, libc::IP_TOS));

const LINGER: KernelOpt = kernel(b"linger", Kind::Linger, libc::SOL_SOCKET, libc::SO_LINGER);

static KERNEL_OPTS: &[KernelOpt] = &[
    NODELAY,
    KEEPALIVE,
    RECBUF,
    TOS,
    kernel(b"sndbuf", Kind::Int, libc::SOL_SOCKET, libc::SO_SNDBUF),
    LINGER,
    kernel(
        b"reuseaddr",
        Kind::Bool,
        libc::SOL_SOCKET,
        libc::SO_REUSEADDR,
    ),
    kernel(
        b"reuseport",
        Kind::Bool,
        libc::SOL_SOCKET,
        libc::SO_REUSEPORT,
    ),
    KernelOpt {
        name: b"reuseport_lb",
        kind: Kind::Bool,
        id: REUSEPORT_LB,
        strict: false,
    },
    kernel(
        b"dontroute",
        Kind::Bool,
        libc::SOL_SOCKET,
        libc::SO_DONTROUTE,
    ),
    KernelOpt {
        name: b"priority",
        kind: Kind::Int,
        id: PRIORITY,
        strict: true,
    },
    strict(kernel(b"ttl", Kind::Int, libc::IPPROTO_IP, libc::IP_TTL)),
    strict(kernel(
        b"ipv6_v6only",
        Kind::Bool,
        libc::IPPROTO_IPV6,
        libc::IPV6_V6ONLY,
    )),
];

/// Options of BEAM that the runtime does not have. Any other name is `einval`.
const UNSUPPORTED: &[&[u8]] = &[
    b"add_membership",
    b"bind_to_device",
    b"broadcast",
    b"debug",
    b"drop_membership",
    b"exclusiveaddruse",
    b"fd",
    b"keepcnt",
    b"keepidle",
    b"keepintvl",
    b"line_delimiter",
    b"multicast_if",
    b"multicast_loop",
    b"multicast_ttl",
    b"netns",
    b"nopush",
    b"protocol",
    b"read_ahead",
    b"recvtclass",
    b"recvtos",
    b"recvttl",
    b"tclass",
    b"user_timeout",
];

/// TODO(packet): these packet modes.
const PACKETS: &[&[u8]] = &[
    b"asn1",
    b"cdr",
    b"fcgi",
    b"http",
    b"http_bin",
    b"httph",
    b"httph_bin",
    b"line",
    b"mqtt",
    b"ssl_tls",
    b"sunrm",
    b"tpkt",
];

pub(crate) enum OptError {
    Invalid,
    /// The term names the option.
    Unsupported(u64),
}

/// Raises the error of an option that BEAM has and the runtime does not.
pub(crate) fn raise_unsupported_option(ctx: &mut ProcCtx, option: u64) -> u64 {
    raise_pair(ctx, atom_intern(b"unsupported_inet_option"), option)
}

pub(crate) enum NewActive {
    Mode(ActiveMode),
    /// This many more messages.
    More(i64),
}

pub(crate) enum SockOpt {
    Binary(bool),
    Active(NewActive),
    ExitOnClose(bool),
    Header(usize),
    Buffer(i64),
    PacketSize(i64),
    ShowEconnreset(bool),
    SendTimeout(Option<Duration>),
    SendTimeoutClose(bool),
    DelaySend(bool),
    Watermark(usize, i64),
    Kernel(&'static KernelOpt, Vec<u8>),
    Raw(i32, i32, Vec<u8>),
    /// It asks for what the runtime always does.
    Nothing,
}

fn int(t: u64) -> Option<i64> {
    (t & TAG_MASK == TAG_SMALL).then_some(t as i64 >> 3)
}

fn natural(t: u64) -> Option<usize> {
    usize::try_from(int(t)?).ok()
}

fn atom_name(t: u64) -> Option<&'static [u8]> {
    (t & TAG_MASK == TAG_ATOM).then(|| atom_bytes(t))
}

fn c_int(t: u64) -> Option<i32> {
    int(t).map(|v| v as i32)
}

/// The level, the option and the value of `{raw, Level, Option, Value}` or
/// `{raw, {Level, Option, Value}}`.
fn raw_parts(t: u64) -> Option<(i32, i32, u64)> {
    let raw = atom_intern(b"raw");
    let (level, opt, value) = match *tuple_elems(t)? {
        [tag, level, opt, value] if tag == raw => (level, opt, value),
        [tag, parts] if tag == raw => match *tuple_elems(parts)? {
            [level, opt, value] => (level, opt, value),
            _ => return None,
        },
        _ => return None,
    };
    Some((c_int(level)?, c_int(opt)?, value))
}

fn kernel_value(kind: Kind, value: u64) -> Option<Vec<u8>> {
    Some(match kind {
        Kind::Bool => c_bytes(&(as_bool(value)? as i32)),
        Kind::Int => c_bytes(&c_int(value)?),
        Kind::Linger => {
            let &[on, seconds] = tuple_elems(value)? else {
                return None;
            };
            c_bytes(&libc::linger {
                l_onoff: as_bool(on)? as i32,
                l_linger: c_int(seconds)?,
            })
        }
    })
}

fn c_bytes<T>(value: &T) -> Vec<u8> {
    let p = value as *const T as *const u8;
    unsafe { std::slice::from_raw_parts(p, std::mem::size_of::<T>()) }.to_vec()
}

fn parse_opt(t: u64) -> Result<SockOpt, OptError> {
    match atom_name(t) {
        Some(b"binary") => return Ok(SockOpt::Binary(true)),
        Some(b"list") => return Ok(SockOpt::Binary(false)),
        _ => {}
    }
    if let Some((level, opt, value)) = raw_parts(t) {
        let bytes = bin_parts(value).map(|_| unsafe { bin_bytes_unguarded(value) }.to_vec());
        let bytes = bytes.ok_or(OptError::Invalid)?;
        return Ok(SockOpt::Raw(level, opt, bytes));
    }
    let Some((name, value)) = option_pair(t) else {
        return Err(OptError::Invalid);
    };
    if UNSUPPORTED.contains(&name) {
        return Err(OptError::Unsupported(atom_intern(name)));
    }
    parse_pair(name, value)
        .ok_or(OptError::Invalid)?
        .ok_or(OptError::Unsupported(t))
}

/// The outer None is a value or a name that BEAM rejects. The inner one is a
/// value that the runtime does not support.
fn parse_pair(name: &[u8], value: u64) -> Option<Option<SockOpt>> {
    let flag = || as_bool(value);
    Some(Some(match name {
        b"mode" => match atom_name(value)? {
            b"binary" => SockOpt::Binary(true),
            b"list" => SockOpt::Binary(false),
            _ => return None,
        },
        b"active" => SockOpt::Active(match atom_name(value) {
            Some(b"false") => NewActive::Mode(ActiveMode::Passive),
            Some(b"once") => NewActive::Mode(ActiveMode::Once),
            Some(b"true") => NewActive::Mode(ActiveMode::Always),
            Some(_) => return None,
            None => {
                let more = int(value)?;
                NewActive::More(i16::try_from(more).ok()? as i64)
            }
        }),
        b"packet" => match (int(value), atom_name(value)) {
            (Some(0), _) | (_, Some(b"raw")) => SockOpt::Nothing,
            (Some(1 | 2 | 4), _) => return Some(None),
            (_, Some(mode)) if PACKETS.contains(&mode) => return Some(None),
            _ => return None,
        },
        b"deliver" => match atom_name(value)? {
            b"term" => SockOpt::Nothing,
            b"port" => return Some(None),
            _ => return None,
        },
        // Only for UDP.
        b"read_packets" => {
            int(value)?;
            SockOpt::Nothing
        }
        b"exit_on_close" => SockOpt::ExitOnClose(flag()?),
        b"header" => SockOpt::Header(natural(value)?),
        b"buffer" => SockOpt::Buffer(int(value)?),
        b"packet_size" => SockOpt::PacketSize(natural(value)? as i64),
        b"show_econnreset" => SockOpt::ShowEconnreset(flag()?),
        b"send_timeout" => SockOpt::SendTimeout(match atom_name(value) {
            Some(b"infinity") => None,
            _ => Some(Duration::from_millis(natural(value)? as u64)),
        }),
        b"send_timeout_close" => SockOpt::SendTimeoutClose(flag()?),
        b"delay_send" => SockOpt::DelaySend(flag()?),
        _ => {
            if let Some(i) = WATERMARKS.iter().position(|w| *w == name) {
                SockOpt::Watermark(i, int(value)?)
            } else {
                let opt = KERNEL_OPTS.iter().find(|o| o.name == name)?;
                SockOpt::Kernel(opt, kernel_value(opt.kind, value)?)
            }
        }
    }))
}

/// The options of `inet:setopts/2`. The caller checks that it has a list.
pub(crate) fn parse_opts(items: &[u64]) -> Result<Vec<SockOpt>, OptError> {
    items.iter().map(|&t| parse_opt(t)).collect()
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Family {
    V4,
    V6,
    Local,
}

impl Family {
    pub(crate) fn of(ip: IpAddr) -> Family {
        if ip.is_ipv4() {
            Family::V4
        } else {
            Family::V6
        }
    }
}

/// The address in the option `ip` or `ifaddr`.
pub(crate) enum LocalAddr {
    Ip(IpAddr),
    /// The kernel rejects an empty path.
    Path(Vec<u8>),
}

impl LocalAddr {
    fn family(&self) -> Family {
        match self {
            LocalAddr::Ip(ip) => Family::of(*ip),
            LocalAddr::Path(_) => Family::Local,
        }
    }
}

/// The options of `gen_tcp:connect/3` or `gen_tcp:listen/2`.
pub(crate) struct OpenOpts {
    /// None if neither the options nor the address name one.
    pub(crate) family: Option<Family>,
    pub(crate) addr: Option<LocalAddr>,
    pub(crate) port: u16,
    pub(crate) backlog: i32,
    pub(crate) opts: Vec<SockOpt>,
}

pub(crate) fn parse_open_opts(list: u64, listen: bool) -> Result<OpenOpts, OptError> {
    let mut open = OpenOpts {
        family: None,
        addr: None,
        port: 0,
        backlog: 5,
        opts: Vec::new(),
    };
    let mut ip = None;
    for t in list_elems(list).ok_or(OptError::Invalid)? {
        match atom_name(t) {
            Some(b"inet") => open.family = Some(Family::V4),
            Some(b"inet6") => open.family = Some(Family::V6),
            Some(b"local") => open.family = Some(Family::Local),
            _ => match option_pair(t) {
                Some((b"ip" | b"ifaddr", value)) => ip = Some(value),
                Some((b"port", value)) => {
                    let port = int(value).and_then(|p| u16::try_from(p).ok());
                    open.port = port.ok_or(OptError::Invalid)?;
                }
                Some((b"backlog", value)) if listen => {
                    open.backlog = c_int(value).ok_or(OptError::Invalid)?;
                }
                Some((b"tcp_module", value)) => match atom_name(value) {
                    Some(b"inet_tcp") => open.family = Some(Family::V4),
                    Some(b"inet6_tcp") => open.family = Some(Family::V6),
                    Some(b"local_tcp") => open.family = Some(Family::Local),
                    _ => return Err(OptError::Unsupported(t)),
                },
                Some((b"inet_backend", value)) => {
                    if atom_name(value) != Some(b"inet") {
                        return Err(OptError::Unsupported(t));
                    }
                }
                _ => open.opts.push(parse_opt(t)?),
            },
        }
    }
    open.addr = match ip {
        Some(t) => Some(local_addr(t, open.family)?),
        None => None,
    };
    let family = open.addr.as_ref().map(LocalAddr::family);
    let local = |f: Option<Family>| f == Some(Family::Local);
    let mixed = family.is_some() && open.family.is_some() && local(family) != local(open.family);
    open.family = open.family.or(family);
    if mixed || (local(open.family) && open.port != 0) {
        return Err(OptError::Invalid);
    }
    Ok(open)
}

fn local_addr(t: u64, family: Option<Family>) -> Result<LocalAddr, OptError> {
    if let Some(path) = local_path(t) {
        return Ok(LocalAddr::Path(path.unwrap_or_default()));
    }
    let v6 = family == Some(Family::V6);
    let ip = match atom_name(t) {
        Some(b"any") if v6 => Some(Ipv6Addr::UNSPECIFIED.into()),
        Some(b"any") => Some(Ipv4Addr::UNSPECIFIED.into()),
        Some(b"loopback") if v6 => Some(Ipv6Addr::LOCALHOST.into()),
        Some(b"loopback") => Some(Ipv4Addr::LOCALHOST.into()),
        _ => ip_of(t),
    };
    ip.map(LocalAddr::Ip).ok_or(OptError::Invalid)
}

/// The address in a tuple of 4 bytes or of 8 numbers of 16 bits.
pub(crate) fn ip_of(t: u64) -> Option<IpAddr> {
    let elems = tuple_elems(t)?;
    if let Ok(elems) = <&[u64; 4]>::try_from(elems) {
        let mut octets = [0u8; 4];
        for (o, &e) in octets.iter_mut().zip(elems) {
            *o = u8::try_from(int(e)?).ok()?;
        }
        return Some(octets.into());
    }
    let elems = <&[u64; 8]>::try_from(elems).ok()?;
    let mut segments = [0u16; 8];
    for (s, &e) in segments.iter_mut().zip(elems) {
        *s = u16::try_from(int(e)?).ok()?;
    }
    Some(segments.into())
}

fn set_kernel(fd: RawFd, (level, opt): (i32, i32), value: &[u8]) -> bool {
    let len = value.len() as libc::socklen_t;
    unsafe { libc::setsockopt(fd, level, opt, value.as_ptr().cast(), len) == 0 }
}

fn get_kernel(fd: RawFd, (level, opt): (i32, i32), size: usize) -> Option<Vec<u8>> {
    let mut value = vec![0u8; size];
    let mut len = size as libc::socklen_t;
    let p = value.as_mut_ptr().cast();
    let ok = unsafe { libc::getsockopt(fd, level, opt, p, &mut len) == 0 };
    value.truncate(len as usize);
    ok.then_some(value)
}

/// What `SockOpts::apply` leaves to the caller.
#[derive(Default)]
pub(crate) struct Applied {
    /// The socket was passive and is not any more.
    pub(crate) activated: bool,
    /// The count of messages is used up, so the owner gets `tcp_passive`.
    pub(crate) used_up: bool,
}

impl SockOpts {
    /// The options before the one that fails have their new values.
    pub(crate) fn apply(&mut self, fd: RawFd, opts: &[SockOpt]) -> Result<Applied, ()> {
        let was = self.active;
        let mut used_up = false;
        for opt in opts {
            match opt {
                SockOpt::Binary(v) => self.binary = *v,
                SockOpt::Active(NewActive::Mode(mode)) => self.active = *mode,
                SockOpt::Active(NewActive::More(more)) => {
                    let count = match self.active {
                        ActiveMode::Count(n) => n as i64,
                        _ => 0,
                    } + more;
                    if count > i16::MAX as i64 {
                        return Err(());
                    }
                    used_up |= count <= 0;
                    self.active = match u16::try_from(count) {
                        Ok(count) if count > 0 => ActiveMode::Count(count),
                        _ => ActiveMode::Passive,
                    };
                }
                SockOpt::ExitOnClose(v) => self.exit_on_close = *v,
                SockOpt::Header(v) => self.header = *v,
                SockOpt::Buffer(v) => {
                    self.buffer = usize::try_from(*v).unwrap_or(0).max(1);
                    self.buffer_set = true;
                }
                SockOpt::PacketSize(v) => self.packet_size = *v,
                SockOpt::ShowEconnreset(v) => self.show_econnreset = *v,
                SockOpt::SendTimeout(v) => self.send_timeout = *v,
                SockOpt::SendTimeoutClose(v) => self.send_timeout_close = *v,
                SockOpt::DelaySend(v) => self.delay_send = *v,
                SockOpt::Watermark(i, v) => self.watermarks[*i] = *v,
                SockOpt::Kernel(opt, value) => {
                    let done = opt.id.is_none_or(|id| set_kernel(fd, id, value));
                    if !done && opt.strict {
                        return Err(());
                    }
                    if opt.name == RECBUF.name && !self.buffer_set {
                        let size = i32::from_ne_bytes(value[..4].try_into().unwrap());
                        self.buffer = self.buffer.max(size.max(0) as usize);
                    }
                }
                SockOpt::Raw(level, opt, value) => {
                    set_kernel(fd, (*level, *opt), value);
                }
                SockOpt::Nothing => {}
            }
        }
        Ok(Applied {
            activated: was == ActiveMode::Passive && self.active != ActiveMode::Passive,
            used_up,
        })
    }

    /// The most bytes that one message or one `recv(Socket, 0)` has.
    pub(crate) fn read_limit(&self) -> usize {
        if self.buffer_set {
            self.buffer
        } else {
            usize::MAX
        }
    }

    /// The pair for an item of `inet:getopts/2`. None if the kernel does not
    /// answer.
    fn answer(&self, ctx: &mut ProcCtx, fd: RawFd, t: u64) -> Result<Option<Promoted>, OptError> {
        if let Some((level, opt, value)) = raw_parts(t) {
            let size = natural(value).or_else(|| Some(bin_parts(value)?.1));
            let size = size.filter(|&n| n <= 1 << 16).ok_or(OptError::Invalid)?;
            let Some(bytes) = get_kernel(fd, (level, opt), size) else {
                return Ok(None);
            };
            let bytes = shared_bin(ctx, &bytes);
            let small = |v: i32| Promoted::immediate(small_term(v as i64));
            let raw = Promoted::immediate(atom_intern(b"raw"));
            let fields = [raw, small(level), small(opt), bytes];
            return Ok(Some(shared_tuple(ctx, &fields)));
        }
        let name = atom_name(t).ok_or(OptError::Invalid)?;
        let atom = |name: &[u8]| Promoted::immediate(atom_intern(name));
        let small = |v: i64| Promoted::immediate(small_term(v));
        let flag = |v: bool| Promoted::immediate(bool_term(v));
        let value = match name {
            b"mode" if self.binary => atom(b"binary"),
            b"mode" => atom(b"list"),
            b"active" => match self.active {
                ActiveMode::Passive => flag(false),
                ActiveMode::Always => flag(true),
                ActiveMode::Once => atom(b"once"),
                ActiveMode::Count(n) => small(n as i64),
            },
            b"packet" => small(0),
            b"deliver" => atom(b"term"),
            b"exit_on_close" => flag(self.exit_on_close),
            b"header" => small(self.header as i64),
            b"buffer" => small(self.buffer as i64),
            b"packet_size" => small(self.packet_size),
            b"show_econnreset" => flag(self.show_econnreset),
            b"send_timeout" => match self.send_timeout {
                Some(time) => small(time.as_millis() as i64),
                None => atom(b"infinity"),
            },
            b"send_timeout_close" => flag(self.send_timeout_close),
            b"delay_send" => flag(self.delay_send),
            b"read_packets" => return Ok(None),
            _ if UNSUPPORTED.contains(&name) => return Err(OptError::Unsupported(t)),
            _ => {
                if let Some(i) = WATERMARKS.iter().position(|w| *w == name) {
                    small(self.watermarks[i])
                } else {
                    let opt = KERNEL_OPTS.iter().find(|o| o.name == name);
                    let opt = opt.ok_or(OptError::Invalid)?;
                    match kernel_answer(ctx, fd, opt) {
                        Some(value) => value,
                        None => return Ok(None),
                    }
                }
            }
        };
        let name = Promoted::immediate(t);
        Ok(Some(shared_tuple(ctx, &[name, value])))
    }

    /// The list of `inet:getopts/2`.
    pub(crate) fn answers(
        &self,
        ctx: &mut ProcCtx,
        fd: RawFd,
        items: &[u64],
    ) -> Result<Promoted, OptError> {
        let mut pairs = Vec::with_capacity(items.len());
        for &t in items {
            pairs.extend(self.answer(ctx, fd, t)?);
        }
        Ok(shared_list(ctx, &pairs))
    }
}

pub(crate) fn small_term(v: i64) -> u64 {
    ((v << 3) as u64) | TAG_SMALL
}

fn kernel_answer(ctx: &mut ProcCtx, fd: RawFd, opt: &KernelOpt) -> Option<Promoted> {
    let size = opt.kind.size();
    let bytes = match opt.id {
        Some(id) => get_kernel(fd, id, size).filter(|b| b.len() == size)?,
        None => vec![0; size],
    };
    let word = |i: usize| i32::from_ne_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap());
    let flag = |v: i32| Promoted::immediate(bool_term(v != 0));
    let small = |v: i32| Promoted::immediate(small_term(v as i64));
    Some(match opt.kind {
        Kind::Bool => flag(word(0)),
        Kind::Int => small(word(0)),
        Kind::Linger => shared_tuple(ctx, &[flag(word(0)), small(word(1))]),
    })
}

/// Copies what an accepted socket does not get from the listener on every
/// system.
pub(crate) fn inherit_kernel_opts(listener: RawFd, accepted: RawFd) {
    for opt in [NODELAY, KEEPALIVE, TOS, LINGER] {
        let id = opt.id.expect("an option of every system");
        if let Some(value) = get_kernel(listener, id, opt.kind.size()) {
            set_kernel(accepted, id, &value);
        }
    }
}
