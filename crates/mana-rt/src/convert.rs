use super::*;

pub(crate) fn int_term_digits(t: u64, base: u32) -> Option<String> {
    if t & TAG_MASK == TAG_SMALL {
        return Some(int_digits(t as i64 >> 3, base));
    }
    let (neg, mag) = bignum_parts(t)?;
    let body = if base == 10 {
        bigint::mag_to_decimal(mag)
    } else {
        let mut cur = mag.to_vec();
        let mut out = Vec::new();
        while !cur.is_empty() {
            let (q, r) = bigint::mag_divrem_limb(&cur, base as u64);
            out.push(
                char::from_digit(r as u32, base)
                    .unwrap()
                    .to_ascii_uppercase() as u8,
            );
            cur = q;
        }
        out.reverse();
        String::from_utf8(out).unwrap()
    };
    Some(if neg { format!("-{}", body) } else { body })
}

pub(crate) fn int_digits(v: i64, base: u32) -> String {
    if v == 0 {
        return "0".into();
    }
    let neg = v < 0;
    let mut x = v.unsigned_abs();
    let mut out = Vec::new();
    while x > 0 {
        let d = (x % base as u64) as u32;
        out.push(char::from_digit(d, base).unwrap().to_ascii_uppercase() as u8);
        x /= base as u64;
    }
    if neg {
        out.push(b'-');
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

#[no_mangle]
pub extern "C" fn mana_rt_integer_to_binary(ctx: *mut ProcCtx, t: u64, base: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if !is_int_term(t) || base & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let b = base as i64 >> 3;
    if !(2..=36).contains(&b) {
        return raise_badarg(ctx);
    }
    let s = int_term_digits(t, b as u32).unwrap();
    bytes_to_new_bin(ctx, s.as_bytes())
}

#[no_mangle]
pub extern "C" fn mana_rt_integer_to_list(ctx: *mut ProcCtx, t: u64, base: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if !is_int_term(t) || base & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let b = base as i64 >> 3;
    if !(2..=36).contains(&b) {
        return raise_badarg(ctx);
    }
    let s = int_term_digits(t, b as u32).unwrap();
    bytes_to_charlist(ctx, s.as_bytes())
}

#[no_mangle]
pub extern "C" fn mana_rt_pid_to_list(ctx: *mut ProcCtx, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if pid & 0xF != PID_TAG4 {
        return raise_badarg(ctx);
    }
    let id = pid >> 4;
    let s = format!("<0.{}.0>", id);
    bytes_to_charlist(ctx, s.as_bytes())
}

#[no_mangle]
pub extern "C" fn mana_rt_ref_to_list(ctx: *mut ProcCtx, r: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if r & 0xF != REF_TAG4 {
        return raise_badarg(ctx);
    }
    term_to_charlist(ctx, r)
}

#[no_mangle]
pub extern "C" fn mana_rt_fun_to_list(ctx: *mut ProcCtx, f: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if type_rank(f) != 3 {
        return raise_badarg(ctx);
    }
    term_to_charlist(ctx, f)
}

/// The runtime has no ports, so every argument is wrong.
#[no_mangle]
pub extern "C" fn mana_rt_port_to_list(ctx: *mut ProcCtx, _port: u64) -> u64 {
    raise_badarg(unsafe { &mut *ctx })
}

fn term_to_charlist(ctx: &mut ProcCtx, t: u64) -> u64 {
    utf8_to_codepoint_list(ctx, term_text(t).as_bytes())
}

pub(crate) fn parse_int_term(ctx: &mut ProcCtx, bytes: &[u8], base: u32) -> Option<u64> {
    let s = std::str::from_utf8(bytes).ok()?;
    if let Ok(v) = i64::from_str_radix(s, base) {
        if v >> 60 == 0 || v >> 60 == -1 {
            return Some(((v << 3) as u64) | TAG_SMALL);
        }
    }
    let (neg, digits) = match s.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    if digits.is_empty() {
        return None;
    }
    let mag = if base == 10 {
        bigint::mag_from_decimal(digits.as_bytes())?
    } else {
        let mut acc: Vec<u64> = Vec::new();
        for c in digits.chars() {
            let d = c.to_digit(base)?;
            acc = bigint::mag_add(&bigint::mag_mul(&acc, &[base as u64]), &[d as u64]);
        }
        bigint::normalize(acc)
    };
    Some(make_int_mag(ctx, neg && !mag.is_empty(), &mag))
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_to_integer(ctx: *mut ProcCtx, bin: u64, base: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if bin_parts(bin).is_none() || base & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let b = base as i64 >> 3;
    if !(2..=36).contains(&b) {
        return raise_badarg(ctx);
    }
    let bytes = bin_bytes(ctx, bin).to_vec();
    match parse_int_term(ctx, &bytes, b as u32) {
        Some(t) => t,
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_list_to_integer(ctx: *mut ProcCtx, l: u64, base: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if base & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let b = base as i64 >> 3;
    if !(2..=36).contains(&b) {
        return raise_badarg(ctx);
    }
    let mut bytes = Vec::new();
    let mut cur = l;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK != TAG_SMALL {
            return raise_badarg(ctx);
        }
        bytes.push((h as i64 >> 3) as u8);
        cur = unsafe { *p.add(1) };
    }
    match parse_int_term(ctx, &bytes, b as u32) {
        Some(t) => t,
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_atom_to_list(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if t & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    utf8_to_codepoint_list(ctx, atom_bytes(t))
}

#[no_mangle]
pub extern "C" fn mana_rt_atom_to_binary(ctx: *mut ProcCtx, t: u64, encoding: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if t & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let name = atom_bytes(t);
    match atom_encoding(encoding) {
        Some(AtomEncoding::Utf8) => bytes_to_new_bin(ctx, name),
        Some(AtomEncoding::Latin1) => {
            let latin1: Option<Vec<u8>> = String::from_utf8_lossy(name)
                .chars()
                .map(|c| u8::try_from(c as u32).ok())
                .collect();
            match latin1 {
                Some(b) => bytes_to_new_bin(ctx, &b),
                None => raise_badarg(ctx),
            }
        }
        None => raise_badarg(ctx),
    }
}

enum AtomEncoding {
    Utf8,
    Latin1,
}

fn atom_encoding(t: u64) -> Option<AtomEncoding> {
    if t & TAG_MASK != TAG_ATOM {
        return None;
    }
    match atom_bytes(t) {
        b"utf8" | b"unicode" => Some(AtomEncoding::Utf8),
        b"latin1" => Some(AtomEncoding::Latin1),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_list_to_atom(ctx: *mut ProcCtx, l: u64, existing: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut bytes = Vec::new();
    let mut cur = l;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return raise_badarg(ctx);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        if h & TAG_MASK != TAG_SMALL {
            return raise_badarg(ctx);
        }
        let cp = h as i64 >> 3;
        let Some(c) = u32::try_from(cp).ok().and_then(char::from_u32) else {
            return raise_badarg(ctx);
        };
        let mut buf = [0u8; 4];
        bytes.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        cur = unsafe { *p.add(1) };
    }
    if existing != 0 {
        match atom_lookup(&bytes) {
            Some(a) => a,
            None => raise_badarg(ctx),
        }
    } else {
        atom_intern(&bytes)
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_to_atom(
    ctx: *mut ProcCtx,
    bin: u64,
    encoding: u64,
    existing: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((p, n)) = bin_parts(bin) else {
        return raise_badarg(ctx);
    };
    let bytes = unsafe { std::slice::from_raw_parts(p, n) };
    let name = match atom_encoding(encoding) {
        Some(AtomEncoding::Utf8) => std::str::from_utf8(bytes).ok().map(str::to_owned),
        Some(AtomEncoding::Latin1) => Some(bytes.iter().map(|&b| b as char).collect()),
        None => None,
    };
    let Some(name) = name else {
        return raise_badarg(ctx);
    };
    let bytes = name.as_bytes();
    if existing != 0 {
        match atom_lookup(bytes) {
            Some(a) => a,
            None => raise_badarg(ctx),
        }
    } else {
        atom_intern(bytes)
    }
}
