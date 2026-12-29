use super::*;

#[no_mangle]
pub extern "C" fn mana_rt_display(term: u64) {
    let mut out = Vec::new();
    write_term(term, &mut out);
    out.push(b'\n');
    let _ = std::io::stdout().write_all(&out);
}

#[no_mangle]
pub extern "C" fn mana_rt_uncaught(ctx: *mut ProcCtx) -> ! {
    let ctx = unsafe { &*ctx };
    eprintln!(
        "** exception {}: {}",
        term_text(ctx.exc_class),
        term_text(ctx.exc_reason)
    );
    std::process::exit(1);
}

/// Whether `mana_rt_io_put_chars` can write to the device.
/// TODO(io): a file that `file:open/2` returned.
#[no_mangle]
pub extern "C" fn mana_rt_io_is_standard(device: u64) -> u64 {
    (device & TAG_MASK == TAG_ATOM
        && matches!(
            atom_bytes(device),
            b"standard_io" | b"standard_error" | b"user"
        )) as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_io_put_chars(ctx: *mut ProcCtx, device: u64, data: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut out = Vec::new();
    if chardata_flatten(data, &mut out).is_err() || std::str::from_utf8(&out).is_err() {
        return raise_badarg(ctx);
    }
    use std::io::Write;
    let written = if atom_bytes(device) == b"standard_error" {
        std::io::stderr().write_all(&out)
    } else {
        let mut lock = std::io::stdout().lock();
        lock.write_all(&out).and_then(|_| lock.flush())
    };
    if written.is_err() {
        return raise_badarg(ctx);
    }
    known().ok
}

pub(crate) fn chardata_flatten(t: u64, out: &mut Vec<u8>) -> Result<(), ()> {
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
                return chardata_flatten(cur, out);
            }
            return Err(());
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK == TAG_SMALL {
            let cp = h as i64 >> 3;
            let c = u32::try_from(cp).ok().and_then(char::from_u32).ok_or(())?;
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        } else {
            chardata_flatten(h, out)?;
        }
        cur = unsafe { *p.add(1) };
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_unicode_to_nfc_list(ctx: *mut ProcCtx, t: u64) -> u64 {
    use unicode_normalization::UnicodeNormalization;
    let ctx = unsafe { &mut *ctx };
    let mut bytes = Vec::new();
    if chardata_flatten(t, &mut bytes).is_err() {
        return raise_badarg(ctx);
    }
    let Ok(s) = std::str::from_utf8(&bytes) else {
        return raise_badarg(ctx);
    };
    let nfc: String = s.nfc().collect();
    utf8_to_codepoint_list(ctx, nfc.as_bytes())
}

#[no_mangle]
pub extern "C" fn mana_rt_unicode_to_binary(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut out = Vec::new();
    match chardata_flatten(t, &mut out) {
        Ok(()) => bytes_to_new_bin(ctx, &out),
        Err(()) => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_unicode_to_list(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut bytes = Vec::new();
    if chardata_flatten(t, &mut bytes).is_err() {
        return raise_badarg(ctx);
    }
    let Ok(s) = std::str::from_utf8(&bytes) else {
        return raise_badarg(ctx);
    };
    let cps: Vec<u64> = s.chars().map(|c| ((c as u64) << 3) | TAG_SMALL).collect();
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for &cp in cps.iter().rev() {
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = cp;
            *cell.add(1) = fr[2];
        }
        fr[2] = cell as u64 | TAG_CONS;
    }
    ctx.roots_head = saved;
    fr[2]
}

pub(crate) fn bytes_to_charlist(ctx: &mut ProcCtx, bytes: &[u8]) -> u64 {
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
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

pub(crate) fn utf8_to_codepoint_list(ctx: &mut ProcCtx, bytes: &[u8]) -> u64 {
    let s = String::from_utf8_lossy(bytes);
    let cps: Vec<u64> = s.chars().map(|c| ((c as u64) << 3) | TAG_SMALL).collect();
    let saved = ctx.roots_head;
    let mut fr = [0u64, 1, NIL];
    fr[0] = saved;
    ctx.roots_head = fr.as_ptr() as u64;
    for &cp in cps.iter().rev() {
        let cell = alloc_nursery(ctx, 2);
        unsafe {
            *cell = cp;
            *cell.add(1) = fr[2];
        }
        fr[2] = cell as u64 | TAG_CONS;
    }
    ctx.roots_head = saved;
    fr[2]
}

/// `write_term` for a log line. Latin-1 string bytes become U+FFFD.
pub(crate) fn term_text(t: u64) -> String {
    let mut out = Vec::new();
    write_term(t, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

pub(crate) fn write_term(t: u64, out: &mut Vec<u8>) {
    match t & TAG_MASK {
        TAG_SMALL => {
            out.extend_from_slice(((t as i64) >> 3).to_string().as_bytes());
        }
        TAG_ATOM => unsafe {
            let p = (t & !TAG_MASK) as *const u64;
            let len = *p as usize;
            let bytes = std::slice::from_raw_parts(p.add(1) as *const u8, len);
            write_atom(&String::from_utf8_lossy(bytes), out);
        },
        _ if t == NIL => out.extend_from_slice(b"[]"),
        TAG_PID => {
            if t & 0xF == PID_TAG4 {
                out.extend_from_slice(format!("<0.{}.0>", t >> 4).as_bytes());
            } else {
                out.extend_from_slice(format!("#Ref<0.{}>", t >> 4).as_bytes());
            }
        }
        TAG_CONS => {
            if let Some(s) = printable_list(t) {
                out.push(b'"');
                out.extend_from_slice(&s);
                out.push(b'"');
                return;
            }
            out.push(b'[');
            let mut cur = t;
            loop {
                unsafe {
                    let p = (cur & !TAG_MASK) as *const u64;
                    write_term(*p, out);
                    let tail = *p.add(1);
                    if tail == NIL {
                        break;
                    } else if tail & TAG_MASK == TAG_CONS {
                        out.push(b',');
                        cur = tail;
                    } else {
                        out.push(b'|');
                        write_term(tail, out);
                        break;
                    }
                }
            }
            out.push(b']');
        }
        TAG_BOXED => unsafe {
            let p = t as *const u64;
            let header = *p;
            match header & 0xff {
                KIND_TUPLE => {
                    let arity = (header >> 8) as usize;
                    out.push(b'{');
                    for i in 0..arity {
                        if i > 0 {
                            out.push(b',');
                        }
                        write_term(*p.add(1 + i), out);
                    }
                    out.push(b'}');
                }
                KIND_FLOAT => {
                    let f = f64::from_bits(*p.add(1));
                    out.extend_from_slice(scientific(f, 6).as_bytes());
                }
                KIND_FUN => match external_fun(t) {
                    Some((module, name)) => {
                        out.extend_from_slice(b"fun ");
                        write_term(module, out);
                        out.push(b':');
                        write_term(name, out);
                        out.extend_from_slice(format!("/{}", (header >> 8) & 0xff).as_bytes());
                    }
                    None => out.extend_from_slice(b"#Fun<mana>"),
                },
                KIND_MAP => {
                    let n = (header >> 8) as usize;
                    out.extend_from_slice(b"#{");
                    for i in 0..n {
                        if i > 0 {
                            out.push(b',');
                        }
                        write_term(*p.add(1 + i), out);
                        out.extend_from_slice(b"=>");
                        write_term(*p.add(1 + n + i), out);
                    }
                    out.push(b'}');
                }
                KIND_BIGNUM => {
                    let (neg, mag) = bignum_parts(t).unwrap();
                    if neg {
                        out.push(b'-');
                    }
                    out.extend_from_slice(bigint::mag_to_decimal(mag).as_bytes());
                }
                KIND_BIN | KIND_SUBBIN => {
                    let bytes = bin_bytes_unguarded(t);
                    out.extend_from_slice(b"<<");
                    // A binary of printable ASCII bytes prints as a string.
                    // Control characters do not qualify here. This differs
                    // from the rule for charlists.
                    if !bytes.is_empty() && bytes.iter().all(|&b| (0x20..=0x7e).contains(&b)) {
                        out.push(b'"');
                        for &b in bytes {
                            // Only the quote gets an escape. A backslash prints raw.
                            if b == b'"' {
                                out.push(b'\\');
                            }
                            out.push(b);
                        }
                        out.push(b'"');
                    } else {
                        for (i, b) in bytes.iter().enumerate() {
                            if i > 0 {
                                out.push(b',');
                            }
                            out.extend_from_slice(b.to_string().as_bytes());
                        }
                    }
                    out.extend_from_slice(b">>");
                }
                _ => out.extend_from_slice(b"#<unknown-boxed>"),
            }
        },
        _ => out.extend_from_slice(b"#<unknown>"),
    }
}

/// Quotes as `erlang:display/1` does: reserved words stay bare, and Latin-1
/// letters count as letters.
pub(crate) fn write_atom(name: &str, out: &mut Vec<u8>) {
    let lower = |c: char| matches!(c, 'a'..='z' | '\u{df}'..='\u{f6}' | '\u{f8}'..='\u{ff}');
    let word = |c: char| {
        c.is_ascii_alphanumeric()
            || c == '_'
            || matches!(c, '\u{c0}'..='\u{d6}' | '\u{d8}'..='\u{f6}' | '\u{f8}'..='\u{ff}')
    };
    if name.starts_with(lower) && name.chars().all(word) {
        out.extend_from_slice(name.as_bytes());
        return;
    }
    out.push(b'\'');
    for c in name.chars() {
        match c {
            '\'' => out.extend_from_slice(b"\\'"),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\u{b}' => out.extend_from_slice(b"\\v"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            '\0'..='\u{1f}' | '\u{80}'..='\u{9f}' => {
                out.extend_from_slice(format!("\\{:03o}", c as u32).as_bytes())
            }
            _ => out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes()),
        }
    }
    out.push(b'\'');
}

/// The Latin-1 bytes of a list that `erlang:display/1` prints as a string.
/// Only the quote and the newline get an escape.
pub(crate) fn printable_list(t: u64) -> Option<Vec<u8>> {
    let mut s = Vec::new();
    let mut cur = t;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return None;
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK != TAG_SMALL {
            return None;
        }
        match h as i64 >> 3 {
            10 => s.extend_from_slice(b"\\n"),
            c @ (9 | 13 | 32..=126 | 160..=255) => {
                if c == b'"' as i64 {
                    s.push(b'\\');
                }
                s.push(c as u8);
            }
            _ => return None,
        }
        cur = unsafe { *p.add(1) };
    }
    (!s.is_empty()).then_some(s)
}
