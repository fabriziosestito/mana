//! Sub-byte bitstrings are TODO(bitstring).

use super::*;

pub(crate) fn bin_parts(t: u64) -> Option<(*const u8, usize)> {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    let p = t as *const u64;
    let header = unsafe { *p };
    match header & 0xff {
        KIND_BIN => Some((unsafe { p.add(1) } as *const u8, (header >> 8) as usize)),
        KIND_SUBBIN => {
            let parent = unsafe { *p.add(1) };
            let off = unsafe { *p.add(2) } as usize;
            debug_assert!(
                parent & TAG_MASK == TAG_BOXED
                    && unsafe { *(parent as *const u64) } & 0xff == KIND_BIN,
                "sub-binary parent must be a root KIND_BIN"
            );
            let pp = parent as *const u64;
            Some((
                unsafe { (pp.add(1) as *const u8).add(off) },
                (header >> 8) as usize,
            ))
        }
        _ => None,
    }
}

/// The bytes of a binary, or an empty slice for another term. The borrow of
/// `ctx` makes an allocation, which can move the bytes, a compile error.
pub(crate) fn bin_bytes(_ctx: &ProcCtx, t: u64) -> &[u8] {
    unsafe { bin_bytes_unguarded(t) }
}

/// `bin_bytes` for the functions that walk a term without a `ProcCtx`.
///
/// # Safety
/// The caller must not allocate while the slice is live.
pub(crate) unsafe fn bin_bytes_unguarded<'a>(t: u64) -> &'a [u8] {
    match bin_parts(t) {
        Some((p, n)) => unsafe { std::slice::from_raw_parts(p, n) },
        None => &[],
    }
}

pub(crate) fn alloc_bin(ctx: &mut ProcCtx, bytes: usize) -> *mut u64 {
    let words = 1 + bytes.div_ceil(8);
    let p = alloc_nursery(ctx, words);
    unsafe {
        *p = ((bytes as u64) << 8) | KIND_BIN;
        if !bytes.is_multiple_of(8) {
            *p.add(words - 1) = 0;
        }
    }
    p
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_alloc(ctx: *mut ProcCtx, nbytes: u64) -> u64 {
    alloc_bin(unsafe { &mut *ctx }, nbytes as usize) as u64
}

/// A result of this size gets space for the next append.
const MIN_BUFFER_BYTES: usize = 256;

/// A binary of `total` bytes that starts with `first`. The caller writes the rest.
/// Without the free space, a loop that appends to a binary would be quadratic.
#[no_mangle]
pub extern "C" fn mana_rt_bin_append(ctx: *mut ProcCtx, first: u64, total: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let total = total as usize;
    let len = bin_bytes(ctx, first).len();
    if total < MIN_BUFFER_BYTES {
        // No `Roots` here, because it allocates.
        let saved = ctx.roots_head;
        let frame = [saved, 1, first];
        ctx.roots_head = frame.as_ptr() as u64;
        let p = alloc_bin(ctx, total);
        ctx.roots_head = saved;
        let first = unsafe { std::ptr::read_volatile(&frame[2]) };
        let bytes = unsafe { bin_bytes_unguarded(first) };
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(1).cast(), len) };
        return p as u64;
    }
    let mut roots = Roots::new(ctx);
    let first = roots.push(first);
    let (buffer, offset) = match reserve(roots.get(first), total - len) {
        Some((parent, offset)) => (roots.push(parent), offset),
        None => {
            let bytes = 8 + 2 * total;
            let p = alloc_nursery(roots.ctx, 1 + bytes.div_ceil(8));
            let source = unsafe { bin_bytes_unguarded(roots.get(first)) };
            unsafe {
                *p = BIN_BUFFER | ((bytes as u64) << 8) | KIND_BIN;
                *p.add(1) = total as u64;
                std::ptr::copy_nonoverlapping(source.as_ptr(), p.add(2).cast(), len);
            }
            (roots.push(p as u64), 8)
        }
    };
    let sub = alloc_nursery(roots.ctx, 3);
    unsafe {
        *sub = ((total as u64) << 8) | KIND_SUBBIN;
        *sub.add(1) = roots.get(buffer);
        *sub.add(2) = offset;
    }
    sub as u64
}

/// Takes `extra` bytes after `bin` if it ends where the used part of its buffer
/// ends. Two processes can share the buffer, and only one of them gets the bytes.
fn reserve(bin: u64, extra: usize) -> Option<(u64, u64)> {
    let p = bin as *const u64;
    let header = unsafe { *p };
    if header & 0xff != KIND_SUBBIN {
        return None;
    }
    let (parent, offset) = unsafe { (*p.add(1), *p.add(2)) };
    let buffer = parent as *mut u64;
    let buffer_header = unsafe { *buffer };
    if buffer_header & BIN_BUFFER == 0 {
        return None;
    }
    let capacity = ((buffer_header & !BIN_BUFFER) >> 8) - 8;
    let end = offset - 8 + (header >> 8);
    let new_end = end + extra as u64;
    if new_end > capacity {
        return None;
    }
    let used = unsafe { AtomicU64::from_ptr(buffer.add(1)) };
    used.compare_exchange(end, new_end, Ordering::Relaxed, Ordering::Relaxed)
        .ok()?;
    Some((parent, offset))
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_alloc_reason(ctx: *mut ProcCtx, nbytes: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let bytes = nbytes as usize;
    let words = 1 + bytes.div_ceil(8);
    let p = alloc_shared(ctx, words);
    unsafe {
        *p = ((bytes as u64) << 8) | KIND_BIN;
        if words > 1 {
            *p.add(words - 1) = 0;
        }
    }
    p as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_len_check(t: u64, n: u64, at_least: u64) -> u64 {
    match bin_parts(t) {
        Some((_, len)) => {
            (if at_least != 0 {
                len >= n as usize
            } else {
                len == n as usize
            }) as u64
        }
        None => 0,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_read_int(
    ctx: *mut ProcCtx,
    bin: u64,
    off: u64,
    nbytes: u64,
    flags: u64,
) -> u64 {
    let Some((p, len)) = bin_parts(bin) else {
        return EXC_SENTINEL;
    };
    let (off, nbytes) = (off as usize, nbytes as usize);
    if off + nbytes > len {
        return EXC_SENTINEL;
    }
    let (little, signed) = (flags & 1 != 0, flags & 2 != 0);
    if nbytes > 8 {
        let bytes = unsafe { std::slice::from_raw_parts(p.add(off), nbytes) };
        return read_wide_int(unsafe { &mut *ctx }, bytes, little, signed);
    }
    let mut v: u64 = 0;
    unsafe {
        if little {
            for i in (0..nbytes).rev() {
                v = (v << 8) | *p.add(off + i) as u64;
            }
        } else {
            for i in 0..nbytes {
                v = (v << 8) | *p.add(off + i) as u64;
            }
        }
    }
    let mut negative = false;
    if signed && nbytes > 0 {
        let shift = 64 - 8 * nbytes as u32;
        let sv = ((v << shift) as i64) >> shift;
        negative = sv < 0;
        v = sv as u64;
    }
    // The bits that a small integer drops are copies of its sign.
    if v >> 60 == if negative { 0xf } else { 0 } {
        return (v << 3) | TAG_SMALL;
    }
    let mag = if negative { v.wrapping_neg() } else { v };
    make_int_mag(unsafe { &mut *ctx }, negative, &[mag])
}

fn read_wide_int(ctx: &mut ProcCtx, bytes: &[u8], little: bool, signed: bool) -> u64 {
    let mut le = bytes.to_vec();
    if !little {
        le.reverse();
    }
    let negative = signed && le.last().is_some_and(|&b| b >= 0x80);
    if negative {
        negate_le(&mut le);
    }
    make_int_mag(ctx, negative, &bigint::mag_from_bytes_le(&le))
}

/// Negates a little-endian two's complement number.
fn negate_le(le: &mut [u8]) {
    let mut carry = true;
    for b in le {
        (*b, carry) = (!*b).overflowing_add(carry as u8);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_slice(ctx: *mut ProcCtx, bin: u64, off: u64, len: i64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, total)) = bin_parts(bin) else {
        return EXC_SENTINEL;
    };
    let off = off as usize;
    if off > total {
        return EXC_SENTINEL;
    }
    let len = if len == WHOLE_BINARY as i64 {
        total - off
    } else {
        len as usize
    };
    if off + len > total {
        return EXC_SENTINEL;
    }
    if len <= 64 {
        let saved = ctx.roots_head;
        let mut fr = [0u64, 1, bin];
        fr[0] = saved;
        ctx.roots_head = fr.as_ptr() as u64;
        let newp = alloc_bin(ctx, len);
        ctx.roots_head = saved;
        let (p, _) = bin_parts(fr[2]).unwrap();
        unsafe {
            std::ptr::copy_nonoverlapping(p.add(off), newp.add(1) as *mut u8, len);
        }
        return newp as u64;
    }
    let (parent, abs_off) = {
        let p = bin as *const u64;
        if unsafe { *p } & 0xff == KIND_SUBBIN {
            (unsafe { *p.add(1) }, unsafe { *p.add(2) } as usize + off)
        } else {
            (bin, off)
        }
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, parent];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    let vp = alloc_nursery(ctx, 3);
    ctx.roots_head = saved;
    unsafe {
        *vp = ((len as u64) << 8) | KIND_SUBBIN;
        *vp.add(1) = fr[2];
        *vp.add(2) = abs_off as u64;
    }
    vp as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_write_bytes(bin: u64, off: u64, ptr: *const u8, len: u64) {
    let (p, _) = bin_parts(bin).unwrap();
    unsafe {
        std::ptr::copy_nonoverlapping(ptr, (p as *mut u8).add(off as usize), len as usize);
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_match_bytes(bin: u64, off: u64, ptr: *const u8, len: u64) -> u64 {
    let Some((p, total)) = bin_parts(bin) else {
        return 0;
    };
    let (off, len) = (off as usize, len as usize);
    if off + len > total {
        return 0;
    }
    let a = unsafe { std::slice::from_raw_parts(p.add(off), len) };
    let b = unsafe { std::slice::from_raw_parts(ptr, len) };
    (a == b) as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_write_int(
    ctx: *mut ProcCtx,
    bin: u64,
    off: u64,
    val: u64,
    nbytes: u64,
    little: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (p, _) = bin_parts(bin).unwrap();
    let (off, nbytes) = (off as usize, nbytes as usize);
    let out = unsafe { std::slice::from_raw_parts_mut((p as *mut u8).add(off), nbytes) };
    if val & TAG_MASK == TAG_SMALL {
        let v = val as i64 >> 3;
        for (i, b) in out.iter_mut().enumerate() {
            *b = (v >> (8 * i).min(63)) as u8;
        }
    } else if let Some((negative, mag)) = bignum_parts(val) {
        for (i, b) in out.iter_mut().enumerate() {
            *b = mag
                .get(i / 8)
                .map_or(0, |limb| (limb >> (8 * (i % 8))) as u8);
        }
        if negative {
            negate_le(out);
        }
    } else {
        return raise_badarg(ctx);
    }
    if little == 0 {
        out.reverse();
    }
    0
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_write_bin(
    ctx: *mut ProcCtx,
    bin: u64,
    off: u64,
    src: u64,
    len: i64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((sp, sn)) = bin_parts(src) else {
        return raise_badarg(ctx);
    };
    let n = if len == WHOLE_BINARY as i64 {
        sn
    } else if (len as usize) <= sn {
        len as usize
    } else {
        return raise_badarg(ctx);
    };
    let (p, _) = bin_parts(bin).unwrap();
    unsafe {
        std::ptr::copy_nonoverlapping(sp, (p as *mut u8).add(off as usize), n);
    }
    0
}

#[no_mangle]
pub extern "C" fn mana_rt_byte_size(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match bin_parts(t) {
        Some((_, n)) => ((n as u64) << 3) | TAG_SMALL,
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_part(ctx: *mut ProcCtx, bin: u64, pos: u64, len: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, total)) = bin_parts(bin) else {
        return raise_badarg(ctx);
    };
    if pos & TAG_MASK != TAG_SMALL || len & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let (pos, len) = (pos as i64 >> 3, len as i64 >> 3);
    let (start, n) = if len < 0 {
        (pos + len, -len)
    } else {
        (pos, len)
    };
    if start < 0 || n < 0 || (start + n) as usize > total || start as usize > total {
        return raise_badarg(ctx);
    }
    let v = mana_rt_bin_slice(ctx, bin, start as u64, n);
    if v == EXC_SENTINEL {
        return raise_badarg(ctx);
    }
    v
}

#[no_mangle]
pub extern "C" fn mana_rt_list_to_tuple(ctx: *mut ProcCtx, l: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut n = 0usize;
    let mut cur = l;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        n += 1;
        cur = unsafe { *((cur & !TAG_MASK) as *const u64).add(1) };
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, l];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    let t = alloc_nursery(ctx, 1 + n);
    ctx.roots_head = saved;
    unsafe {
        *t = ((n as u64) << 8) | KIND_TUPLE;
        let mut cur = fr[2];
        for i in 0..n {
            let p = (cur & !TAG_MASK) as *const u64;
            *t.add(1 + i) = *p;
            cur = *p.add(1);
        }
    }
    t as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_tuple_to_list(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let ok =
        t & TAG_MASK == TAG_BOXED && t != 0 && unsafe { *(t as *const u64) } & 0xff == KIND_TUPLE;
    if !ok {
        return raise_badarg(ctx);
    }
    let n = (unsafe { *(t as *const u64) } >> 8) as usize;
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, t, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for i in (0..n).rev() {
        let cell = alloc_nursery(ctx, 2);
        let tp = fr[2] as *const u64;
        unsafe {
            *cell = *tp.add(1 + i);
            *cell.add(1) = fr[3];
        }
        fr[3] = cell as u64 | TAG_CONS;
    }
    ctx.roots_head = saved;
    fr[3]
}

#[no_mangle]
pub extern "C" fn mana_rt_split_binary(ctx: *mut ProcCtx, bin: u64, pos: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, total)) = bin_parts(bin) else {
        return raise_badarg(ctx);
    };
    if pos & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let at = pos as i64 >> 3;
    if at < 0 || at as usize > total {
        return raise_badarg(ctx);
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 3, bin, 0, 0];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    fr[3] = mana_rt_bin_slice(ctx, fr[2], 0, at);
    fr[4] = mana_rt_bin_slice(ctx, fr[2], at as u64, WHOLE_BINARY as i64);
    let t = alloc_nursery(ctx, 3);
    unsafe {
        *t = (2 << 8) | KIND_TUPLE;
        *t.add(1) = fr[3];
        *t.add(2) = fr[4];
    }
    ctx.roots_head = saved;
    t as u64
}

/// `first` and `last` are 1-based and inclusive.
#[no_mangle]
pub extern "C" fn mana_rt_binary_to_list3(
    ctx: *mut ProcCtx,
    bin: u64,
    first: u64,
    last: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if bin_parts(bin).is_none() || first & TAG_MASK != TAG_SMALL || last & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let (first, last) = (first as i64 >> 3, last as i64 >> 3);
    let bytes = bin_bytes(ctx, bin);
    if first < 1 || last < first || last > bytes.len() as i64 {
        return raise_badarg(ctx);
    }
    let bytes = bytes[first as usize - 1..last as usize].to_vec();
    bytes_to_charlist(ctx, &bytes)
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_to_list(ctx: *mut ProcCtx, bin: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((_, n)) = bin_parts(bin) else {
        return raise_badarg(ctx);
    };
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, bin, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for i in (0..n).rev() {
        let cell = alloc_nursery(ctx, 2);
        let (p, _) = bin_parts(fr[2]).unwrap();
        unsafe {
            *cell = ((*p.add(i) as u64) << 3) | TAG_SMALL;
            *cell.add(1) = fr[3];
        }
        fr[3] = cell as u64 | TAG_CONS;
    }
    ctx.roots_head = saved;
    fr[3]
}

pub(crate) fn iolist_flatten(t: u64, out: &mut Vec<u8>) -> Result<(), ()> {
    if let Some((p, n)) = bin_parts(t) {
        out.extend_from_slice(unsafe { std::slice::from_raw_parts(p, n) });
        return Ok(());
    }
    let mut cur = t;
    loop {
        if cur == NIL {
            return Ok(());
        }
        if cur & TAG_MASK != TAG_CONS {
            if bin_parts(cur).is_some() {
                return iolist_flatten(cur, out);
            }
            return Err(());
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK == TAG_SMALL {
            let v = h as i64 >> 3;
            if !(0..=255).contains(&v) {
                return Err(());
            }
            out.push(v as u8);
        } else {
            iolist_flatten(h, out)?;
        }
        cur = unsafe { *p.add(1) };
    }
}

pub(crate) fn bytes_to_new_bin(ctx: &mut ProcCtx, bytes: &[u8]) -> u64 {
    let p = alloc_bin(ctx, bytes.len());
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.add(1) as *mut u8, bytes.len());
    }
    p as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_iolist_to_iovec(ctx: *mut ProcCtx, data: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut bytes = Vec::new();
    if iolist_flatten(data, &mut bytes).is_err() {
        return raise_badarg(ctx);
    }
    if bytes.is_empty() {
        return NIL;
    }
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    let bin = bytes_to_new_bin(roots.ctx, &bytes);
    roots.prepend(list, bin);
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_list_to_binary(ctx: *mut ProcCtx, l: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if l != NIL && l & TAG_MASK != TAG_CONS {
        return raise_badarg(ctx);
    }
    let mut out = Vec::new();
    match iolist_flatten(l, &mut out) {
        Ok(()) => bytes_to_new_bin(ctx, &out),
        Err(()) => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_iolist_to_binary(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut out = Vec::new();
    match iolist_flatten(t, &mut out) {
        Ok(()) => bytes_to_new_bin(ctx, &out),
        Err(()) => raise_badarg(ctx),
    }
}

pub(crate) fn pattern_bins(ctx: &ProcCtx, pat: u64) -> Result<Vec<&[u8]>, ()> {
    if bin_parts(pat).is_some() {
        return Ok(vec![bin_bytes(ctx, pat)]);
    }
    let mut out = Vec::new();
    let mut cur = pat;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return Err(());
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if bin_parts(h).is_none() {
            return Err(());
        }
        out.push(bin_bytes(ctx, h));
        cur = unsafe { *p.add(1) };
    }
    if out.is_empty() || out.iter().any(|b| b.is_empty()) {
        return Err(());
    }
    Ok(out)
}

/// The pattern in the result of `binary:compile_pattern/1`, or `pat`.
fn search_pattern(pat: u64) -> u64 {
    match tuple_elems(pat) {
        Some(&[tag, pat]) if tag == atom_intern(b"bm") || tag == atom_intern(b"ac") => pat,
        _ => pat,
    }
}

/// `binary:compile_pattern/1`. The search does not need a compiled form, but
/// code can tell a pattern from a binary by the tuple.
#[no_mangle]
pub extern "C" fn mana_rt_compile_pattern(ctx: *mut ProcCtx, pat: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let tag = match pattern_bins(ctx, pat).as_deref() {
        Err(()) | Ok([[]]) => return raise_badarg(ctx),
        Ok([_]) => b"bm",
        Ok(_) => b"ac",
    };
    pair_term(ctx, tag, pat)
}

pub(crate) fn bin_search(hay: &[u8], pats: &[&[u8]], from: usize) -> Option<(usize, usize)> {
    if let [p] = pats {
        if p.is_empty() {
            return None;
        }
        let mut i = from;
        while i + p.len() <= hay.len() {
            let Some(k) = hay[i..].iter().position(|&b| b == p[0]) else {
                return None;
            };
            i += k;
            if hay[i..].starts_with(p) {
                return Some((i, p.len()));
            }
            i += 1;
        }
        return None;
    }
    for i in from..hay.len() {
        let mut best = 0usize;
        for p in pats {
            if p.len() > best && hay[i..].starts_with(p) {
                best = p.len();
            }
        }
        if best > 0 {
            return Some((i, best));
        }
    }
    None
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_split(ctx: *mut ProcCtx, bin: u64, pat: u64, opts: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if bin_parts(bin).is_none() {
        return raise_badarg(ctx);
    }
    let (mut global, mut trim, mut trim_all) = (false, false, false);
    let size = bin_parts(bin).unwrap().1;
    let mut scope = 0..size;
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        cur = unsafe { *p.add(1) };
        if opt & TAG_MASK != TAG_ATOM {
            match scope_option(opt, size) {
                Some(s) => scope = s,
                None => return raise_badarg(ctx),
            }
            continue;
        }
        match atom_bytes(opt) {
            b"global" => global = true,
            b"trim" => trim = true,
            b"trim_all" => trim_all = true,
            _ => return raise_badarg(ctx),
        }
    }
    let Ok(pats) = pattern_bins(ctx, search_pattern(pat)) else {
        return raise_badarg(ctx);
    };
    let hay = bin_bytes(ctx, bin);
    let mut parts: Vec<(usize, usize)> = Vec::new();
    let mut start = 0usize;
    loop {
        match bin_search(&hay[..scope.end], &pats, start.max(scope.start)) {
            Some((at, len)) => {
                parts.push((start, at - start));
                start = at + len;
                if !global {
                    break;
                }
            }
            None => break,
        }
    }
    parts.push((start, hay.len() - start));
    if trim_all {
        parts.retain(|&(_, l)| l != 0);
    } else if trim {
        while parts.last().is_some_and(|&(_, l)| l == 0) {
            parts.pop();
        }
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 3, bin, NIL, 0];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for &(off, len) in parts.iter().rev() {
        fr[4] = mana_rt_bin_slice(ctx, fr[2], off as u64, len as i64);
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = fr[4];
            *cell.add(1) = fr[3];
        }
        fr[3] = cell as u64 | TAG_CONS;
        fr[4] = 0;
    }
    ctx.roots_head = saved;
    fr[3]
}

/// The byte range of `{scope, {Start, Length}}`. A negative length counts back
/// from the start.
fn scope_option(opt: u64, size: usize) -> Option<std::ops::Range<usize>> {
    let &[tag, part] = tuple_elems(opt)? else {
        return None;
    };
    if tag & TAG_MASK != TAG_ATOM || atom_bytes(tag) != b"scope" {
        return None;
    }
    let &[start, len] = tuple_elems(part)? else {
        return None;
    };
    if start & TAG_MASK != TAG_SMALL || len & TAG_MASK != TAG_SMALL {
        return None;
    }
    let (start, len) = (start as i64 >> 3, len as i64 >> 3);
    let (a, b) = (start.min(start + len), start.max(start + len));
    (a >= 0 && b <= size as i64).then_some(a as usize..b as usize)
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_match(
    ctx: *mut ProcCtx,
    bin: u64,
    pat: u64,
    opts: u64,
    mode: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if bin_parts(bin).is_none() {
        return raise_badarg(ctx);
    }
    let size = bin_parts(bin).unwrap().1;
    let mut scope = 0..size;
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let Some(s) = scope_option(unsafe { *p }, size) else {
            return raise_badarg(ctx);
        };
        cur = unsafe { *p.add(1) };
        scope = s;
    }
    let Ok(pats) = pattern_bins(ctx, search_pattern(pat)) else {
        return raise_badarg(ctx);
    };
    let hay = &bin_bytes(ctx, bin)[..scope.end];
    fn mk_pair(ctx: &mut ProcCtx, at: usize, len: usize) -> u64 {
        let t = alloc_nursery(ctx, 3);
        unsafe {
            *t = (2 << 8) | KIND_TUPLE;
            *t.add(1) = ((at as u64) << 3) | TAG_SMALL;
            *t.add(2) = ((len as u64) << 3) | TAG_SMALL;
        }
        t as u64
    }
    if mode == BIN_MATCH_FIRST {
        return match bin_search(hay, &pats, scope.start) {
            Some((at, len)) => mk_pair(ctx, at, len),
            None => find_atom("nomatch").expect("nomatch atom compiled in"),
        };
    }
    let mut hits = Vec::new();
    let mut start = scope.start;
    while let Some((at, len)) = bin_search(hay, &pats, start) {
        hits.push((at, len));
        start = at + len;
    }
    let saved = ctx.roots_head;
    let mut fr = [0u64, 2, NIL, 0];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for &(at, len) in hits.iter().rev() {
        fr[3] = mk_pair(ctx, at, len);
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = fr[3];
            *cell.add(1) = fr[2];
        }
        fr[2] = cell as u64 | TAG_CONS;
        fr[3] = 0;
    }
    ctx.roots_head = saved;
    fr[2]
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_copy(ctx: *mut ProcCtx, bin: u64, n: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if bin_parts(bin).is_none() || n & TAG_MASK != TAG_SMALL || (n as i64 >> 3) < 0 {
        return raise_badarg(ctx);
    }
    let count = (n as i64 >> 3) as usize;
    let bytes: Vec<u8> = bin_bytes(ctx, bin).repeat(count);
    bytes_to_new_bin(ctx, &bytes)
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_at(ctx: *mut ProcCtx, bin: u64, pos: u64, last: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((p, len)) = bin_parts(bin) else {
        return raise_badarg(ctx);
    };
    if len == 0 {
        return raise_badarg(ctx);
    }
    let i = if last != 0 {
        len - 1
    } else {
        if pos & TAG_MASK != TAG_SMALL || (pos as i64 >> 3) < 0 {
            return raise_badarg(ctx);
        }
        (pos as i64 >> 3) as usize
    };
    if i >= len {
        return raise_badarg(ctx);
    }
    let b = unsafe { *p.add(i) };
    ((b as u64) << 3) | TAG_SMALL
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_encode_unsigned(ctx: *mut ProcCtx, n: u64, endian: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (Some((false, mag)), Some(little)) = (int_mag(n), is_little_endian(endian)) else {
        return raise_badarg(ctx);
    };
    let mut bytes = bigint::mag_to_bytes_le(&mag);
    if bytes.is_empty() {
        bytes.push(0);
    }
    if !little {
        bytes.reverse();
    }
    bytes_to_new_bin(ctx, &bytes)
}

/// `big` or `little`. An `endian` of 0 is the default, `big`.
fn is_little_endian(endian: u64) -> Option<bool> {
    match endian {
        0 => Some(false),
        t if t == atom_intern(b"big") => Some(false),
        t if t == atom_intern(b"little") => Some(true),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_decode_unsigned(ctx: *mut ProcCtx, bin: u64, endian: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let (Some(_), Some(is_little)) = (bin_parts(bin), is_little_endian(endian)) else {
        return raise_badarg(ctx);
    };
    let bytes = bin_bytes(ctx, bin).to_vec();
    let le: Vec<u8> = if is_little {
        bytes
    } else {
        bytes.iter().rev().copied().collect()
    };
    let mag = bigint::mag_from_bytes_le(&le);
    make_int_mag(ctx, false, &mag)
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_lcp(ctx: *mut ProcCtx, list: u64, suffix: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if list & TAG_MASK != TAG_CONS {
        return raise_badarg(ctx);
    }
    let Ok(bins) = pattern_bins(ctx, list) else {
        return raise_badarg(ctx);
    };
    let mut common = usize::MAX;
    let first = bins[0];
    for b in &bins {
        let mut n = 0;
        let max = first.len().min(b.len());
        while n < max {
            let (x, y) = if suffix != 0 {
                (first[first.len() - 1 - n], b[b.len() - 1 - n])
            } else {
                (first[n], b[n])
            };
            if x != y {
                break;
            }
            n += 1;
        }
        common = common.min(n);
    }
    ((common as u64) << 3) | TAG_SMALL
}

/// `binary:part/2` and `erlang:binary_part/2`. `part` is `{Start, Length}`.
#[no_mangle]
pub extern "C" fn mana_rt_binary_part2(ctx: *mut ProcCtx, bin: u64, part: u64) -> u64 {
    match tuple_elems(part) {
        Some(&[pos, len]) => mana_rt_binary_part(ctx, bin, pos, len),
        _ => raise_badarg(unsafe { &mut *ctx }),
    }
}
