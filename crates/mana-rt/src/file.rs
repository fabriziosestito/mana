//! The functions of `file` that are native because a request to the file server
//! would copy the data, and the names of POSIX errors.
//! TODO(io-pool): move the syscalls to a blocking pool.

use super::*;

pub(crate) fn bytes_to_byte_list(ctx: &mut ProcCtx, bytes: &[u8]) -> u64 {
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    for &b in bytes.iter().rev() {
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = ((b as u64) << 3) | TAG_SMALL;
            *cell.add(1) = fr[2];
        }
        fr[2] = cell as u64 | TAG_CONS;
    }
    ctx.roots_head = saved;
    fr[2]
}

pub(crate) fn posix_atom(e: &std::io::Error) -> u64 {
    let name: &[u8] = match e.raw_os_error() {
        Some(errno) => match errno {
            libc::EPERM => b"eperm",
            libc::ENOENT => b"enoent",
            libc::EBADF => b"ebadf",
            libc::EACCES => b"eacces",
            libc::EEXIST => b"eexist",
            libc::EXDEV => b"exdev",
            libc::ENOTDIR => b"enotdir",
            libc::EISDIR => b"eisdir",
            libc::EINVAL => b"einval",
            libc::ENOSPC => b"enospc",
            libc::ENAMETOOLONG => b"enametoolong",
            // BEAM efile maps ENOTEMPTY to eexist. This is an old compatibility quirk.
            libc::ENOTEMPTY => b"eexist",
            libc::EMFILE => b"emfile",
            libc::EPIPE => b"epipe",
            libc::EADDRINUSE => b"eaddrinuse",
            libc::EADDRNOTAVAIL => b"eaddrnotavail",
            libc::ECONNREFUSED => b"econnrefused",
            libc::ECONNRESET => b"econnreset",
            libc::EHOSTUNREACH => b"ehostunreach",
            libc::ENETUNREACH => b"enetunreach",
            libc::ETIMEDOUT => b"etimedout",
            libc::ENOTCONN => b"enotconn",
            libc::ECONNABORTED => b"econnaborted",
            libc::ENOTSOCK => b"enotsock",
            libc::EPROTOTYPE => b"eprototype",
            libc::EAGAIN => b"eagain",
            libc::ELOOP => b"eloop",
            libc::EROFS => b"erofs",
            _ => b"einval",
        },
        None => match e.kind() {
            std::io::ErrorKind::NotFound => b"enoent",
            std::io::ErrorKind::PermissionDenied => b"eacces",
            std::io::ErrorKind::AlreadyExists => b"eexist",
            _ => b"einval",
        },
    };
    atom_intern(name)
}

pub(crate) fn path_of(t: u64) -> Result<std::path::PathBuf, ()> {
    let mut bytes = Vec::new();
    if t & TAG_MASK == TAG_ATOM {
        bytes.extend_from_slice(atom_bytes(t));
    } else {
        chardata_flatten(t, &mut bytes)?;
    }
    let s = String::from_utf8(bytes).map_err(|_| ())?;
    if s.contains('\0') {
        return Err(());
    }
    Ok(std::path::PathBuf::from(s))
}

pub(crate) fn pair_term(ctx: &mut ProcCtx, tag: &[u8], v: u64) -> u64 {
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, v];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let p = alloc_nursery(ctx, 3);
    unsafe {
        *p = (2 << 8) | KIND_TUPLE;
        *p.add(1) = atom_intern(tag);
        *p.add(2) = fr[2];
    }
    ctx.roots_head = saved;
    p as u64
}

pub(crate) fn err_tuple(ctx: &mut ProcCtx, e: &std::io::Error) -> u64 {
    let a = posix_atom(e);
    pair_term(ctx, b"error", a)
}

pub(crate) fn civil_datetime(ctx: &mut ProcCtx, secs: i64) -> u64 {
    let days = secs.div_euclid(86400);
    let rem = secs.rem_euclid(86400);
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let small = |v: i64| ((v << 3) as u64) | TAG_SMALL;
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, NIL, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_mut_ptr() as u64;
    let dt = alloc_nursery(ctx, 4);
    unsafe {
        *dt = (3 << 8) | KIND_TUPLE;
        *dt.add(1) = small(y);
        *dt.add(2) = small(m);
        *dt.add(3) = small(d);
    }
    fr[2] = dt as u64;
    let tm = alloc_nursery(ctx, 4);
    unsafe {
        *tm = (3 << 8) | KIND_TUPLE;
        *tm.add(1) = small(h);
        *tm.add(2) = small(mi);
        *tm.add(3) = small(s);
    }
    fr[3] = tm as u64;
    let pair = alloc_nursery(ctx, 3);
    unsafe {
        *pair = (2 << 8) | KIND_TUPLE;
        *pair.add(1) = fr[2];
        *pair.add(2) = fr[3];
    }
    ctx.roots_head = saved;
    pair as u64
}

fn bad_argument(ctx: &mut ProcCtx) -> u64 {
    pair_term(ctx, b"error", known().badarg)
}

#[no_mangle]
pub extern "C" fn mana_rt_read_file(ctx: *mut ProcCtx, name: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Ok(path) = path_of(name) else {
        return bad_argument(ctx);
    };
    match std::fs::read(&path) {
        Ok(bytes) => {
            let bin = bytes_to_new_bin(ctx, &bytes);
            pair_term(ctx, b"ok", bin)
        }
        Err(e) => err_tuple(ctx, &e),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_write_file(ctx: *mut ProcCtx, name: u64, data: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut bytes = Vec::new();
    let (Ok(path), Ok(())) = (path_of(name), iolist_flatten(data, &mut bytes)) else {
        return bad_argument(ctx);
    };
    match std::fs::write(&path, &bytes) {
        Ok(()) => known().ok,
        Err(e) => err_tuple(ctx, &e),
    }
}

/// `file:write/2` to a standard device. It takes bytes as Latin-1 characters.
#[no_mangle]
pub extern "C" fn mana_rt_write_device(ctx: *mut ProcCtx, device: u64, data: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut bytes = Vec::new();
    if iolist_flatten(data, &mut bytes).is_err() {
        return bad_argument(ctx);
    }
    let text: String = bytes.iter().map(|&b| b as char).collect();
    match write_device(device, text.as_bytes()) {
        Ok(()) => known().ok,
        Err(e) => err_tuple(ctx, &e),
    }
}
