//! The segments of a binary that hold a float or a code point.

use super::*;

/// The bytes of a segment from `off` to the end of the binary.
fn bytes_from<'a>(bin: u64, off: u64) -> Option<&'a [u8]> {
    // Nothing allocates while the slice is live.
    unsafe { bin_bytes_unguarded(bin) }.get(off as usize..)
}

/// The place of a segment in a binary that no other code has seen yet.
unsafe fn segment_mut<'a>(bin: u64, off: u64, nbytes: usize) -> &'a mut [u8] {
    let (p, _) = bin_parts(bin).expect("the binary under construction");
    unsafe { std::slice::from_raw_parts_mut((p as *mut u8).add(off as usize), nbytes) }
}

fn code_point(t: u64) -> Option<char> {
    char::from_u32(u32::try_from(small_int(t)?).ok()?)
}

/// The number of bytes of the code point `cp` in units of `width` bits, or 0 for a
/// term that is no code point.
#[no_mangle]
pub extern "C" fn mana_rt_utf_bytes(cp: u64, width: u64) -> u64 {
    code_point(cp).map_or(0, |c| match width {
        8 => c.len_utf8() as u64,
        16 => 2 * c.len_utf16() as u64,
        _ => 4,
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_bin_write_utf(
    bin: u64,
    off: u64,
    cp: u64,
    width: u64,
    little: u64,
) -> u64 {
    let nbytes = mana_rt_utf_bytes(cp, width);
    let c = code_point(cp).expect("a code point with a width");
    let out = unsafe { segment_mut(bin, off, nbytes as usize) };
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
    nbytes
}

/// The code point at `off` in the low 32 bits and its number of bytes above them,
/// or -1.
#[no_mangle]
pub extern "C" fn mana_rt_bin_read_utf(bin: u64, off: u64, width: u64, little: u64) -> i64 {
    let Some(bytes) = bytes_from(bin, off) else {
        return -1;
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
        let nbytes = match width {
            8 => c.len_utf8(),
            16 => 2 * c.len_utf16(),
            _ => 4,
        };
        ((nbytes as i64) << 32) | c as i64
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

/// The number of bytes of a float segment that a program builds, as a small
/// integer.
#[no_mangle]
pub extern "C" fn mana_rt_float_segment_bytes(ctx: *mut ProcCtx, size: u64, unit: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match mana_rt_float_segment_match(size, unit) {
        nbytes @ 1.. => (nbytes as u64) << 3 | TAG_SMALL,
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

/// The number of bytes of a float segment in a pattern, or -1 for a size that
/// matches nothing.
#[no_mangle]
pub extern "C" fn mana_rt_float_segment_match(size: u64, unit: u64) -> i64 {
    match small_int(size).and_then(|size| size.checked_mul(unit as i64)) {
        Some(bits @ (0 | 16 | 32 | 64)) => bits / 8,
        _ => -1,
    }
}

/// The float at `off`, or the sentinel. An empty segment is 0.0 on BEAM.
#[no_mangle]
pub extern "C" fn mana_rt_bin_read_float(
    ctx: *mut ProcCtx,
    bin: u64,
    off: u64,
    nbytes: u64,
    little: u64,
) -> u64 {
    let Some(segment) = bytes_from(bin, off).and_then(|b| b.get(..nbytes as usize)) else {
        return EXC_SENTINEL;
    };
    let mut bits = 0;
    let push = |byte: &u8| bits = bits << 8 | *byte as u64;
    if little != 0 {
        segment.iter().rev().for_each(push);
    } else {
        segment.iter().for_each(push);
    }
    let x = match nbytes {
        2 => f16_to_f64(bits as u16),
        4 => f32::from_bits(bits as u32) as f64,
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
    nbytes: u64,
    little: u64,
) -> u64 {
    let Some((x, _)) = num_of(val).filter(|(x, _)| x.is_finite()) else {
        return raise_badarg(unsafe { &mut *ctx });
    };
    let bits = match nbytes {
        2 => f16_bits(x) as u64,
        4 => (x as f32).to_bits() as u64,
        _ => x.to_bits(),
    };
    let out = unsafe { segment_mut(bin, off, nbytes as usize) };
    out.copy_from_slice(&bits.to_le_bytes()[..nbytes as usize]);
    if little == 0 {
        out.reverse();
    }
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
