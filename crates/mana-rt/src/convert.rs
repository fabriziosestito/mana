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

/// The process of the text `<0.N.0>`. No pid has another node or serial here.
fn parse_pid(text: &[u8]) -> Option<usize> {
    let number = |field: &[u8]| -> Option<usize> {
        if field.is_empty() || !field.iter().all(u8::is_ascii_digit) {
            return None;
        }
        std::str::from_utf8(field).ok()?.parse().ok()
    };
    let text = text.strip_prefix(b"<")?.strip_suffix(b">")?;
    let mut fields = text.split(|&b| b == b'.').map(number);
    match (
        fields.next()?,
        fields.next()?,
        fields.next()?,
        fields.next(),
    ) {
        (Some(0), Some(id), Some(0), None) => Some(id).filter(|id| id >> 59 == 0),
        _ => None,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_list_to_pid(ctx: *mut ProcCtx, list: u64) -> u64 {
    let chars = list_items(list).unwrap_or_default();
    let byte = |c| small_int(c).and_then(|c| u8::try_from(c).ok());
    let text: Option<Vec<u8>> = chars.into_iter().map(byte).collect();
    match text.as_deref().and_then(parse_pid) {
        Some(id) => make_pid(id),
        None => raise_badarg(unsafe { &mut *ctx }),
    }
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

/// The atom with the given characters, where `None` is not a character. The
/// limit applies before the characters after it are looked at.
fn atom_from_chars(
    ctx: &mut ProcCtx,
    chars: impl Iterator<Item = Option<char>>,
    existing: bool,
) -> u64 {
    let mut name = String::new();
    for (i, c) in chars.enumerate() {
        if i == ATOM_MAX_CHARS {
            if existing {
                return raise_badarg(ctx);
            }
            ctx.exc_class = atom_error();
            ctx.exc_reason = atom_intern(b"system_limit");
            return EXC_SENTINEL;
        }
        let Some(c) = c else {
            return raise_badarg(ctx);
        };
        name.push(c);
    }
    if !existing {
        return atom_intern(name.as_bytes());
    }
    match atom_lookup(name.as_bytes()) {
        Some(a) => a,
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_list_to_atom(ctx: *mut ProcCtx, l: u64, existing: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut cur = l;
    let chars = std::iter::from_fn(|| {
        if cur == NIL {
            return None;
        }
        if cur & TAG_MASK != TAG_CONS {
            return Some(None);
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        cur = unsafe { *p.add(1) };
        let cp = u32::try_from(h as i64 >> 3).ok();
        Some(
            cp.filter(|_| h & TAG_MASK == TAG_SMALL)
                .and_then(char::from_u32),
        )
    });
    atom_from_chars(ctx, chars, existing != 0)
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
    match atom_encoding(encoding) {
        Some(AtomEncoding::Utf8) => {
            let mut chunks = bytes.utf8_chunks();
            let chars = chunks.by_ref().flat_map(|c| {
                let bad = (!c.invalid().is_empty()).then_some(None);
                c.valid().chars().map(Some).chain(bad)
            });
            atom_from_chars(ctx, chars, existing != 0)
        }
        Some(AtomEncoding::Latin1) => {
            atom_from_chars(ctx, bytes.iter().map(|&b| Some(b as char)), existing != 0)
        }
        None => raise_badarg(ctx),
    }
}

/// The bytes at the start of a list, up to the first element that is not one,
/// and the lists that start at each of them and after the last.
fn list_prefix(list: u64) -> (Vec<u8>, Vec<u64>) {
    let mut bytes = Vec::new();
    let mut tails = vec![list];
    let mut cur = list;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let Some(b) = small_int(unsafe { *p }).and_then(|c| u8::try_from(c).ok()) else {
            break;
        };
        bytes.push(b);
        cur = unsafe { *p.add(1) };
        tails.push(cur);
    }
    (bytes, tails)
}

fn digits_len(bytes: &[u8], base: u32) -> usize {
    let is_digit = |b: &&u8| (**b as char).is_digit(base);
    bytes.iter().take_while(is_digit).count()
}

fn sign_len(bytes: &[u8]) -> usize {
    matches!(bytes.first(), Some(b'+' | b'-')) as usize
}

/// `erts_internal:list_to_integer/2`: `{Integer, Rest}`, or an atom.
#[no_mangle]
pub extern "C" fn mana_rt_scan_integer(ctx: *mut ProcCtx, list: u64, base: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some(base) = small_int(base).filter(|b| (2..=36).contains(b)) else {
        return known().badarg;
    };
    if list != NIL && list & TAG_MASK != TAG_CONS {
        return atom_intern(b"not_a_list");
    }
    let (bytes, tails) = list_prefix(list);
    let sign = sign_len(&bytes);
    let digits = digits_len(&bytes[sign..], base as u32);
    if digits == 0 {
        return atom_intern(b"no_integer");
    }
    let end = sign + digits;
    let Some(int) = parse_int_term(ctx, &bytes[..end], base as u32) else {
        return atom_intern(b"no_integer");
    };
    tuple_term(ctx, &[int, tails[end]])
}

/// The length of the float at the start of `bytes`, or 0.
fn float_len(bytes: &[u8]) -> usize {
    let digits = |from: usize| digits_len(&bytes[from..], 10);
    let sign = sign_len(bytes);
    let whole = digits(sign);
    let point = sign + whole;
    if whole == 0 || !matches!(bytes.get(point), Some(b'.' | b',')) {
        return 0;
    }
    let fraction = digits(point + 1);
    if fraction == 0 {
        return 0;
    }
    let end = point + 1 + fraction;
    if !matches!(bytes.get(end), Some(b'e' | b'E')) {
        return end;
    }
    let exponent = end + 1 + sign_len(&bytes[end + 1..]);
    match digits(exponent) {
        0 => end,
        n => exponent + n,
    }
}

/// `string:list_to_float/1`: `{Float, Rest}` or `{error, Reason}`.
#[no_mangle]
pub extern "C" fn mana_rt_scan_float(ctx: *mut ProcCtx, list: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if list != NIL && list & TAG_MASK != TAG_CONS {
        return pair_term(ctx, b"error", atom_intern(b"not_a_list"));
    }
    let (bytes, tails) = list_prefix(list);
    let end = float_len(&bytes);
    let text = String::from_utf8_lossy(&bytes[..end]).replace(',', ".");
    match text.parse::<f64>() {
        Ok(f) if f.is_finite() => {
            let f = box_float(ctx, f);
            tuple_term(ctx, &[f, tails[end]])
        }
        _ => pair_term(ctx, b"error", atom_intern(b"no_float")),
    }
}

/// `Float.ratio/1`: the numerator and the positive denominator in lowest terms.
#[no_mangle]
pub extern "C" fn mana_rt_float_ratio(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((x, false)) = num_of(t) else {
        ctx.exc_class = atom_error();
        ctx.exc_reason = atom_intern(b"function_clause");
        return EXC_SENTINEL;
    };
    let bits = x.to_bits();
    let biased = (bits >> 52 & 0x7ff) as i32;
    let fraction = bits & ((1 << 52) - 1);
    let (mantissa, exponent) = match biased {
        0 => (fraction, -1074),
        _ => (fraction | 1 << 52, biased - 1075),
    };
    let power = |n: i32| {
        let mut limbs = vec![0u64; n as usize / 64 + 1];
        limbs[n as usize / 64] = 1 << (n % 64);
        limbs
    };
    let shift = if mantissa == 0 {
        0
    } else {
        mantissa.trailing_zeros() as i32
    };
    let (mantissa, exponent) = (bigint::normalize(vec![mantissa >> shift]), exponent + shift);
    let (num, den) = if mantissa.is_empty() {
        (mantissa, vec![1])
    } else if exponent >= 0 {
        (bigint::mag_mul(&mantissa, &power(exponent)), vec![1])
    } else {
        (mantissa, power(-exponent))
    };
    let num = make_int_mag(ctx, x < 0.0, &bigint::normalize(num));
    let den = make_int_mag(ctx, false, &bigint::normalize(den));
    tuple_term(ctx, &[num, den])
}
