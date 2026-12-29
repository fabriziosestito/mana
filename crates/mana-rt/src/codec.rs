use super::*;

pub(crate) fn crypto_bin_arg(t: u64) -> Result<Vec<u8>, ()> {
    let mut out = Vec::new();
    iolist_flatten(t, &mut out).map(|_| out)
}

pub(crate) fn crypto_hash(alg: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    use sha1::Digest;
    match alg {
        b"md5" => Some(md5::Md5::digest(data).to_vec()),
        b"sha" => Some(sha1::Sha1::digest(data).to_vec()),
        b"sha224" => Some(sha2::Sha224::digest(data).to_vec()),
        b"sha256" => Some(sha2::Sha256::digest(data).to_vec()),
        b"sha384" => Some(sha2::Sha384::digest(data).to_vec()),
        b"sha512" => Some(sha2::Sha512::digest(data).to_vec()),
        _ => None,
    }
}

pub(crate) fn crypto_hmac(alg: &[u8], key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    use hmac::{Hmac, Mac};
    macro_rules! mac {
        ($t:ty) => {{
            let mut m = <Hmac<$t> as Mac>::new_from_slice(key).ok()?;
            m.update(data);
            Some(m.finalize().into_bytes().to_vec())
        }};
    }
    match alg {
        b"md5" => mac!(md5::Md5),
        b"sha" => mac!(sha1::Sha1),
        b"sha224" => mac!(sha2::Sha224),
        b"sha256" => mac!(sha2::Sha256),
        b"sha384" => mac!(sha2::Sha384),
        b"sha512" => mac!(sha2::Sha512),
        _ => None,
    }
}

pub(crate) fn crypto_pbkdf2(
    alg: &[u8],
    pass: &[u8],
    salt: &[u8],
    iters: u64,
    keylen: usize,
) -> Option<Vec<u8>> {
    let hlen = crypto_hmac(alg, pass, b"")?.len();
    let blocks = keylen.div_ceil(hlen);
    let mut out = Vec::with_capacity(blocks * hlen);
    for i in 1..=blocks as u32 {
        let mut block_in = salt.to_vec();
        block_in.extend_from_slice(&i.to_be_bytes());
        let mut u = crypto_hmac(alg, pass, &block_in)?;
        let mut t = u.clone();
        for _ in 1..iters {
            u = crypto_hmac(alg, pass, &u)?;
            for (ti, ui) in t.iter_mut().zip(u.iter()) {
                *ti ^= ui;
            }
        }
        out.extend_from_slice(&t);
    }
    out.truncate(keylen);
    Some(out)
}

#[no_mangle]
pub extern "C" fn mana_rt_crypto(
    ctx: *mut ProcCtx,
    op: u64,
    a: u64,
    b: u64,
    c: u64,
    d: u64,
    e: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match op {
        C_HASH_EQUALS => {
            let (Some((ap, an)), Some((bp, bn))) = (bin_parts(a), bin_parts(b)) else {
                return raise_badarg(ctx);
            };
            if an != bn {
                return raise_badarg(ctx);
            }
            let (asl, bsl) = unsafe {
                (
                    std::slice::from_raw_parts(ap, an),
                    std::slice::from_raw_parts(bp, bn),
                )
            };
            let mut acc = 0u8;
            for i in 0..an {
                acc |= asl[i] ^ bsl[i];
            }
            if acc == 0 {
                known().true_a
            } else {
                known().false_a
            }
        }
        C_RAND => {
            if a & TAG_MASK != TAG_SMALL || (a as i64 >> 3) < 0 {
                return raise_badarg(ctx);
            }
            let n = (a as i64 >> 3) as usize;
            let mut buf = vec![0u8; n];
            if getrandom::getrandom(&mut buf).is_err() {
                return raise_badarg(ctx);
            }
            bytes_to_new_bin(ctx, &buf)
        }
        C_HASH => {
            if a & TAG_MASK != TAG_ATOM {
                return raise_badarg(ctx);
            }
            let Ok(data) = crypto_bin_arg(b) else {
                return raise_badarg(ctx);
            };
            match crypto_hash(atom_bytes(a), &data) {
                Some(h) => bytes_to_new_bin(ctx, &h),
                None => raise_badarg(ctx),
            }
        }
        C_MAC => {
            if a & TAG_MASK != TAG_ATOM || atom_bytes(a) != b"hmac" || b & TAG_MASK != TAG_ATOM {
                return raise_badarg(ctx);
            }
            let (Ok(key), Ok(data)) = (crypto_bin_arg(c), crypto_bin_arg(d)) else {
                return raise_badarg(ctx);
            };
            match crypto_hmac(atom_bytes(b), &key, &data) {
                Some(h) => bytes_to_new_bin(ctx, &h),
                None => raise_badarg(ctx),
            }
        }
        C_EXOR => {
            let (Ok(x), Ok(y)) = (crypto_bin_arg(a), crypto_bin_arg(b)) else {
                return raise_badarg(ctx);
            };
            if x.len() != y.len() {
                return raise_badarg(ctx);
            }
            let out: Vec<u8> = x.iter().zip(y.iter()).map(|(p, q)| p ^ q).collect();
            bytes_to_new_bin(ctx, &out)
        }
        C_PBKDF2 => {
            if a & TAG_MASK != TAG_ATOM || d & TAG_MASK != TAG_SMALL || e & TAG_MASK != TAG_SMALL {
                return raise_badarg(ctx);
            }
            let (Ok(pass), Ok(salt)) = (crypto_bin_arg(b), crypto_bin_arg(c)) else {
                return raise_badarg(ctx);
            };
            let iters = (d as i64 >> 3).max(1) as u64;
            let keylen = (e as i64 >> 3).max(0) as usize;
            match crypto_pbkdf2(atom_bytes(a), &pass, &salt, iters, keylen) {
                Some(k) => bytes_to_new_bin(ctx, &k),
                None => raise_badarg(ctx),
            }
        }
        _ => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_md5(ctx: *mut ProcCtx, data: u64) -> u64 {
    use md5::Digest;
    let ctx = unsafe { &mut *ctx };
    match crypto_bin_arg(data) {
        Ok(data) => bytes_to_new_bin(ctx, &md5::Md5::digest(data)),
        Err(()) => raise_badarg(ctx),
    }
}

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
            *e = c;
        }
        t
    });
    let mut c = 0xffff_ffffu32;
    for &b in bytes {
        c = table[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// The gzip magic and the deflate method.
const GZIP_DEFLATE: [u8; 3] = [0x1f, 0x8b, 8];
const GZIP_FHCRC: u8 = 1 << 1;
const GZIP_FEXTRA: u8 = 1 << 2;
const GZIP_FNAME: u8 = 1 << 3;
const GZIP_FCOMMENT: u8 = 1 << 4;

#[no_mangle]
pub extern "C" fn mana_rt_zlib_gzip(ctx: *mut ProcCtx, data: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut input = Vec::new();
    if iolist_flatten(data, &mut input).is_err() {
        return raise_badarg(ctx);
    }
    let body = miniz_oxide::deflate::compress_to_vec(&input, 6);
    let mut out = Vec::with_capacity(body.len() + 18);
    out.extend_from_slice(&GZIP_DEFLATE);
    // No flags, no mtime, no extra flags, unknown OS.
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0xff]);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&input).to_le_bytes());
    out.extend_from_slice(&(input.len() as u32).to_le_bytes());
    bytes_to_new_bin(ctx, &out)
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_gunzip(ctx: *mut ProcCtx, data: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut input = Vec::new();
    if iolist_flatten(data, &mut input).is_err() {
        return raise_badarg(ctx);
    }
    match gunzip_bytes(&input) {
        Some(out) => bytes_to_new_bin(ctx, &out),
        None => raise_zlib(ctx, b"data_error"),
    }
}

fn raise_zlib(ctx: &mut ProcCtx, reason: &[u8]) -> u64 {
    ctx.exc_class = atom_intern(b"error");
    ctx.exc_reason = atom_intern(reason);
    EXC_SENTINEL
}

/// Inflates every member of a gzip file.
fn gunzip_bytes(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = input;
    loop {
        let start = out.len();
        rest = &rest[gzip_header_len(rest)?..];
        rest = &rest[inflate_raw(rest, &mut out)?..];
        let (trailer, next) = rest.split_at_checked(8)?;
        let mut expected = crc32(&out[start..]).to_le_bytes().to_vec();
        expected.extend_from_slice(&((out.len() - start) as u32).to_le_bytes());
        if trailer != expected {
            return None;
        }
        if next.is_empty() {
            return Some(out);
        }
        rest = next;
    }
}

/// Appends one deflate stream to `out`. Returns the length of the stream.
fn inflate_raw(input: &[u8], out: &mut Vec<u8>) -> Option<usize> {
    use miniz_oxide::{inflate::stream, DataFormat, MZFlush, MZStatus};
    let mut state = stream::InflateState::new_boxed(DataFormat::Raw);
    let mut chunk = vec![0u8; 32 * 1024];
    let mut read = 0;
    loop {
        let res = stream::inflate(&mut state, &input[read..], &mut chunk, MZFlush::None);
        read += res.bytes_consumed;
        out.extend_from_slice(&chunk[..res.bytes_written]);
        match res.status {
            Ok(MZStatus::StreamEnd) => return Some(read),
            Ok(_) if res.bytes_consumed + res.bytes_written > 0 => {}
            _ => return None,
        }
    }
}

fn gzip_header_len(input: &[u8]) -> Option<usize> {
    if input.len() < 18 || !input.starts_with(&GZIP_DEFLATE) {
        return None;
    }
    let flg = input[3];
    let mut off = 10usize;
    if flg & GZIP_FEXTRA != 0 {
        let xlen = u16::from_le_bytes([input[off], input[off + 1]]) as usize;
        off += 2 + xlen;
    }
    if flg & GZIP_FNAME != 0 {
        off = skip_cstr(input, off)?;
    }
    if flg & GZIP_FCOMMENT != 0 {
        off = skip_cstr(input, off)?;
    }
    if flg & GZIP_FHCRC != 0 {
        off += 2;
    }
    (off <= input.len()).then_some(off)
}

pub(crate) fn skip_cstr(input: &[u8], mut off: usize) -> Option<usize> {
    while off < input.len() {
        let b = input[off];
        off += 1;
        if b == 0 {
            return Some(off);
        }
    }
    None
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_compress(ctx: *mut ProcCtx, data: u64, raw: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut input = Vec::new();
    if iolist_flatten(data, &mut input).is_err() {
        return raise_badarg(ctx);
    }
    let out = if (raw as i64 >> 3) != 0 {
        miniz_oxide::deflate::compress_to_vec(&input, 6)
    } else {
        miniz_oxide::deflate::compress_to_vec_zlib(&input, 6)
    };
    bytes_to_new_bin(ctx, &out)
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_uncompress(ctx: *mut ProcCtx, data: u64, raw: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut input = Vec::new();
    if iolist_flatten(data, &mut input).is_err() {
        return raise_badarg(ctx);
    }
    let res = if (raw as i64 >> 3) != 0 {
        miniz_oxide::inflate::decompress_to_vec(&input)
    } else {
        miniz_oxide::inflate::decompress_to_vec_zlib(&input)
    };
    match res {
        Ok(out) => bytes_to_new_bin(ctx, &out),
        Err(_) => raise_zlib(ctx, b"data_error"),
    }
}

pub(crate) enum ZStream {
    Idle,
    Inflate {
        state: Box<miniz_oxide::inflate::stream::InflateState>,
        window_bits: i32,
        pending: Vec<u8>,
        /// The end of the stream was read.
        ended: bool,
    },
    Deflate {
        comp: Box<miniz_oxide::deflate::core::CompressorOxide>,
        flags: u32,
    },
}

pub(crate) static ZLIB_STREAMS: std::sync::Mutex<
    Vec<Option<std::sync::Arc<std::sync::Mutex<ZStream>>>>,
> = std::sync::Mutex::new(Vec::new());

pub(crate) fn zlib_handle(ctx: &mut ProcCtx, idx: usize) -> u64 {
    let p = alloc_nursery(ctx, 3);
    unsafe {
        *p = (2 << 8) | KIND_TUPLE;
        *p.add(1) = atom_intern(b"mana_zlib");
        *p.add(2) = ((idx as u64) << 3) | TAG_SMALL;
    }
    p as u64
}

pub(crate) fn zlib_resolve(t: u64) -> Option<(usize, std::sync::Arc<std::sync::Mutex<ZStream>>)> {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    let idx = unsafe {
        let p = t as *const u64;
        if *p != (2 << 8) | KIND_TUPLE {
            return None;
        }
        if *p.add(1) & TAG_MASK != TAG_ATOM || atom_bytes(*p.add(1)) != b"mana_zlib" {
            return None;
        }
        let i = *p.add(2);
        if i & TAG_MASK != TAG_SMALL {
            return None;
        }
        (i as i64 >> 3) as usize
    };
    let streams = ZLIB_STREAMS.lock().unwrap();
    streams.get(idx).and_then(|s| s.clone()).map(|a| (idx, a))
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_open(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let idx = {
        let mut streams = ZLIB_STREAMS.lock().unwrap();
        let cell = Some(std::sync::Arc::new(std::sync::Mutex::new(ZStream::Idle)));
        match streams.iter().position(|s| s.is_none()) {
            Some(i) => {
                streams[i] = cell;
                i
            }
            None => {
                streams.push(cell);
                streams.len() - 1
            }
        }
    };
    zlib_handle(ctx, idx)
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_close(ctx: *mut ProcCtx, z: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match zlib_resolve(z) {
        Some((idx, _)) => {
            let mut streams = ZLIB_STREAMS.lock().unwrap();
            if idx < streams.len() {
                streams[idx] = None;
            }
            known().ok
        }
        None => raise_badarg(ctx),
    }
}

pub(crate) fn zlib_window_bits(t: u64) -> i32 {
    if t & TAG_MASK == TAG_SMALL {
        (t as i64 >> 3) as i32
    } else {
        15
    }
}

/// The magnitude of windowBits is ignored. miniz
/// always uses a 32K window, which decodes any stream with a smaller window.
#[no_mangle]
pub extern "C" fn mana_rt_zlib_inflate_init(ctx: *mut ProcCtx, z: u64, window_bits: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, arc)) = zlib_resolve(z) else {
        return raise_badarg(ctx);
    };
    let wb = zlib_window_bits(window_bits);
    if wb.abs() > 15 {
        let msg = b"zlib:inflateInit with WindowBits for gzip";
        mana_rt_unsupported(msg.as_ptr(), msg.len() as u64);
    }
    let mut s = arc.lock().unwrap();
    *s = ZStream::Inflate {
        ended: false,
        state: miniz_oxide::inflate::stream::InflateState::new_boxed_with_window_bits(wb),
        window_bits: wb,
        pending: Vec::new(),
    };
    known().ok
}

/// The sign of windowBits selects
/// raw or zlib format. The magnitude is ignored, and the output window is
/// always 15.
#[no_mangle]
pub extern "C" fn mana_rt_zlib_deflate_init(
    ctx: *mut ProcCtx,
    z: u64,
    level: u64,
    window_bits: u64,
    strategy: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, arc)) = zlib_resolve(z) else {
        return raise_badarg(ctx);
    };
    let lvl = if level & TAG_MASK == TAG_SMALL {
        let v = level as i64 >> 3;
        if (0..=9).contains(&v) {
            v as i32
        } else {
            6
        }
    } else {
        6
    };
    let wb = zlib_window_bits(window_bits);
    let strat = if strategy & TAG_MASK == TAG_ATOM {
        match atom_bytes(strategy) {
            b"filtered" => 1,
            b"huffman_only" => 2,
            b"rle" => 3,
            _ => 0,
        }
    } else {
        0
    };
    let flags = miniz_oxide::deflate::core::create_comp_flags_from_zip_params(lvl, wb, strat);
    let mut s = arc.lock().unwrap();
    *s = ZStream::Deflate {
        comp: Box::new(miniz_oxide::deflate::core::CompressorOxide::new(flags)),
        flags,
    };
    known().ok
}

pub(crate) fn zlib_flush(t: u64) -> miniz_oxide::MZFlush {
    use miniz_oxide::MZFlush;
    if t & TAG_MASK == TAG_ATOM {
        match atom_bytes(t) {
            b"sync" => MZFlush::Sync,
            b"full" => MZFlush::Full,
            b"finish" => MZFlush::Finish,
            _ => MZFlush::None,
        }
    } else {
        MZFlush::None
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_deflate(ctx: *mut ProcCtx, z: u64, data: u64, flush: u64) -> u64 {
    use miniz_oxide::{MZFlush, MZStatus};
    let ctx = unsafe { &mut *ctx };
    let mut input = Vec::new();
    if iolist_flatten(data, &mut input).is_err() {
        return raise_badarg(ctx);
    }
    let Some((_, arc)) = zlib_resolve(z) else {
        return raise_badarg(ctx);
    };
    let fl = zlib_flush(flush);
    let mut s = arc.lock().unwrap();
    let ZStream::Deflate { comp, .. } = &mut *s else {
        return raise_badarg(ctx);
    };
    let mut out = Vec::with_capacity(input.len() / 2 + 64);
    let mut scratch = vec![0u8; 32 * 1024];
    let mut inbuf = &input[..];
    loop {
        let res = miniz_oxide::deflate::stream::deflate(comp, inbuf, &mut scratch, fl);
        out.extend_from_slice(&scratch[..res.bytes_written]);
        inbuf = &inbuf[res.bytes_consumed..];
        match res.status {
            Ok(MZStatus::StreamEnd) => break,
            Ok(_) => {
                let filled = res.bytes_written == scratch.len();
                if inbuf.is_empty() && !filled {
                    break;
                }
            }
            Err(_) => return raise_badarg(ctx),
        }
        if fl != MZFlush::Finish && inbuf.is_empty() && res.bytes_written == 0 {
            break;
        }
    }
    drop(s);
    bytes_to_new_bin(ctx, &out)
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_safe_inflate(ctx: *mut ProcCtx, z: u64, data: u64) -> u64 {
    use miniz_oxide::{MZError, MZFlush, MZStatus};
    let ctx = unsafe { &mut *ctx };
    let mut newdata = Vec::new();
    if iolist_flatten(data, &mut newdata).is_err() {
        return raise_badarg(ctx);
    }
    let Some((_, arc)) = zlib_resolve(z) else {
        return raise_zlib(ctx, b"not_initialized");
    };
    const CHUNK: usize = 16 * 1024;
    let mut s = arc.lock().unwrap();
    let ZStream::Inflate {
        state,
        pending,
        ended,
        ..
    } = &mut *s
    else {
        return raise_zlib(ctx, b"not_initialized");
    };
    pending.extend_from_slice(&newdata);
    let mut scratch = vec![0u8; CHUNK];
    let mut written = 0;
    let mut more = false;
    if *ended {
        pending.clear();
    } else {
        let res =
            miniz_oxide::inflate::stream::inflate(state, pending, &mut scratch, MZFlush::None);
        // A buffer error asks for more input.
        if matches!(res.status, Err(e) if e != MZError::Buf) {
            return raise_zlib(ctx, b"data_error");
        }
        written = res.bytes_written;
        pending.drain(..res.bytes_consumed);
        *ended = res.status == Ok(MZStatus::StreamEnd);
        more = if *ended {
            !pending.is_empty()
        } else {
            written == CHUNK
        };
    }
    drop(s);
    let mut roots = Roots::new(ctx);
    let out = roots.push(NIL);
    if written > 0 {
        let bin = bytes_to_new_bin(roots.ctx, &scratch[..written]);
        roots.prepend(out, bin);
    }
    let out = roots.get(out);
    pair_term(roots.ctx, if more { b"continue" } else { b"finished" }, out)
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_reset(ctx: *mut ProcCtx, z: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, arc)) = zlib_resolve(z) else {
        return raise_badarg(ctx);
    };
    let mut s = arc.lock().unwrap();
    match &mut *s {
        ZStream::Inflate {
            state,
            window_bits,
            pending,
            ended,
        } => {
            *ended = false;
            state.reset(miniz_oxide::DataFormat::from_window_bits(*window_bits));
            pending.clear();
        }
        ZStream::Deflate { comp, flags } => {
            *comp = Box::new(miniz_oxide::deflate::core::CompressorOxide::new(*flags));
        }
        ZStream::Idle => {}
    }
    known().ok
}

#[no_mangle]
pub extern "C" fn mana_rt_zlib_end(ctx: *mut ProcCtx, z: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, arc)) = zlib_resolve(z) else {
        return raise_badarg(ctx);
    };
    let old = std::mem::replace(&mut *arc.lock().unwrap(), ZStream::Idle);
    match old {
        ZStream::Inflate { ended: false, .. } => raise_zlib(ctx, b"data_error"),
        ZStream::Idle => raise_zlib(ctx, b"not_initialized"),
        _ => known().ok,
    }
}
