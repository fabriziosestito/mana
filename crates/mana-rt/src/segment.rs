//! The segments of a binary that hold a float or a code point.

use super::*;

/// The most bytes of a code point.
const CODE_POINT_BYTES: usize = 4;

/// Writes `bytes` at the bit `off` of a binary under construction.
fn write_segment(bin: u64, off: u64, bytes: &[u8]) {
    mana_rt_bin_write_bytes(bin, off, bytes.as_ptr(), bytes.len() as u64);
}

fn code_point(t: u64) -> Option<char> {
    char::from_u32(u32::try_from(small_int(t)?).ok()?)
}

/// The number of bits of the code point `cp` in units of `width` bits, or 0 for a
/// term that is no code point.
#[no_mangle]
pub extern "C" fn mana_rt_utf_bits(cp: u64, width: u64) -> u64 {
    code_point(cp).map_or(0, |c| 8 * utf_bytes(c, width) as u64)
}

fn utf_bytes(c: char, width: u64) -> usize {
    match width {
        8 => c.len_utf8(),
        16 => 2 * c.len_utf16(),
        _ => 4,
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_write_utf(
    bin: u64,
    off: u64,
    cp: u64,
    width: u64,
    little: u64,
) -> u64 {
    let c = code_point(cp).expect("a code point with a width");
    let mut bytes = [0; CODE_POINT_BYTES];
    let out = &mut bytes[..utf_bytes(c, width)];
    let little = little != 0;
    match width {
        8 => {
            c.encode_utf8(out);
        }
        16 => {
            let mut units = [0; 2];
            for (unit, out) in c.encode_utf16(&mut units).iter().zip(out.chunks_mut(2)) {
                out.copy_from_slice(&match little {
                    true => unit.to_le_bytes(),
                    false => unit.to_be_bytes(),
                });
            }
        }
        _ => out.copy_from_slice(&match little {
            true => (c as u32).to_le_bytes(),
            false => (c as u32).to_be_bytes(),
        }),
    }
    write_segment(bin, off, out);
    0
}

/// The code point at `off` in the low 32 bits and its number of bits above them,
/// or -1.
#[no_mangle]
pub extern "C" fn mana_rt_bin_read_utf(bin: u64, off: u64, width: u64, little: u64) -> i64 {
    // Nothing allocates while the slice is live.
    let all = unsafe { bin_bytes_unguarded(bin) };
    let off = off as usize;
    let mut moved = [0; CODE_POINT_BYTES];
    let bytes = if off.is_multiple_of(8) {
        &all[off / 8..]
    } else {
        let nbytes = ((8 * all.len() - off) / 8).min(CODE_POINT_BYTES);
        unsafe { copy_bits(moved.as_mut_ptr(), 0, all.as_ptr(), off, 8 * nbytes) };
        &moved[..nbytes]
    };
    let little = little != 0;
    let c = match width {
        8 => read_utf8(bytes),
        16 => read_utf16(bytes, little),
        _ => bytes.first_chunk().and_then(|&word| {
            char::from_u32(match little {
                true => u32::from_le_bytes(word),
                false => u32::from_be_bytes(word),
            })
        }),
    };
    c.map_or(-1, |c| {
        let nbits = 8 * utf_bytes(c, width);
        ((nbits as i64) << 32) | c as i64
    })
}

fn read_utf8(bytes: &[u8]) -> Option<char> {
    let nbytes = match bytes.first()? {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => return None,
    };
    std::str::from_utf8(bytes.get(..nbytes)?)
        .ok()?
        .chars()
        .next()
}

fn read_utf16(bytes: &[u8], little: bool) -> Option<char> {
    let units = bytes.chunks_exact(2).take(2).map(|unit| {
        let unit = [unit[0], unit[1]];
        match little {
            true => u16::from_le_bytes(unit),
            false => u16::from_be_bytes(unit),
        }
    });
    char::decode_utf16(units).next()?.ok()
}

/// The number of bits of a float segment that a program builds, as a small
/// integer.
#[no_mangle]
pub extern "C" fn mana_rt_float_segment_bits(ctx: *mut ProcCtx, size: u64, unit: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match mana_rt_float_segment_match(size, unit) {
        nbits @ 1.. => (nbits as u64) << 3 | TAG_SMALL,
        // No memory holds this size, which counts before the check of the size.
        _ if positive_int(size) && small_int(size).is_none_or(|size| size >= 1 << 58) => {
            raise_atom(ctx, b"system_limit")
        }
        _ => raise_badarg(ctx),
    }
}

fn positive_int(t: u64) -> bool {
    int_mag(t).is_some_and(|(negative, _)| !negative)
}

/// The number of bits of a float segment in a pattern, or -1 for a size that
/// matches nothing.
#[no_mangle]
pub extern "C" fn mana_rt_float_segment_match(size: u64, unit: u64) -> i64 {
    match small_int(size).and_then(|size| size.checked_mul(unit as i64)) {
        Some(bits @ (0 | 16 | 32 | 64)) => bits,
        _ => -1,
    }
}

/// The float at `off`, or the sentinel. An empty segment is 0.0 on BEAM.
#[no_mangle]
pub extern "C" fn mana_rt_bin_read_float(
    ctx: *mut ProcCtx,
    bin: u64,
    off: u64,
    nbits: u64,
    little: u64,
) -> u64 {
    let Some((p, _)) = bin_parts(bin).filter(|&(_, len)| off + nbits <= 8 * len as u64) else {
        return EXC_SENTINEL;
    };
    let mut bits = unsafe { read_bits(p, off as usize, nbits as usize) };
    if little != 0 && nbits > 0 {
        bits = bits.swap_bytes() >> (64 - nbits);
    }
    let x = match nbits {
        16 => f16_to_f64(bits as u16),
        32 => f32::from_bits(bits as u32) as f64,
        _ => f64::from_bits(bits),
    };
    if !x.is_finite() {
        return EXC_SENTINEL;
    }
    box_float(unsafe { &mut *ctx }, x)
}

/// A float that is too large for the segment becomes an infinity, as on BEAM.
#[no_mangle]
pub extern "C" fn mana_rt_bin_write_float(
    ctx: *mut ProcCtx,
    bin: u64,
    off: u64,
    val: u64,
    nbits: u64,
    little: u64,
) -> u64 {
    let Some((x, _)) = num_of(val).filter(|(x, _)| x.is_finite()) else {
        return raise_badarg(unsafe { &mut *ctx });
    };
    let bits = match nbits {
        16 => f16_bits(x) as u64,
        32 => (x as f32).to_bits() as u64,
        _ => x.to_bits(),
    };
    let mut bytes = bits.to_le_bytes();
    let bytes = &mut bytes[..nbits as usize / 8];
    if little == 0 {
        bytes.reverse();
    }
    write_segment(bin, off, bytes);
    0
}

const F16_INFINITY: u16 = 0x7c00;

fn f16_to_f64(bits: u16) -> f64 {
    let fraction = (bits & 0x3ff) as f64;
    let magnitude = match (bits & F16_INFINITY) >> 10 {
        0 => fraction * 2f64.powi(-24),
        31 => f64::INFINITY,
        exponent => (1024.0 + fraction) * 2f64.powi(exponent as i32 - 25),
    };
    if bits >> 15 != 0 {
        -magnitude
    } else {
        magnitude
    }
}

/// Rounds once, to the nearest value and to the even one of two.
fn f16_bits(x: f64) -> u16 {
    let sign = ((x.to_bits() >> 48) & 0x8000) as u16;
    let x = x.abs();
    let exponent = (x.to_bits() >> 52) as i32 - 1023;
    let magnitude = if exponent < -14 {
        (x * 2f64.powi(24)).round_ties_even() as u16
    } else if exponent > 15 {
        F16_INFINITY
    } else {
        // A fraction that rounds up to 2048 carries into the exponent.
        let fraction = (x * 2f64.powi(10 - exponent)).round_ties_even() as u16;
        ((exponent + 14) as u16) * 1024 + fraction
    };
    sign | magnitude
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg_attr(miri, ignore = "slow")]
    fn every_f16_survives_a_round_trip() {
        for bits in 0..=u16::MAX {
            let x = f16_to_f64(bits);
            if x.is_finite() {
                assert_eq!(f16_bits(x), bits);
            }
        }
    }

    #[test]
    fn f16_rounds_to_even() {
        let step = 2f64.powi(-10);
        assert_eq!(f16_bits(1.0 + step / 2.0), 0x3c00);
        assert_eq!(f16_bits(1.0 + step / 2.0 + 2f64.powi(-40)), 0x3c01);
        assert_eq!(f16_bits(1.0 + step * 1.5), 0x3c02);
        assert_eq!(f16_bits(65519.9), 0x7bff);
        assert_eq!(f16_bits(65520.0), F16_INFINITY);
    }
}
