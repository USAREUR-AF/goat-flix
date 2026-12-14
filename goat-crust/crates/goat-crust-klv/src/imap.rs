//! MISB ST 1201 (`IMAPB`) floating-point mapping and MISB ST 0601 integer linear scalers.

/// Decodes a MISB ST 1201 `IMAPB(min, max, L)` big-endian buffer into an `f64`.
pub fn imapb_decode(bytes: &[u8], min: f64, max: f64) -> Option<f64> {
    let l = bytes.len();
    if l == 0 || l > 8 || !(max > min) {
        return None;
    }
    // Check ST 1201 special non-numeric bit patterns (top bits `110...` / `111...`)
    if (bytes[0] & 0xE0) == 0xC0 || (bytes[0] & 0xE0) == 0xE0 {
        if bytes[0] == 0xC8 {
            return Some(f64::INFINITY);
        } else if bytes[0] == 0xE8 {
            return Some(f64::NEG_INFINITY);
        } else if (bytes[0] & 0xF0) == 0xD0 || (bytes[0] & 0xF0) == 0xF0 {
            return None;
        }
    }

    let mut raw: u64 = 0;
    for &b in bytes {
        raw = (raw << 8) | (b as u64);
    }

    let b_pow = (max - min).log2().ceil() as i32;
    let d_pow = (8 * (l as i32)) - 1;
    let s_f = 2f64.powi(b_pow - d_pow);
    let s_r = 2f64.powi(d_pow - b_pow);
    let z_offset = compute_z_offset(min, max, s_r);
    let val = s_f * ((raw as f64) - z_offset) + min;
    if val.is_finite() {
        Some(val)
    } else {
        None
    }
}

/// Encodes an `f64` using MISB ST 1201 `IMAPB(min, max, len)` into `len` big-endian bytes.
pub fn imapb_encode(val: f64, min: f64, max: f64, len: usize) -> Vec<u8> {
    assert!((1..=8).contains(&len) && max > min);
    if !val.is_finite() {
        let mut nan = vec![0u8; len];
        nan[0] = 0xD0;
        return nan;
    }
    let clamped = val.clamp(min, max);
    let b_pow = (max - min).log2().ceil() as i32;
    let d_pow = (8 * (len as i32)) - 1;
    let s_r = 2f64.powi(d_pow - b_pow);
    let z_offset = compute_z_offset(min, max, s_r);
    let mapped = (s_r * (clamped - min) + z_offset).floor().max(0.0) as u64;
    let be = mapped.to_be_bytes();
    be[8 - len..].to_vec()
}

#[inline]
fn compute_z_offset(min: f64, max: f64, s_r: f64) -> f64 {
    if min < 0.0 && max > 0.0 {
        let prod = s_r * min;
        prod - prod.ceil()
    } else {
        0.0
    }
}

// ============================================================================
// MISB ST 0601 Standard Fixed-Point Integer Scalers
// ============================================================================

/// Signed 32-bit latitude `[-90, +90]` (`0x8000_0000` = out-of-range).
pub fn decode_lat_i32(b: &[u8]) -> Option<f64> {
    let raw = i32::from_be_bytes(b.try_into().ok()?);
    if raw == i32::MIN {
        return None;
    }
    Some((raw as f64) * (90.0 / 2_147_483_647.0))
}

pub fn encode_lat_i32(deg: f64) -> [u8; 4] {
    if !deg.is_finite() {
        return i32::MIN.to_be_bytes();
    }
    let c = deg.clamp(-90.0, 90.0);
    let raw = ((c / 90.0) * 2_147_483_647.0).round() as i32;
    raw.to_be_bytes()
}

/// Signed 32-bit longitude `[-180, +180]` (`0x8000_0000` = out-of-range).
pub fn decode_lon_i32(b: &[u8]) -> Option<f64> {
    let raw = i32::from_be_bytes(b.try_into().ok()?);
    if raw == i32::MIN {
        return None;
    }
    Some((raw as f64) * (180.0 / 2_147_483_647.0))
}

pub fn encode_lon_i32(deg: f64) -> [u8; 4] {
    if !deg.is_finite() {
        return i32::MIN.to_be_bytes();
    }
    let c = deg.clamp(-180.0, 180.0);
    let raw = ((c / 180.0) * 2_147_483_647.0).round() as i32;
    raw.to_be_bytes()
}

/// Unsigned 16-bit altitude `[-900, +19000]` meters (Tags 15, 25, 38, 69, 75, 76, 78).
pub fn decode_alt_u16(b: &[u8]) -> Option<f64> {
    let raw = u16::from_be_bytes(b.try_into().ok()?);
    Some(-900.0 + (raw as f64) * (19_900.0 / 65_535.0))
}

pub fn encode_alt_u16(meters: f64) -> [u8; 2] {
    let c = meters.clamp(-900.0, 19_000.0);
    let raw = (((c + 900.0) / 19_900.0) * 65_535.0).round() as u16;
    raw.to_be_bytes()
}

/// Unsigned 16-bit `[0, 360)` angle (Tags 5 Heading, 35 WindDir, 64 MagHeading, 71 AltHeading).
pub fn decode_angle360_u16(b: &[u8]) -> Option<f64> {
    let raw = u16::from_be_bytes(b.try_into().ok()?);
    Some((raw as f64) * (360.0 / 65_535.0))
}

pub fn encode_angle360_u16(deg: f64) -> [u8; 2] {
    let m = deg.rem_euclid(360.0);
    let raw = ((m / 360.0) * 65_535.0).round() as u16;
    raw.to_be_bytes()
}

/// Signed 16-bit narrow pitch `[-20, +20]` deg (Tag 6, `0x8000` = out-of-range).
pub fn decode_pitch_i16(b: &[u8]) -> Option<f64> {
    let raw = i16::from_be_bytes(b.try_into().ok()?);
    if raw == i16::MIN {
        return None;
    }
    Some((raw as f64) * (20.0 / 32_767.0))
}

/// Signed 16-bit narrow roll `[-50, +50]` deg (Tag 7, `0x8000` = out-of-range).
pub fn decode_roll_i16(b: &[u8]) -> Option<f64> {
    let raw = i16::from_be_bytes(b.try_into().ok()?);
    if raw == i16::MIN {
        return None;
    }
    Some((raw as f64) * (50.0 / 32_767.0))
}

/// Signed 32-bit full pitch `[-90, +90]` deg (Tag 90, `0x8000_0000` = out-of-range).
pub fn decode_pitch_full_i32(b: &[u8]) -> Option<f64> {
    decode_lat_i32(b)
}

pub fn encode_pitch_full_i32(deg: f64) -> [u8; 4] {
    encode_lat_i32(deg)
}

/// Signed 32-bit full roll `[-90, +90]` deg (Tag 91 — note ST 0601 Tag 91 maps `[-90, +90]` across `i32`).
pub fn decode_roll_full_i32(b: &[u8]) -> Option<f64> {
    decode_lat_i32(b)
}

pub fn encode_roll_full_i32(deg: f64) -> [u8; 4] {
    encode_lat_i32(deg)
}

/// Unsigned 16-bit FOV `[0, 180]` deg (Tags 16, 17).
pub fn decode_fov_u16(b: &[u8]) -> Option<f64> {
    let raw = u16::from_be_bytes(b.try_into().ok()?);
    Some((raw as f64) * (180.0 / 65_535.0))
}

pub fn encode_fov_u16(deg: f64) -> [u8; 2] {
    let c = deg.clamp(0.0, 180.0);
    let raw = ((c / 180.0) * 65_535.0).round() as u16;
    raw.to_be_bytes()
}

/// Unsigned 32-bit Sensor Relative Azimuth `[0, 360]` deg (Tag 18).
pub fn decode_rel_az_u32(b: &[u8]) -> Option<f64> {
    let raw = u32::from_be_bytes(b.try_into().ok()?);
    Some((raw as f64) * (360.0 / 4_294_967_295.0))
}

pub fn encode_rel_az_u32(deg: f64) -> [u8; 4] {
    let c = deg.rem_euclid(360.0);
    let raw = ((c / 360.0) * 4_294_967_295.0).round() as u32;
    raw.to_be_bytes()
}

/// Signed 32-bit Sensor Relative Elevation `[-180, +180]` deg (Tag 19, `0x8000_0000` = out-of-range).
pub fn decode_rel_el_i32(b: &[u8]) -> Option<f64> {
    decode_lon_i32(b)
}

pub fn encode_rel_el_i32(deg: f64) -> [u8; 4] {
    encode_lon_i32(deg)
}

/// Unsigned 32-bit Sensor Relative Roll `[0, 360]` deg (Tag 20).
pub fn decode_rel_roll_u32(b: &[u8]) -> Option<f64> {
    decode_rel_az_u32(b)
}

pub fn encode_rel_roll_u32(deg: f64) -> [u8; 4] {
    encode_rel_az_u32(deg)
}

/// Unsigned 32-bit Slant Range / Ground Range `[0, 5_000_000]` meters (Tags 21, 57).
pub fn decode_range_u32(b: &[u8]) -> Option<f64> {
    let raw = u32::from_be_bytes(b.try_into().ok()?);
    Some((raw as f64) * (5_000_000.0 / 4_294_967_295.0))
}

pub fn encode_range_u32(meters: f64) -> [u8; 4] {
    let c = meters.clamp(0.0, 5_000_000.0);
    let raw = ((c / 5_000_000.0) * 4_294_967_295.0).round() as u32;
    raw.to_be_bytes()
}

/// Unsigned 16-bit Target Width `[0, 10_000]` meters (Tag 22).
pub fn decode_target_width_u16(b: &[u8]) -> Option<f64> {
    let raw = u16::from_be_bytes(b.try_into().ok()?);
    Some((raw as f64) * (10_000.0 / 65_535.0))
}

pub fn encode_target_width_u16(meters: f64) -> [u8; 2] {
    let c = meters.clamp(0.0, 10_000.0);
    let raw = ((c / 10_000.0) * 65_535.0).round() as u16;
    raw.to_be_bytes()
}

/// Signed 16-bit Offset Corner Lat/Lon `[-0.075, +0.075]` deg (Tags 26..33, `0x8000` = out-of-range).
pub fn decode_corner_offset_i16(b: &[u8]) -> Option<f64> {
    let raw = i16::from_be_bytes(b.try_into().ok()?);
    if raw == i16::MIN {
        return None;
    }
    Some((raw as f64) * (0.075 / 32_767.0))
}

/// Signed 8-bit Vertical Speed `[-180, +180]` m/s (Tag 51, `-128` = out-of-range) or 2-byte IMAPB/int.
pub fn decode_vertical_speed(b: &[u8]) -> Option<f64> {
    if b.len() == 2 {
        let raw = i16::from_be_bytes([b[0], b[1]]);
        if raw == i16::MIN {
            return None;
        }
        Some((raw as f64) * (180.0 / 32_767.0))
    } else if b.len() == 1 {
        let raw = b[0] as i8;
        if raw == i8::MIN {
            return None;
        }
        Some(raw as f64)
    } else {
        None
    }
}
