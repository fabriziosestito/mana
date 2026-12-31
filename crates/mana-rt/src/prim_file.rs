//! The NIFs of `prim_file` and `prim_buffer`. The Erlang code of both modules
//! is compiled.
//! TODO(io-pool): move the syscalls to a blocking pool.

use super::*;
use std::collections::VecDeque;
use std::fs::File;
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::os::fd::FromRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct FileEntry {
    file: Arc<File>,
    owner: usize,
    /// The read buffer, which `prim_file` creates after the open.
    buffer: Option<usize>,
}

struct Buffer {
    owner: usize,
    locked: bool,
    bytes: VecDeque<u8>,
}

static FILES: Mutex<Handles<FileEntry>> = Mutex::new(Handles::new());

static BUFFERS: Mutex<Handles<Buffer>> = Mutex::new(Handles::new());

const FILE_TAG: &[u8] = b"mana_file";
const BUFFER_TAG: &[u8] = b"mana_buffer";

/// The NIF raises badarg.
struct BadArg;

type NifResult = Result<u64, BadArg>;

fn finish(ctx: *mut ProcCtx, nif: impl FnOnce(&mut ProcCtx) -> NifResult) -> u64 {
    let ctx = unsafe { &mut *ctx };
    nif(ctx).unwrap_or_else(|BadArg| raise_badarg(ctx))
}

fn small(v: i64) -> u64 {
    ((v << 3) as u64) | TAG_SMALL
}

fn int_arg(t: u64) -> Result<i64, BadArg> {
    (t & TAG_MASK == TAG_SMALL)
        .then_some(t as i64 >> 3)
        .ok_or(BadArg)
}

fn unsigned_arg(t: u64) -> Result<u64, BadArg> {
    u64::try_from(int_arg(t)?).map_err(|_| BadArg)
}

fn atom_arg(t: u64) -> Result<&'static [u8], BadArg> {
    (t & TAG_MASK == TAG_ATOM)
        .then(|| atom_bytes(t))
        .ok_or(BadArg)
}

fn iodata_arg(t: u64) -> Result<Vec<u8>, BadArg> {
    let mut data = Vec::new();
    iolist_flatten(t, &mut data).map_err(|()| BadArg)?;
    Ok(data)
}

fn native_path(ctx: &ProcCtx, t: u64) -> Result<PathBuf, BadArg> {
    bin_parts(t).ok_or(BadArg)?;
    let bytes = bin_bytes(ctx, t).to_vec();
    Ok(std::ffi::OsString::from_vec(bytes).into())
}

fn c_path(path: &Path) -> std::ffi::CString {
    std::ffi::CString::new(path.as_os_str().as_bytes()).expect("internal_name2native rejects NUL")
}

fn handle_term(ctx: &mut ProcCtx, tag: &[u8], handle: usize) -> u64 {
    pair_term(ctx, tag, small(handle as i64))
}

fn handle_arg(t: u64, tag: &[u8]) -> Result<usize, BadArg> {
    match tuple_elems(t) {
        Some(&[name, handle]) if name == atom_intern(tag) => Ok(unsigned_arg(handle)? as usize),
        _ => Err(BadArg),
    }
}

fn error_term(ctx: &mut ProcCtx, reason: &[u8]) -> u64 {
    pair_term(ctx, b"error", atom_intern(reason))
}

fn ok_or_error(ctx: &mut ProcCtx, result: std::io::Result<()>) -> u64 {
    match result {
        Ok(()) => known().ok,
        Err(e) => err_tuple(ctx, &e),
    }
}

fn data_term(ctx: &mut ProcCtx, wanted: usize, result: std::io::Result<Vec<u8>>) -> u64 {
    match result {
        Ok(data) if data.is_empty() && wanted > 0 => atom_intern(b"eof"),
        Ok(data) => {
            let bin = bytes_to_new_bin(ctx, &data);
            pair_term(ctx, b"ok", bin)
        }
        Err(e) => err_tuple(ctx, &e),
    }
}

/// Runs `f` on an open file. A closed one is an `einval`.
fn on_file(
    ctx: &mut ProcCtx,
    file: u64,
    f: impl FnOnce(&File) -> std::io::Result<()>,
) -> NifResult {
    let result = with_file(file, f)?;
    Ok(ok_or_error(ctx, result))
}

fn with_file<T>(
    file: u64,
    f: impl FnOnce(&File) -> std::io::Result<T>,
) -> Result<std::io::Result<T>, BadArg> {
    let handle = handle_arg(file, FILE_TAG)?;
    Ok(open_handle(handle).and_then(|file| f(&file)))
}

fn open_handle(handle: usize) -> std::io::Result<Arc<File>> {
    let file = FILES.lock().get(handle).map(|entry| entry.file.clone());
    file.ok_or_else(|| std::io::Error::from_raw_os_error(libc::EINVAL))
}

/// Reads until `buf` is full or the file ends.
fn read_full(
    mut buf: Vec<u8>,
    mut read: impl FnMut(&mut [u8], usize) -> std::io::Result<usize>,
) -> std::io::Result<Vec<u8>> {
    let mut got = 0;
    while got < buf.len() {
        match read(&mut buf[got..], got) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    buf.truncate(got);
    Ok(buf)
}

fn open_file(path: &Path, modes: &[u64]) -> std::io::Result<File> {
    let has = |mode: &[u8]| modes.contains(&atom_intern(mode));
    let write = has(b"write") || has(b"append") || has(b"exclusive");
    let read = has(b"read") || !write;
    let mut flags = libc::O_CLOEXEC;
    flags |= match (read, write) {
        (true, true) => libc::O_RDWR | libc::O_CREAT,
        (false, _) if has(b"append") => libc::O_WRONLY | libc::O_CREAT,
        (false, _) => libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
        (true, false) => libc::O_RDONLY,
    };
    for (mode, flag) in [
        (b"append".as_slice(), libc::O_APPEND),
        (b"exclusive", libc::O_EXCL),
        (b"sync", libc::O_SYNC),
        (b"directory", libc::O_DIRECTORY),
    ] {
        if has(mode) {
            flags |= flag;
        }
    }
    let path = c_path(path);
    let fd = loop {
        let fd = unsafe { libc::open(path.as_ptr(), flags, 0o666) };
        if fd >= 0 {
            break fd;
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != ErrorKind::Interrupted {
            return Err(e);
        }
    };
    let file = unsafe { File::from_raw_fd(fd) };
    if !has(b"directory") && file.metadata()?.is_dir() {
        return Err(std::io::Error::from_raw_os_error(libc::EISDIR));
    }
    Ok(file)
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_open(ctx: *mut ProcCtx, path: u64, modes: u64) -> u64 {
    finish(ctx, |ctx| {
        let path = native_path(ctx, path)?;
        let modes = list_elems(modes).ok_or(BadArg)?;
        let file = match open_file(&path, &modes) {
            Ok(file) => file,
            Err(e) => return Ok(err_tuple(ctx, &e)),
        };
        cur_proc(ctx).owns_files.store(true, Ordering::Release);
        let handle = FILES.lock().insert(FileEntry {
            file: Arc::new(file),
            owner: ctx.current,
            buffer: None,
        });
        let handle = handle_term(ctx, FILE_TAG, handle);
        Ok(pair_term(ctx, b"ok", handle))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_close(ctx: *mut ProcCtx, file: u64) -> u64 {
    finish(ctx, |ctx| {
        let handle = handle_arg(file, FILE_TAG)?;
        let Some(entry) = FILES.lock().remove(handle) else {
            return Ok(error_term(ctx, b"einval"));
        };
        if let Some(buffer) = entry.buffer {
            BUFFERS.lock().remove(buffer);
        }
        Ok(known().ok)
    })
}

/// Closes the files of a dead process.
pub(crate) fn file_owner_died(pid: usize) {
    let mut files = FILES.lock();
    let owned: Vec<usize> = files
        .iter()
        .filter_map(|(handle, e)| (e.owner == pid).then_some(handle))
        .collect();
    for handle in owned {
        files.remove(handle);
    }
    drop(files);
    let mut buffers = BUFFERS.lock();
    let owned: Vec<usize> = buffers
        .iter()
        .filter_map(|(handle, b)| (b.owner == pid).then_some(handle))
        .collect();
    for handle in owned {
        buffers.remove(handle);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_read(ctx: *mut ProcCtx, file: u64, size: u64) -> u64 {
    finish(ctx, |ctx| {
        let size = unsigned_arg(size)? as usize;
        let read = with_file(file, |mut f| read_full(vec![0; size], |buf, _| f.read(buf)))?;
        Ok(data_term(ctx, size, read))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_pread(
    ctx: *mut ProcCtx,
    file: u64,
    offset: u64,
    size: u64,
) -> u64 {
    finish(ctx, |ctx| {
        let (offset, size) = (unsigned_arg(offset)?, unsigned_arg(size)? as usize);
        let read = with_file(file, |f| {
            read_full(vec![0; size], |buf, got| {
                f.read_at(buf, offset + got as u64)
            })
        })?;
        Ok(data_term(ctx, size, read))
    })
}

/// Reads a header at `offset`, which is the size and the position of the data,
/// and then the data. `dets` reads its objects with it.
#[no_mangle]
pub extern "C" fn mana_rt_prim_file_ipread(
    ctx: *mut ProcCtx,
    file: u64,
    offset: u64,
    max: u64,
) -> u64 {
    finish(ctx, |ctx| {
        let (offset, max) = (unsigned_arg(offset)?, unsigned_arg(max)?);
        let eof = atom_intern(b"eof");
        let read = with_file(file, |f| {
            let read_at = |size: usize, at: u64| {
                read_full(vec![0; size], |buf, got| f.read_at(buf, at + got as u64))
            };
            let header = read_at(8, offset)?;
            let Ok(header) = <[u8; 8]>::try_from(header) else {
                return Ok(None);
            };
            let header = u64::from_be_bytes(header);
            let (size, at) = (header >> 32, header & 0xffff_ffff);
            if size > max {
                return Ok(None);
            }
            Ok(Some((size, at, read_at(size as usize, at)?)))
        })?;
        Ok(match read {
            Err(e) => err_tuple(ctx, &e),
            Ok(None) => eof,
            Ok(Some((size, at, data))) => {
                let data = match data.is_empty() {
                    true => Promoted::immediate(eof),
                    false => shared_bin(ctx, &data),
                };
                let [size, at] = [size, at].map(|v| Promoted::immediate(small(v as i64)));
                let found = shared_tuple(ctx, &[size, at, data]);
                pair_term(ctx, b"ok", found.term())
            }
        })
    })
}

/// The open file of a `#file_descriptor{}` of `prim_file`.
pub(crate) fn raw_file(fd: u64) -> Option<std::io::Result<Arc<File>>> {
    let &[tag, module, data] = tuple_elems(fd)? else {
        return None;
    };
    if tag != atom_intern(b"file_descriptor") || module != atom_intern(b"prim_file") {
        return None;
    }
    let (map, n) = map_parts(data)?;
    let i = map_index(map, n, atom_intern(b"handle")).ok()?;
    let handle = unsafe { *map.add(1 + n + i) };
    Some(open_handle(handle_arg(handle, FILE_TAG).ok()?))
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_write(ctx: *mut ProcCtx, file: u64, data: u64) -> u64 {
    use std::io::Write;
    finish(ctx, |ctx| {
        let data = iodata_arg(data)?;
        on_file(ctx, file, |mut f| f.write_all(&data))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_pwrite(
    ctx: *mut ProcCtx,
    file: u64,
    offset: u64,
    data: u64,
) -> u64 {
    finish(ctx, |ctx| {
        let (offset, data) = (unsigned_arg(offset)?, iodata_arg(data)?);
        on_file(ctx, file, |f| f.write_all_at(&data, offset))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_seek(
    ctx: *mut ProcCtx,
    file: u64,
    mark: u64,
    offset: u64,
) -> u64 {
    finish(ctx, |ctx| {
        let offset = int_arg(offset)?;
        let to = match atom_arg(mark)? {
            b"bof" => match u64::try_from(offset) {
                Ok(offset) => SeekFrom::Start(offset),
                Err(_) => return Ok(error_term(ctx, b"einval")),
            },
            b"cur" => SeekFrom::Current(offset),
            b"eof" => SeekFrom::End(offset),
            _ => return Err(BadArg),
        };
        Ok(match with_file(file, |mut f| f.seek(to))? {
            Ok(position) => pair_term(ctx, b"ok", small(position as i64)),
            Err(e) => err_tuple(ctx, &e),
        })
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_sync(ctx: *mut ProcCtx, file: u64, data_only: u64) -> u64 {
    finish(ctx, |ctx| {
        let data_only = int_arg(data_only)? != 0;
        on_file(ctx, file, |f| {
            if data_only {
                f.sync_data()
            } else {
                f.sync_all()
            }
        })
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_truncate(ctx: *mut ProcCtx, file: u64) -> u64 {
    finish(ctx, |ctx| {
        on_file(ctx, file, |mut f| {
            let end = f.stream_position()?;
            f.set_len(end)
        })
    })
}

/// The advice is only a hint, so it has no effect here.
#[no_mangle]
pub extern "C" fn mana_rt_prim_file_advise(
    ctx: *mut ProcCtx,
    file: u64,
    offset: u64,
    length: u64,
    advice: u64,
) -> u64 {
    finish(ctx, |ctx| {
        int_arg(offset)?;
        int_arg(length)?;
        match atom_arg(advice)? {
            b"normal" | b"random" | b"sequential" | b"will_need" | b"dont_need" | b"no_reuse" => {
                on_file(ctx, file, |_| Ok(()))
            }
            _ => Ok(error_term(ctx, b"einval")),
        }
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_allocate(ctx: *mut ProcCtx, _: u64, _: u64, _: u64) -> u64 {
    finish(ctx, |ctx| Ok(error_term(ctx, b"enotsup")))
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_read_file(ctx: *mut ProcCtx, path: u64) -> u64 {
    finish(ctx, |ctx| {
        let path = native_path(ctx, path)?;
        let data = std::fs::read(path);
        Ok(data_term(ctx, 0, data))
    })
}

fn info_term(ctx: &mut ProcCtx, md: &std::fs::Metadata, can_read: bool, can_write: bool) -> u64 {
    use std::os::unix::fs::FileTypeExt;
    let kind = md.file_type();
    let kind: &[u8] = if kind.is_dir() {
        b"directory"
    } else if kind.is_file() {
        b"regular"
    } else if kind.is_symlink() {
        b"symlink"
    } else if kind.is_char_device() || kind.is_block_device() {
        b"device"
    } else {
        b"other"
    };
    let access: &[u8] = match (can_read, can_write) {
        (true, true) => b"read_write",
        (true, false) => b"read",
        (false, true) => b"write",
        (false, false) => b"none",
    };
    let fields = [
        atom_intern(b"file_info"),
        small(md.size() as i64),
        atom_intern(kind),
        atom_intern(access),
        small(md.atime()),
        small(md.mtime()),
        small(md.ctime()),
        small(md.mode() as i64),
        small(md.nlink() as i64),
        small(md.dev() as i64),
        small(md.rdev() as i64),
        small(md.ino() as i64 & (i64::MAX >> 3)),
        small(md.uid() as i64),
        small(md.gid() as i64),
    ];
    let p = alloc_nursery(ctx, 1 + fields.len());
    unsafe {
        *p = ((fields.len() as u64) << 8) | KIND_TUPLE;
        std::ptr::copy_nonoverlapping(fields.as_ptr(), p.add(1), fields.len());
    }
    p as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_info(ctx: *mut ProcCtx, path: u64, follow: u64) -> u64 {
    finish(ctx, |ctx| {
        let path = native_path(ctx, path)?;
        let found = if int_arg(follow)? != 0 {
            std::fs::metadata(&path)
        } else {
            std::fs::symlink_metadata(&path)
        };
        let md = match found {
            Ok(md) => md,
            Err(e) => return Ok(err_tuple(ctx, &e)),
        };
        let path = c_path(&path);
        let can = |mode| unsafe { libc::access(path.as_ptr(), mode) == 0 };
        Ok(info_term(ctx, &md, can(libc::R_OK), can(libc::W_OK)))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_handle_info(ctx: *mut ProcCtx, file: u64) -> u64 {
    finish(ctx, |ctx| {
        Ok(match with_file(file, |f| f.metadata())? {
            // BEAM reports the permissions of the owner here.
            Ok(md) => {
                let can = |bit: libc::mode_t| md.mode() & bit as u32 != 0;
                info_term(ctx, &md, can(libc::S_IRUSR), can(libc::S_IWUSR))
            }
            Err(e) => err_tuple(ctx, &e),
        })
    })
}

fn os_result(result: libc::c_int) -> std::io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// An id of -1 stays as it is.
#[no_mangle]
pub extern "C" fn mana_rt_prim_file_set_owner(
    ctx: *mut ProcCtx,
    path: u64,
    uid: u64,
    gid: u64,
) -> u64 {
    finish(ctx, |ctx| {
        let path = c_path(&native_path(ctx, path)?);
        let (uid, gid) = (int_arg(uid)? as libc::uid_t, int_arg(gid)? as libc::gid_t);
        let done = os_result(unsafe { libc::chown(path.as_ptr(), uid, gid) });
        Ok(ok_or_error(ctx, done))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_set_permissions(
    ctx: *mut ProcCtx,
    path: u64,
    mode: u64,
) -> u64 {
    finish(ctx, |ctx| {
        let path = c_path(&native_path(ctx, path)?);
        let mode = (unsigned_arg(mode)? & 0o7777) as libc::mode_t;
        let done = os_result(unsafe { libc::chmod(path.as_ptr(), mode) });
        Ok(ok_or_error(ctx, done))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_set_time(
    ctx: *mut ProcCtx,
    path: u64,
    atime: u64,
    mtime: u64,
    _ctime: u64,
) -> u64 {
    finish(ctx, |ctx| {
        let path = c_path(&native_path(ctx, path)?);
        let time = |t| {
            Ok(libc::timeval {
                tv_sec: int_arg(t)? as libc::time_t,
                tv_usec: 0,
            })
        };
        let times = [time(atime)?, time(mtime)?];
        let done = os_result(unsafe { libc::utimes(path.as_ptr(), times.as_ptr()) });
        Ok(ok_or_error(ctx, done))
    })
}

fn on_path(ctx: *mut ProcCtx, path: u64, f: impl FnOnce(PathBuf) -> std::io::Result<()>) -> u64 {
    finish(ctx, |ctx| {
        let done = f(native_path(ctx, path)?);
        Ok(ok_or_error(ctx, done))
    })
}

fn on_two_paths(
    ctx: *mut ProcCtx,
    from: u64,
    to: u64,
    f: impl FnOnce(PathBuf, PathBuf) -> std::io::Result<()>,
) -> u64 {
    finish(ctx, |ctx| {
        let done = f(native_path(ctx, from)?, native_path(ctx, to)?);
        Ok(ok_or_error(ctx, done))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_delete(ctx: *mut ProcCtx, path: u64) -> u64 {
    on_path(ctx, path, std::fs::remove_file)
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_make_dir(ctx: *mut ProcCtx, path: u64) -> u64 {
    on_path(ctx, path, std::fs::create_dir)
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_del_dir(ctx: *mut ProcCtx, path: u64) -> u64 {
    on_path(ctx, path, std::fs::remove_dir)
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_set_cwd(ctx: *mut ProcCtx, path: u64) -> u64 {
    on_path(ctx, path, std::env::set_current_dir)
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_rename(ctx: *mut ProcCtx, from: u64, to: u64) -> u64 {
    on_two_paths(ctx, from, to, std::fs::rename)
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_make_link(ctx: *mut ProcCtx, from: u64, to: u64) -> u64 {
    on_two_paths(ctx, from, to, std::fs::hard_link)
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_make_symlink(ctx: *mut ProcCtx, from: u64, to: u64) -> u64 {
    on_two_paths(ctx, from, to, std::os::unix::fs::symlink)
}

fn path_term(ctx: &mut ProcCtx, found: std::io::Result<PathBuf>) -> u64 {
    match found {
        Ok(path) => {
            let path = bytes_to_new_bin(ctx, path.as_os_str().as_bytes());
            pair_term(ctx, b"ok", path)
        }
        Err(e) => err_tuple(ctx, &e),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_read_link(ctx: *mut ProcCtx, path: u64) -> u64 {
    finish(ctx, |ctx| {
        let found = std::fs::read_link(native_path(ctx, path)?);
        Ok(path_term(ctx, found))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_get_cwd(ctx: *mut ProcCtx) -> u64 {
    path_term(unsafe { &mut *ctx }, std::env::current_dir())
}

/// `altname` and `get_cwd/1` exist only on Windows.
#[no_mangle]
pub extern "C" fn mana_rt_prim_file_enotsup(ctx: *mut ProcCtx, _: u64) -> u64 {
    error_term(unsafe { &mut *ctx }, b"enotsup")
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_list_dir(ctx: *mut ProcCtx, path: u64) -> u64 {
    finish(ctx, |ctx| {
        let path = native_path(ctx, path)?;
        let names: std::io::Result<Vec<_>> =
            std::fs::read_dir(path).and_then(|d| d.map(|e| Ok(e?.file_name())).collect());
        let names = match names {
            Ok(names) => names,
            Err(e) => return Ok(err_tuple(ctx, &e)),
        };
        let mut roots = Roots::new(ctx);
        let list = roots.push(NIL);
        for name in names {
            let name = bytes_to_new_bin(roots.ctx, name.as_bytes());
            roots.prepend(list, name);
        }
        let list = roots.get(list);
        Ok(pair_term(roots.ctx, b"ok", list))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_name2native(ctx: *mut ProcCtx, name: u64) -> u64 {
    finish(ctx, |ctx| {
        let mut bytes = Vec::new();
        chardata_flatten(name, &mut bytes).map_err(|()| BadArg)?;
        if bytes.contains(&0) {
            return Err(BadArg);
        }
        Ok(bytes_to_new_bin(ctx, &bytes))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_native2name(ctx: *mut ProcCtx, name: u64) -> u64 {
    finish(ctx, |ctx| {
        bin_parts(name).ok_or(BadArg)?;
        let name = bin_bytes(ctx, name).to_vec();
        Ok(match std::str::from_utf8(&name) {
            Ok(_) => utf8_to_codepoint_list(ctx, &name),
            Err(_) => error_term(ctx, b"ignore"),
        })
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_file_is_translatable(_: *mut ProcCtx, _: u64) -> u64 {
    known().true_a
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_new(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let owner = ctx.current;
    cur_proc(ctx).owns_files.store(true, Ordering::Release);
    let buffer = BUFFERS.lock().insert(Buffer {
        owner,
        locked: false,
        bytes: VecDeque::new(),
    });
    // The close of the file must free its buffer: no collection does.
    let mut files = FILES.lock();
    let opened = files.last_where(|e| e.owner == owner);
    if let Some(entry) = opened.filter(|e| e.buffer.is_none()) {
        entry.buffer = Some(buffer);
    }
    drop(files);
    handle_term(ctx, BUFFER_TAG, buffer)
}

/// Runs `f` on the buffer. The buffer of a closed file is empty.
fn on_buffer(
    ctx: *mut ProcCtx,
    buffer: u64,
    f: impl FnOnce(&mut ProcCtx, &mut VecDeque<u8>) -> NifResult,
) -> u64 {
    finish(ctx, |ctx| {
        let handle = handle_arg(buffer, BUFFER_TAG)?;
        let mut bytes = match BUFFERS.lock().get_mut(handle) {
            Some(buffer) => std::mem::take(&mut buffer.bytes),
            None => VecDeque::new(),
        };
        let result = f(ctx, &mut bytes);
        if let Some(buffer) = BUFFERS.lock().get_mut(handle) {
            buffer.bytes = bytes;
        }
        result
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_size(ctx: *mut ProcCtx, buffer: u64) -> u64 {
    on_buffer(ctx, buffer, |_, bytes| Ok(small(bytes.len() as i64)))
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_wipe(ctx: *mut ProcCtx, buffer: u64) -> u64 {
    on_buffer(ctx, buffer, |_, bytes| {
        bytes.clear();
        Ok(known().ok)
    })
}

/// Returns whether the buffer had the lock before.
fn set_lock(buffer: u64, locked: bool) -> Result<bool, BadArg> {
    let handle = handle_arg(buffer, BUFFER_TAG)?;
    let mut buffers = BUFFERS.lock();
    let buffer = buffers.get_mut(handle).ok_or(BadArg)?;
    Ok(std::mem::replace(&mut buffer.locked, locked))
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_try_lock(ctx: *mut ProcCtx, buffer: u64) -> u64 {
    finish(ctx, |_| {
        Ok(match set_lock(buffer, true)? {
            true => atom_intern(b"busy"),
            false => atom_intern(b"acquired"),
        })
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_unlock(ctx: *mut ProcCtx, buffer: u64) -> u64 {
    finish(ctx, |_| {
        Ok(match set_lock(buffer, false)? {
            true => known().ok,
            false => return Err(BadArg),
        })
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_write(ctx: *mut ProcCtx, buffer: u64, data: u64) -> u64 {
    on_buffer(ctx, buffer, |_, bytes| {
        bytes.extend(iodata_arg(data)?);
        Ok(known().ok)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_skip(ctx: *mut ProcCtx, buffer: u64, size: u64) -> u64 {
    on_buffer(ctx, buffer, |_, bytes| {
        let size = unsigned_arg(size)? as usize;
        if size > bytes.len() {
            return Err(BadArg);
        }
        bytes.drain(..size);
        Ok(known().ok)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_read(ctx: *mut ProcCtx, buffer: u64, size: u64) -> u64 {
    on_buffer(ctx, buffer, |ctx, bytes| {
        let size = unsigned_arg(size)? as usize;
        if size > bytes.len() {
            return Err(BadArg);
        }
        let data: Vec<u8> = bytes.drain(..size).collect();
        Ok(bytes_to_new_bin(ctx, &data))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_peek(ctx: *mut ProcCtx, buffer: u64) -> u64 {
    on_buffer(ctx, buffer, |ctx, bytes| {
        Ok(bytes_to_new_bin(ctx, bytes.make_contiguous()))
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_prim_buffer_find(ctx: *mut ProcCtx, buffer: u64, byte: u64) -> u64 {
    on_buffer(ctx, buffer, |ctx, bytes| {
        let byte = int_arg(byte)?;
        Ok(match bytes.iter().position(|&b| b as i64 == byte) {
            Some(i) => pair_term(ctx, b"ok", small(i as i64)),
            None => atom_intern(b"not_found"),
        })
    })
}

/// `file:native_name_encoding/0`
#[no_mangle]
pub extern "C" fn mana_rt_file_name_encoding(_: *mut ProcCtx) -> u64 {
    atom_intern(b"utf8")
}

enum NextChar {
    Whole(usize),
    /// The bytes can be the start of a character.
    Partial,
    Invalid,
}

fn next_char(bytes: &[u8], encoding: u64) -> Result<NextChar, BadArg> {
    if encoding == atom_intern(b"utf8") {
        let head = &bytes[..bytes.len().min(4)];
        return Ok(match std::str::from_utf8(head) {
            Ok(text) => NextChar::Whole(text.chars().next().map_or(0, char::len_utf8)),
            Err(e) if e.valid_up_to() > 0 => {
                let text = std::str::from_utf8(&head[..e.valid_up_to()]).unwrap_or_default();
                NextChar::Whole(text.chars().next().map_or(0, char::len_utf8))
            }
            Err(e) if e.error_len().is_none() => NextChar::Partial,
            Err(_) => NextChar::Invalid,
        });
    }
    let &[name, endian] = tuple_elems(encoding).ok_or(BadArg)? else {
        return Err(BadArg);
    };
    let big = atom_arg(endian)? == b"big";
    let unit = |at: usize, size: usize| {
        let unit = bytes.get(at..at + size)?;
        let digit = |n: u32, &b: &u8| (n << 8) | b as u32;
        Some(if big {
            unit.iter().fold(0, digit)
        } else {
            unit.iter().rev().fold(0, digit)
        })
    };
    let (first, size) = match atom_arg(name)? {
        b"utf16" => (unit(0, 2), 2),
        b"utf32" => (unit(0, 4), 4),
        _ => return Err(BadArg),
    };
    Ok(match (first, size) {
        (None, _) => NextChar::Partial,
        (Some(0xd800..=0xdbff), 2) => match unit(2, 2) {
            None => NextChar::Partial,
            Some(0xdc00..=0xdfff) => NextChar::Whole(4),
            Some(_) => NextChar::Invalid,
        },
        (Some(c), _) if char::from_u32(c).is_some() => NextChar::Whole(size),
        _ => NextChar::Invalid,
    })
}

/// `file_io_server:cafu/6`: counts the characters of `text`, and the bytes of
/// the first `wanted` of them.
/// TODO(utf-segments): compile it when codegen has utf16 and utf32 segments.
#[no_mangle]
pub extern "C" fn mana_rt_file_io_cafu(
    ctx: *mut ProcCtx,
    text: u64,
    wanted: u64,
    count: u64,
    byte_count: u64,
    save_pos: u64,
    encoding: u64,
) -> u64 {
    finish(ctx, |ctx| {
        bin_parts(text).ok_or(BadArg)?;
        let bytes = bin_bytes(ctx, text);
        let mut wanted = int_arg(wanted)?;
        let mut count = int_arg(count)?;
        let mut byte_count = int_arg(byte_count)?;
        let mut save_pos = save_pos;
        let mut at = 0;
        let end = loop {
            if at == bytes.len() {
                break if wanted == 0 {
                    small(byte_count)
                } else {
                    save_pos
                };
            }
            match next_char(&bytes[at..], encoding)? {
                NextChar::Whole(size) => {
                    at += size;
                    count += 1;
                    if wanted == 0 {
                        save_pos = small(byte_count);
                    }
                    if wanted > 0 {
                        byte_count += size as i64;
                    } else {
                        byte_count = 0;
                    }
                    wanted = (wanted - 1).max(-1);
                }
                _ if wanted == 0 => break small(byte_count),
                NextChar::Invalid => {
                    ctx.exc_class = atom_intern(b"exit");
                    ctx.exc_reason = atom_intern(b"invalid_unicode");
                    return Ok(EXC_SENTINEL);
                }
                NextChar::Partial if byte_count != 0 && save_pos == atom_intern(b"none") => {
                    break small(byte_count)
                }
                NextChar::Partial => break save_pos,
            }
        };
        let found = alloc_nursery(ctx, 3);
        unsafe {
            *found = (2 << 8) | KIND_TUPLE;
            *found.add(1) = small(count);
            *found.add(2) = end;
        }
        Ok(found as u64)
    })
}
