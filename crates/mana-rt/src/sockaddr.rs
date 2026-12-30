//! The addresses of the sockets: internet addresses and the paths of local ones.

use super::*;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::RawFd;

/// The address of one end of a socket.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum EndPoint {
    Inet(SocketAddr),
    /// The path of a local socket, or no bytes for a socket without one.
    Local(Vec<u8>),
}

/// The type that `getsockname` and `getpeername` have in common.
type NameOf = unsafe extern "C" fn(i32, *mut libc::sockaddr, *mut libc::socklen_t) -> i32;

const PATH_OFFSET: usize = std::mem::offset_of!(libc::sockaddr_un, sun_path);

impl EndPoint {
    /// Calls `f` with the address in the form of the kernel. `EINVAL` for a path
    /// that does not fit.
    pub(crate) fn with_raw(
        &self,
        f: impl FnOnce(*const libc::sockaddr, libc::socklen_t) -> i32,
    ) -> std::io::Result<()> {
        let status = match self {
            EndPoint::Inet(SocketAddr::V4(a)) => {
                let mut raw: libc::sockaddr_in = unsafe { std::mem::zeroed() };
                raw.sin_family = libc::AF_INET as libc::sa_family_t;
                raw.sin_port = a.port().to_be();
                raw.sin_addr.s_addr = u32::from_ne_bytes(a.ip().octets());
                f(
                    (&raw const raw).cast(),
                    size_of_val(&raw) as libc::socklen_t,
                )
            }
            EndPoint::Inet(SocketAddr::V6(a)) => {
                let mut raw: libc::sockaddr_in6 = unsafe { std::mem::zeroed() };
                raw.sin6_family = libc::AF_INET6 as libc::sa_family_t;
                raw.sin6_port = a.port().to_be();
                raw.sin6_addr.s6_addr = a.ip().octets();
                f(
                    (&raw const raw).cast(),
                    size_of_val(&raw) as libc::socklen_t,
                )
            }
            EndPoint::Local(path) => {
                let mut raw: libc::sockaddr_un = unsafe { std::mem::zeroed() };
                if path.is_empty() || path.len() >= raw.sun_path.len() {
                    return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
                }
                raw.sun_family = libc::AF_UNIX as libc::sa_family_t;
                for (to, from) in raw.sun_path.iter_mut().zip(path) {
                    *to = *from as libc::c_char;
                }
                // The length of an abstract name counts, so it has no NUL.
                let nul = (path[0] != 0) as usize;
                let len = PATH_OFFSET + path.len() + nul;
                f((&raw const raw).cast(), len as libc::socklen_t)
            }
        };
        match status {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        }
    }

    pub(crate) fn of_socket(fd: RawFd) -> std::io::Result<EndPoint> {
        EndPoint::ask(fd, libc::getsockname)
    }

    pub(crate) fn of_peer(fd: RawFd) -> std::io::Result<EndPoint> {
        EndPoint::ask(fd, libc::getpeername)
    }

    fn ask(fd: RawFd, name_of: NameOf) -> std::io::Result<EndPoint> {
        let mut raw: libc::sockaddr_storage = unsafe { std::mem::zeroed() };
        let mut len = size_of_val(&raw) as libc::socklen_t;
        if unsafe { name_of(fd, (&raw mut raw).cast(), &mut len) } == -1 {
            return Err(std::io::Error::last_os_error());
        }
        // The kernel wrote the struct of the family.
        Ok(match raw.ss_family as i32 {
            libc::AF_INET => {
                let raw = unsafe { *(&raw const raw).cast::<libc::sockaddr_in>() };
                let ip = Ipv4Addr::from(raw.sin_addr.s_addr.to_ne_bytes());
                EndPoint::Inet((ip, u16::from_be(raw.sin_port)).into())
            }
            libc::AF_INET6 => {
                let raw = unsafe { *(&raw const raw).cast::<libc::sockaddr_in6>() };
                let ip = Ipv6Addr::from(raw.sin6_addr.s6_addr);
                EndPoint::Inet((ip, u16::from_be(raw.sin6_port)).into())
            }
            _ => {
                let raw = unsafe { *(&raw const raw).cast::<libc::sockaddr_un>() };
                let path: Vec<u8> = raw.sun_path.iter().map(|&c| c as u8).collect();
                let given = (len as usize).saturating_sub(PATH_OFFSET).min(path.len());
                let abstract_name = path[0] == 0 && cfg!(target_os = "linux");
                let end = path.iter().position(|&b| b == 0);
                let end = end.filter(|_| !abstract_name).unwrap_or(given);
                EndPoint::Local(path[..end.min(given)].to_vec())
            }
        })
    }

    /// The first element of the pair of `inet:sockname/1`, and the second one,
    /// which `inet:port/1` returns.
    pub(crate) fn parts(&self, ctx: &mut ProcCtx) -> [Promoted; 2] {
        let small = |v: u16| Promoted::immediate(((v as u64) << 3) | TAG_SMALL);
        match self {
            EndPoint::Local(path) => {
                let local = Promoted::immediate(atom_intern(b"local"));
                [local, shared_bin(ctx, path)]
            }
            EndPoint::Inet(addr) => {
                let ip: Vec<Promoted> = match addr.ip() {
                    IpAddr::V4(ip) => ip.octets().iter().map(|&o| small(o as u16)).collect(),
                    IpAddr::V6(ip) => ip.segments().iter().map(|&s| small(s)).collect(),
                };
                [shared_tuple(ctx, &ip), small(addr.port())]
            }
        }
    }
}

/// The path in `{local, Path}`. The outer None is another term, and the inner one
/// a path that is no text.
pub(crate) fn local_path(t: u64) -> Option<Option<Vec<u8>>> {
    let (b"local", path) = option_pair(t)? else {
        return None;
    };
    if bin_parts(path).is_some() {
        return Some(Some(unsafe { bin_bytes_unguarded(path) }.to_vec()));
    }
    let mut bytes = Vec::new();
    let list = path == NIL || path & TAG_MASK == TAG_CONS;
    Some((list && chardata_flatten(path, &mut bytes).is_ok()).then_some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bound(path: &[u8]) -> std::io::Result<EndPoint> {
        unsafe {
            let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
            let end = EndPoint::Local(path.to_vec())
                .with_raw(|addr, len| libc::bind(fd, addr, len))
                .and_then(|()| EndPoint::of_socket(fd));
            libc::close(fd);
            end
        }
    }

    #[test]
    fn a_path_survives_the_kernel() {
        let path = std::env::temp_dir().join(format!("mana-path-{}", std::process::id()));
        let path = path.to_str().unwrap().as_bytes();
        assert_eq!(bound(path).unwrap(), EndPoint::Local(path.to_vec()));
        std::fs::remove_file(std::str::from_utf8(path).unwrap()).unwrap();
        for bad in [vec![], vec![b'x'; 200]] {
            assert_eq!(bound(&bad).unwrap_err().raw_os_error(), Some(libc::EINVAL));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_abstract_name_survives_the_kernel() {
        let name = format!("\0mana-{}", std::process::id()).into_bytes();
        assert_eq!(bound(&name).unwrap(), EndPoint::Local(name));
    }
}
