use super::*;

pub(crate) fn bignum_parts(t: u64) -> Option<(bool, &'static [u64])> {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return None;
    }
    let p = t as *const u64;
    let h = unsafe { *p };
    if h & 0xff != KIND_BIGNUM {
        return None;
    }
    Some((h & 0x100 != 0, unsafe {
        std::slice::from_raw_parts(p.add(1), (h >> 9) as usize)
    }))
}

pub(crate) fn is_int_term(t: u64) -> bool {
    t & TAG_MASK == TAG_SMALL || bignum_parts(t).is_some()
}

pub(crate) fn int_mag(t: u64) -> Option<(bool, Vec<u64>)> {
    if t & TAG_MASK == TAG_SMALL {
        let v = t as i64 >> 3;
        return Some(if v < 0 {
            (true, bigint::normalize(vec![v.unsigned_abs()]))
        } else {
            (false, bigint::normalize(vec![v as u64]))
        });
    }
    bignum_parts(t).map(|(neg, l)| (neg, l.to_vec()))
}

pub(crate) fn make_int_mag(ctx: &mut ProcCtx, negative: bool, mag: &[u64]) -> u64 {
    if mag.is_empty() {
        return TAG_SMALL;
    }
    if mag.len() == 1 {
        let v = mag[0];
        if (!negative && v < (1u64 << 60)) || (negative && v <= 1u64 << 60) {
            let sv = if negative { -(v as i64) } else { v as i64 };
            return ((sv << 3) as u64) | TAG_SMALL;
        }
    }
    let p = alloc_shared(ctx, 1 + mag.len());
    unsafe {
        *p = ((mag.len() as u64) << 9) | ((negative as u64) << 8) | KIND_BIGNUM;
        for (i, &l) in mag.iter().enumerate() {
            *p.add(1 + i) = l;
        }
    }
    p as u64
}

pub(crate) fn make_int_mag_eternal(negative: bool, mag: &[u64]) -> u64 {
    debug_assert!(!mag.is_empty());
    let p = alloc_space(1 + mag.len());
    unsafe {
        *p = ((mag.len() as u64) << 9) | ((negative as u64) << 8) | KIND_BIGNUM;
        for (i, &l) in mag.iter().enumerate() {
            *p.add(1 + i) = l;
        }
    }
    p as u64
}

#[no_mangle]
pub extern "C" fn mana_rt_big_literal(ptr: *const u8, len: u64) -> u64 {
    static TABLE: std::sync::Mutex<Option<std::collections::HashMap<&'static [u8], u64>>> =
        std::sync::Mutex::new(None);
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
    let mut guard = TABLE.lock().unwrap();
    let map = guard.get_or_insert_with(Default::default);
    if let Some(&t) = map.get(bytes) {
        return t;
    }
    let (neg, digits) = match bytes.strip_prefix(b"-") {
        Some(rest) => (true, rest),
        None => (false, bytes),
    };
    let mag = bigint::mag_from_decimal(digits).expect("invalid big literal");
    let t = make_int_mag_eternal(neg, &mag);
    let key: &'static [u8] = Box::leak(bytes.to_vec().into_boxed_slice());
    map.insert(key, t);
    t
}

pub(crate) fn int_cmp_exact(a: u64, b: u64) -> i64 {
    if a & TAG_MASK == TAG_SMALL && b & TAG_MASK == TAG_SMALL {
        let (x, y) = (a as i64 >> 3, b as i64 >> 3);
        return (x > y) as i64 - (x < y) as i64;
    }
    let (na, ma) = int_mag(a).expect("int_cmp_exact: not an integer");
    let (nb, mb) = int_mag(b).expect("int_cmp_exact: not an integer");
    if na != nb {
        return if na { -1 } else { 1 };
    }
    let r = match bigint::mag_cmp(&ma, &mb) {
        std::cmp::Ordering::Less => -1,
        std::cmp::Ordering::Equal => 0,
        std::cmp::Ordering::Greater => 1,
    };
    if na {
        -r
    } else {
        r
    }
}

pub(crate) fn raise_badarith(ctx: &mut ProcCtx) -> u64 {
    ctx.exc_class = atom_error();
    ctx.exc_reason = known().badarith;
    EXC_SENTINEL
}

pub(crate) fn box_float(ctx: &mut ProcCtx, f: f64) -> u64 {
    let p = unsafe {
        if ctx.heap_top.add(2) <= ctx.heap_end {
            let p = ctx.heap_top;
            ctx.heap_top = ctx.heap_top.add(2);
            p
        } else {
            let g = ctx.global;
            let mut old = g.old.lock();
            old.alloc(2, &g.old_used)
        }
    };
    unsafe {
        *p = (1 << 8) | KIND_FLOAT;
        *p.add(1) = f.to_bits();
    }
    p as u64
}

/// The float result of an arithmetic operation. No term holds an infinity or a
/// NaN, so an overflow raises.
pub(crate) fn float_result(ctx: &mut ProcCtx, f: f64) -> u64 {
    if f.is_finite() {
        box_float(ctx, f)
    } else {
        raise_badarith(ctx)
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_float_pat(t: u64, bits: u64) -> u64 {
    if t & TAG_MASK != TAG_BOXED || t == 0 {
        return 0;
    }
    let p = t as *const u64;
    unsafe { (*p & 0xff == KIND_FLOAT && *p.add(1) == bits) as u64 }
}

pub(crate) fn num_of(t: u64) -> Option<(f64, bool)> {
    if t & TAG_MASK == TAG_SMALL {
        return Some(((t as i64 >> 3) as f64, true));
    }
    if t & TAG_MASK == TAG_BOXED && t != 0 {
        let p = t as *const u64;
        if unsafe { *p } & 0xff == KIND_FLOAT {
            return Some((f64::from_bits(unsafe { *p.add(1) }), false));
        }
        if let Some((neg, mag)) = bignum_parts(t) {
            let v = bigint::mag_to_f64(mag);
            return Some((if neg { -v } else { v }, true));
        }
    }
    None
}

pub(crate) fn abort_bignum(what: &str) -> ! {
    eprintln!("mana: TODO(bignum): {}", what);
    std::process::exit(1);
}

pub(crate) fn int_signed_add(na: bool, ma: &[u64], nb: bool, mb: &[u64]) -> (bool, Vec<u64>) {
    if na == nb {
        return (na, bigint::mag_add(ma, mb));
    }
    match bigint::mag_cmp(ma, mb) {
        std::cmp::Ordering::Equal => (false, Vec::new()),
        std::cmp::Ordering::Greater => (na, bigint::mag_sub(ma, mb)),
        std::cmp::Ordering::Less => (nb, bigint::mag_sub(mb, ma)),
    }
}

/// The length in 64-bit words of the largest integer that BEAM shifts to.
const MAX_LIMBS: u64 = 65535;

pub(crate) fn int_arith(ctx: &mut ProcCtx, op: u64, a: u64, b: u64) -> u64 {
    let (na, ma) = int_mag(a).unwrap();
    match op {
        AR_NEG => return make_int_mag(ctx, !na && !ma.is_empty(), &ma),
        AR_ABS => return make_int_mag(ctx, false, &ma),
        AR_BNOT => {
            return if na {
                make_int_mag(ctx, false, &bigint::mag_sub(&ma, &[1]))
            } else {
                make_int_mag(ctx, true, &bigint::mag_add(&ma, &[1]))
            };
        }
        _ => {}
    }
    let (nb, mb) = int_mag(b).unwrap();
    match op {
        AR_ADD => {
            let (n, m) = int_signed_add(na, &ma, nb, &mb);
            make_int_mag(ctx, n, &m)
        }
        AR_SUB => {
            let (n, m) = int_signed_add(na, &ma, !nb && !mb.is_empty(), &mb);
            make_int_mag(ctx, n, &m)
        }
        AR_MUL => {
            let m = bigint::mag_mul(&ma, &mb);
            make_int_mag(ctx, na != nb && !m.is_empty(), &m)
        }
        AR_IDIV | AR_REM => {
            if mb.is_empty() {
                return raise_badarith(ctx);
            }
            let (q, r) = bigint::mag_divrem(&ma, &mb);
            if op == AR_IDIV {
                make_int_mag(ctx, (na != nb) && !q.is_empty(), &q)
            } else {
                make_int_mag(ctx, na && !r.is_empty(), &r)
            }
        }
        AR_FDIV => float_result(ctx, num_val(a) / num_val(b)),
        AR_BAND | AR_BOR | AR_BXOR => {
            if a & TAG_MASK == TAG_SMALL && b & TAG_MASK == TAG_SMALL {
                let (x, y) = (a as i64 >> 3, b as i64 >> 3);
                let r = match op {
                    AR_BAND => x & y,
                    AR_BOR => x | y,
                    _ => x ^ y,
                };
                return ((r << 3) as u64) | TAG_SMALL;
            }
            if na || nb {
                abort_bignum("bit op on a negative bignum (TODO(bignum-bitops))");
            }
            let n = std::cmp::max(ma.len(), mb.len());
            let mut out = Vec::with_capacity(n);
            for i in 0..n {
                let (x, y) = (*ma.get(i).unwrap_or(&0), *mb.get(i).unwrap_or(&0));
                out.push(match op {
                    AR_BAND => x & y,
                    AR_BOR => x | y,
                    _ => x ^ y,
                });
            }
            make_int_mag(ctx, false, &bigint::normalize(out))
        }
        AR_BSL | AR_BSR => {
            // A larger shift gives 0, -1 or system_limit, as this one does.
            let bits = match mb.as_slice() {
                [] => 0,
                [n] => *n,
                _ => u64::MAX,
            };
            if (op == AR_BSL) != nb {
                if ma.is_empty() {
                    return TAG_SMALL;
                }
                if bits / 64 + ma.len() as u64 > MAX_LIMBS {
                    return raise_atom(ctx, b"system_limit");
                }
                let m = bigint::mag_shl(&ma, bits);
                if m.len() as u64 > MAX_LIMBS {
                    return raise_atom(ctx, b"system_limit");
                }
                make_int_mag(ctx, na, &m)
            } else {
                let k = bits;
                if na {
                    let m = bigint::mag_shr(&bigint::mag_sub(&ma, &[1]), k);
                    make_int_mag(ctx, true, &bigint::mag_add(&m, &[1]))
                } else {
                    let m = bigint::mag_shr(&ma, k);
                    make_int_mag(ctx, false, &m)
                }
            }
        }
        _ => raise_badarith(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_arith(ctx: *mut ProcCtx, op: u64, a: u64, b: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let unary = matches!(op, AR_NEG | AR_ABS | AR_BNOT);
    if is_int_term(a) && (unary || is_int_term(b)) {
        return int_arith(ctx, op, a, b);
    }
    if let AR_BAND | AR_BOR | AR_BXOR | AR_BSL | AR_BSR | AR_BNOT = op {
        return raise_badarith(ctx);
    }
    let Some((x, _)) = num_of(a) else {
        return if op == AR_ABS {
            raise_badarg(ctx)
        } else {
            raise_badarith(ctx)
        };
    };
    match op {
        AR_NEG => return box_float(ctx, -x),
        AR_ABS => return box_float(ctx, x.abs()),
        _ => {}
    }
    let Some((y, _)) = num_of(b) else {
        return raise_badarith(ctx);
    };
    match op {
        AR_ADD => float_result(ctx, x + y),
        AR_SUB => float_result(ctx, x - y),
        AR_MUL => float_result(ctx, x * y),
        AR_FDIV => float_result(ctx, x / y),
        _ => raise_badarith(ctx),
    }
}

// The C library, as on BEAM. The standard library has other algorithms for the
// first three, and does not have the last two.
extern "C" {
    fn asinh(x: f64) -> f64;
    fn acosh(x: f64) -> f64;
    fn atanh(x: f64) -> f64;
    fn erf(x: f64) -> f64;
    fn erfc(x: f64) -> f64;
}

#[no_mangle]
pub extern "C" fn mana_rt_math(ctx: *mut ProcCtx, op: u64, a: u64, b: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    // The compiler pads a missing operand with an integer.
    let (Some((x, _)), Some((y, _))) = (num_of(a), num_of(b)) else {
        return raise_badarg(ctx);
    };
    if !x.is_finite() || !y.is_finite() {
        return raise_badarith(ctx);
    }
    let r = match op {
        M_SQRT => x.sqrt(),
        M_POW => x.powf(y),
        M_LOG => x.ln(),
        M_LOG2 => x.log2(),
        M_LOG10 => x.log10(),
        M_EXP => x.exp(),
        M_SIN => x.sin(),
        M_COS => x.cos(),
        M_TAN => x.tan(),
        M_ASIN => x.asin(),
        M_ACOS => x.acos(),
        M_ATAN => x.atan(),
        M_ATAN2 => x.atan2(y),
        M_FMOD => x % y,
        M_PI => std::f64::consts::PI,
        M_TAU => std::f64::consts::TAU,
        M_FLOOR => x.floor(),
        M_CEIL => x.ceil(),
        M_SINH => x.sinh(),
        M_COSH => x.cosh(),
        M_TANH => x.tanh(),
        M_ASINH => unsafe { asinh(x) },
        M_ACOSH => unsafe { acosh(x) },
        M_ATANH => unsafe { atanh(x) },
        M_ERF => unsafe { erf(x) },
        M_ERFC => unsafe { erfc(x) },
        _ => return raise_badarith(ctx),
    };
    float_result(ctx, r)
}

#[no_mangle]
pub extern "C" fn mana_rt_to_float(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match num_of(t) {
        Some((x, true)) if x.is_finite() => box_float(ctx, x),
        Some((_, false)) => t,
        _ => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_f2i(ctx: *mut ProcCtx, mode: u64, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((x, xi)) = num_of(t) else {
        return raise_badarg(ctx);
    };
    if xi {
        return t;
    }
    let r = match mode {
        F2I_TRUNC => x.trunc(),
        F2I_ROUND => x.round(),
        F2I_FLOOR => x.floor(),
        _ => x.ceil(),
    };
    if !r.is_finite() {
        return raise_badarg(ctx);
    }
    let mag = bigint::f64_to_mag(r.abs());
    make_int_mag(ctx, r < 0.0 && !mag.is_empty(), &mag)
}

/// io_lib_format:signbit/1: `"-"` or `[]`.
#[no_mangle]
pub extern "C" fn mana_rt_float_signbit(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match num_of(t) {
        Some((x, false)) if x.is_sign_negative() => bytes_to_charlist(ctx, b"-"),
        Some((_, false)) => NIL,
        _ => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_float_prec(ctx: *mut ProcCtx, t: u64, prec: u64, mode: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((x, is_int)) = num_of(t) else {
        return raise_badarg(ctx);
    };
    if is_int || prec & TAG_MASK != TAG_SMALL {
        return raise_badarg(ctx);
    }
    let p = prec as i64 >> 3;
    if !(0..=15).contains(&p) {
        return raise_badarg(ctx);
    }
    let mode = match mode {
        FLOAT_PREC_ROUND => Rounding::HalfAwayFromZero,
        FLOAT_PREC_CEIL => Rounding::Up,
        _ => Rounding::Down,
    };
    box_float(ctx, round_decimal(x, p as usize, mode))
}

#[derive(Clone, Copy)]
enum Rounding {
    HalfAwayFromZero,
    Up,
    Down,
}

fn round_decimal(x: f64, places: usize, mode: Rounding) -> f64 {
    fixed(x, places, mode).parse().unwrap()
}

/// The exact decimal expansion of `x`, rounded to `places` fractional digits.
fn fixed(x: f64, places: usize, mode: Rounding) -> String {
    // No f64 has more than 1074 fractional digits, so nothing rounds here.
    let exact = format!("{:.1074}", x.abs());
    let point = exact.find('.').unwrap();
    let (kept, rest) = exact.split_at(point + 1 + places);
    let away = match mode {
        Rounding::HalfAwayFromZero => rest.as_bytes()[0] >= b'5',
        Rounding::Up => x > 0.0 && rest.bytes().any(|d| d != b'0'),
        Rounding::Down => x < 0.0 && rest.bytes().any(|d| d != b'0'),
    };
    let mut digits: Vec<u8> = kept.bytes().filter(|&b| b != b'.').collect();
    if away {
        let mut i = digits.len();
        loop {
            if i == 0 {
                digits.insert(0, b'1');
                break;
            }
            i -= 1;
            if digits[i] < b'9' {
                digits[i] += 1;
                break;
            }
            digits[i] = b'0';
        }
    }
    let mut out = String::from_utf8(digits).unwrap();
    if places > 0 {
        out.insert(out.len() - places, '.');
    }
    if x.is_sign_negative() {
        out.insert(0, '-');
    }
    out
}

/// C's `%.{digits}e`.
pub(crate) fn scientific(f: f64, digits: usize) -> String {
    let s = format!("{:.*e}", digits, f);
    match s.split_once('e') {
        Some((mant, exp)) => {
            let (sign, digits) = match exp.strip_prefix('-') {
                Some(d) => ('-', d),
                None => ('+', exp),
            };
            format!("{}e{}{:0>2}", mant, sign, digits)
        }
        None => s,
    }
}

/// The `short` format: the fewest digits that read back as `f`, in the shorter
/// of the decimal and the scientific form. From 2^53 it is always scientific.
pub(crate) fn fmt_float(f: f64) -> String {
    if !f.is_finite() {
        return f.to_string();
    }
    // Rust's own formatter breaks a tie between two shortest candidates the
    // other way than Ryu does.
    let mut buf = ryu::Buffer::new();
    let text = buf.format_finite(f.abs());
    let (mant, exp) = text.split_once('e').unwrap_or((text, "0"));
    let (int, frac) = mant.split_once('.').unwrap_or((mant, ""));
    let all = format!("{int}{frac}");
    let digits = all.trim_start_matches('0');
    let point = int.len() as i32 + exp.parse::<i32>().unwrap();
    let exp = match digits {
        "" => 0,
        _ => point - (all.len() - digits.len()) as i32 - 1,
    };
    let digits = match digits.trim_end_matches('0') {
        "" => "0",
        d => d,
    };
    let (head, tail) = digits.split_at(1);
    let sci = format!("{head}.{}e{exp}", if tail.is_empty() { "0" } else { tail });
    let short = if f.abs() >= 9007199254740992.0 {
        sci
    } else {
        let dec = if exp < 0 {
            format!("0.{}{digits}", "0".repeat(-exp as usize - 1))
        } else if digits.len() > exp as usize + 1 {
            let (int, frac) = digits.split_at(exp as usize + 1);
            format!("{int}.{frac}")
        } else {
            format!("{digits}{}.0", "0".repeat(exp as usize + 1 - digits.len()))
        };
        if sci.len() < dec.len() {
            sci
        } else {
            dec
        }
    };
    if f.is_sign_negative() {
        format!("-{short}")
    } else {
        short
    }
}

enum FloatFormat {
    Short,
    Decimals(i64),
    Scientific(i64),
}

/// The last option that sets a format wins.
fn float_format(opts: u64) -> Option<(FloatFormat, bool)> {
    let (mut format, mut compact) = (FloatFormat::Scientific(20), false);
    let mut cur = opts;
    while cur != NIL {
        if cur & TAG_MASK != TAG_CONS {
            return None;
        }
        let p = (cur & !TAG_MASK) as *const u64;
        let opt = unsafe { *p };
        if opt & TAG_MASK == TAG_ATOM {
            match atom_bytes(opt) {
                b"short" => format = FloatFormat::Short,
                b"compact" => compact = true,
                _ => return None,
            }
        } else {
            let hp = opt as *const u64;
            if type_rank(opt) != 5 || unsafe { *hp } != (2 << 8) | KIND_TUPLE {
                return None;
            }
            let (key, n) = unsafe { (*hp.add(1), *hp.add(2)) };
            if key & TAG_MASK != TAG_ATOM || n & TAG_MASK != TAG_SMALL {
                return None;
            }
            let n = n as i64 >> 3;
            format = match atom_bytes(key) {
                b"decimals" => FloatFormat::Decimals(n),
                b"scientific" => FloatFormat::Scientific(n),
                _ => return None,
            };
        }
        cur = unsafe { *p.add(1) };
    }
    Some((format, compact))
}

/// BEAM writes the text into a buffer of 256 bytes with a final zero, and
/// rejects what does not fit.
const FLOAT_TEXT_MAX: usize = 255;

fn float_text(x: f64, format: FloatFormat, compact: bool) -> Option<String> {
    let mut s = match format {
        FloatFormat::Short => return Some(fmt_float(x)),
        FloatFormat::Decimals(n) => {
            let places = usize::try_from(n).ok().filter(|&n| n < FLOAT_TEXT_MAX)?;
            fixed(x, places, Rounding::HalfAwayFromZero)
        }
        // C reads a negative precision as an absent one, which is 6.
        FloatFormat::Scientific(n) if n < 0 => scientific(x, 6),
        FloatFormat::Scientific(n) => scientific(x, (n as usize).min(FLOAT_TEXT_MAX)),
    };
    if s.len() > FLOAT_TEXT_MAX {
        return None;
    }
    if compact && matches!(format, FloatFormat::Decimals(1..)) {
        s.truncate(s.trim_end_matches('0').len());
        if s.ends_with('.') {
            s.push('0');
        }
    }
    Some(s)
}

#[no_mangle]
pub extern "C" fn mana_rt_float_to_binary(
    ctx: *mut ProcCtx,
    t: u64,
    opts: u64,
    as_list: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let Some((x, false)) = num_of(t) else {
        return raise_badarg(ctx);
    };
    let Some(s) = float_format(opts).and_then(|(f, compact)| float_text(x, f, compact)) else {
        return raise_badarg(ctx);
    };
    if as_list != 0 {
        bytes_to_charlist(ctx, s.as_bytes())
    } else {
        bytes_to_new_bin(ctx, s.as_bytes())
    }
}

/// `[+-]Digits.Digits[e[+-]Digits]`, and nothing else that Rust parses.
fn parse_float(text: &[u8]) -> Option<f64> {
    fn digits(s: &[u8]) -> Option<&[u8]> {
        let n = s.iter().take_while(|b| b.is_ascii_digit()).count();
        (n > 0).then(|| &s[n..])
    }
    fn unsigned(s: &[u8]) -> &[u8] {
        match s {
            [b'+' | b'-', rest @ ..] => rest,
            _ => s,
        }
    }
    let rest = digits(unsigned(text))?.strip_prefix(b".")?;
    match digits(rest)? {
        [] => {}
        [b'e' | b'E', exp @ ..] if digits(unsigned(exp))?.is_empty() => {}
        _ => return None,
    }
    let f: f64 = std::str::from_utf8(text).ok()?.parse().ok()?;
    f.is_finite().then_some(f)
}

#[no_mangle]
pub extern "C" fn mana_rt_binary_to_float(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let parsed = bin_parts(t).and_then(|_| parse_float(bin_bytes(ctx, t)));
    match parsed {
        Some(f) => box_float(ctx, f),
        None => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_list_to_float(ctx: *mut ProcCtx, t: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut text = Vec::new();
    let mut cur = t;
    while cur & TAG_MASK == TAG_CONS {
        let p = (cur & !TAG_MASK) as *const u64;
        let h = unsafe { *p };
        let byte = u8::try_from(h as i64 >> 3).ok();
        let Some(byte) = byte.filter(|_| h & TAG_MASK == TAG_SMALL) else {
            return raise_badarg(ctx);
        };
        text.push(byte);
        cur = unsafe { *p.add(1) };
    }
    match parse_float(&text) {
        Some(f) if cur == NIL => box_float(ctx, f),
        _ => raise_badarg(ctx),
    }
}
