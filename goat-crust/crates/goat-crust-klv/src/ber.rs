//! SMPTE 336M Universal Labels, ASN.1 BER length & BER-OID codecs, and MISB ST 0601 / ST 0903 running 16-bit checksums.

/// 4-byte SMPTE Universal Label prefix (`06 0E 2B 34`).
pub const SMPTE_UL_PREFIX: [u8; 4] = [0x06, 0x0E, 0x2B, 0x34];

/// MISB ST 0601 UAS Datalink Local Set 16-byte Universal Label.
pub const UL_ST0601_LOCAL_SET: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01,
    0x0E, 0x01, 0x03, 0x01, 0x01, 0x00, 0x00, 0x00,
];

/// MISB ST 0903 VMTI Local Set 16-byte Universal Label.
pub const UL_ST0903_LOCAL_SET: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x0B, 0x01, 0x01,
    0x0E, 0x01, 0x03, 0x03, 0x06, 0x00, 0x00, 0x00,
];

/// MISB ST 0102 Security Metadata Local Set 16-byte Universal Label.
pub const UL_ST0102_LOCAL_SET: [u8; 16] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x03, 0x01, 0x01,
    0x0E, 0x01, 0x03, 0x03, 0x02, 0x00, 0x00, 0x00,
];

/// Scans `buf[from_idx..]` for the next 16-byte SMPTE Universal Label starting with `06 0E 2B 34`.
pub fn find_smpte_ul_offset(buf: &[u8], from_idx: usize) -> Option<usize> {
    if buf.len() < 16 || from_idx > buf.len() - 16 {
        return None;
    }
    let limit = buf.len() - 16;
    for i in from_idx..=limit {
        if buf[i..i + 4] == SMPTE_UL_PREFIX {
            return Some(i);
        }
    }
    None
}

/// Decodes an ASN.1 BER short-form or long-form length at the beginning of `buf`.
/// Returns `(decoded_length, bytes_consumed)`.
pub fn read_ber_length(buf: &[u8]) -> Option<(usize, usize)> {
    let b0 = *buf.first()?;
    if (b0 & 0x80) == 0 {
        return Some((b0 as usize, 1));
    }
    let num_bytes = (b0 & 0x7F) as usize;
    if num_bytes == 0 || num_bytes > 4 || buf.len() < 1 + num_bytes {
        return None;
    }
    let mut val = 0usize;
    for &b in &buf[1..1 + num_bytes] {
        val = (val << 8) | (b as usize);
    }
    Some((val, 1 + num_bytes))
}

/// Appends an ASN.1 BER length field to `out`.
pub fn write_ber_length(len: usize, out: &mut Vec<u8>) {
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xFF {
        out.push(0x81);
        out.push(len as u8);
    } else if len <= 0xFFFF {
        out.push(0x82);
        out.extend_from_slice(&(len as u16).to_be_bytes());
    } else if len <= 0xFF_FFFF {
        out.push(0x83);
        let be = (len as u32).to_be_bytes();
        out.extend_from_slice(&be[1..4]);
    } else {
        out.push(0x84);
        out.extend_from_slice(&(len as u32).to_be_bytes());
    }
}

/// Computes the total byte length of a top-level SMPTE 336M KLV packet starting at `ul_idx`.
pub fn read_ber_packet_total_len(buf: &[u8], ul_idx: usize) -> Option<usize> {
    if ul_idx + 17 > buf.len() {
        return None;
    }
    let (val_len, len_bytes) = read_ber_length(&buf[ul_idx + 16..])?;
    let total = 16usize.checked_add(len_bytes)?.checked_add(val_len)?;
    if ul_idx + total <= buf.len() {
        Some(total)
    } else {
        None
    }
}

/// Decodes a MISB BER-OID unsigned integer tag/identifier from the beginning of `buf`.
/// Returns `(value, bytes_consumed)`.
pub fn read_ber_oid(buf: &[u8]) -> Option<(u32, usize)> {
    let mut val = 0u32;
    for (idx, &b) in buf.iter().take(5).enumerate() {
        val = val.checked_shl(7)?.bitor((b & 0x7F) as u32);
        if (b & 0x80) == 0 {
            return Some((val, idx + 1));
        }
    }
    None
}

trait BitOrExt {
    fn bitor(self, rhs: Self) -> Self;
}
impl BitOrExt for u32 {
    #[inline]
    fn bitor(self, rhs: Self) -> Self {
        self | rhs
    }
}

/// Encodes a MISB BER-OID unsigned integer tag/identifier into `out`.
pub fn write_ber_oid(mut val: u32, out: &mut Vec<u8>) {
    if val < 0x80 {
        out.push(val as u8);
        return;
    }
    let mut tmp = [0u8; 5];
    let mut n = 0usize;
    tmp[n] = (val & 0x7F) as u8;
    n += 1;
    val >>= 7;
    while val > 0 {
        tmp[n] = ((val & 0x7F) as u8) | 0x80;
        n += 1;
        val >>= 7;
    }
    for i in (0..n).rev() {
        out.push(tmp[i]);
    }
}

/// Appends a single Local Set TLV (`BER-OID tag` + `BER length` + `value`) into `out`.
pub fn write_tlv(tag: u32, value: &[u8], out: &mut Vec<u8>) {
    write_ber_oid(tag, out);
    write_ber_length(value.len(), out);
    out.extend_from_slice(value);
}

/// Computes the MISB ST 0601 / ST 0903 running 16-bit checksum across `buf`
/// (which must extend from byte 0 of the 16-byte UL through the `[0x01, 0x02]` header of Tag 1).
pub fn compute_misb_checksum(buf_through_tag1_hdr: &[u8]) -> u16 {
    let mut bcc: u16 = 0;
    for (i, &b) in buf_through_tag1_hdr.iter().enumerate() {
        let shift = 8 * (((i + 1) & 1) as u32);
        bcc = bcc.wrapping_add((b as u16) << shift);
    }
    bcc
}

/// Verifies Tag 1 checksum if the packet ends with `01 02 <hi> <lo>`.
pub fn verify_misb_checksum(packet: &[u8]) -> bool {
    if packet.len() < 22 {
        return false;
    }
    let n = packet.len();
    if packet[n - 4] != 0x01 || packet[n - 3] != 0x02 {
        return false;
    }
    let expected = u16::from_be_bytes([packet[n - 2], packet[n - 1]]);
    compute_misb_checksum(&packet[..n - 2]) == expected
}

/// Frames a Local Set body with a 16-byte Universal Label, BER length, and trailing Tag 1 Checksum.
pub fn frame_ul_packet_with_checksum(ul: &[u8; 16], body_without_checksum: &[u8]) -> Vec<u8> {
    let total_val_len = body_without_checksum.len() + 4; // + [0x01, 0x02, c_hi, c_lo]
    let mut out = Vec::with_capacity(16 + 4 + total_val_len);
    out.extend_from_slice(ul);
    write_ber_length(total_val_len, &mut out);
    out.extend_from_slice(body_without_checksum);
    out.push(0x01);
    out.push(0x02);
    let crc = compute_misb_checksum(&out);
    out.extend_from_slice(&crc.to_be_bytes());
    out
}

/// Iterator over `(tag, value_slice)` entries inside a MISB Local Set value buffer.
pub struct BerTlvIter<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> BerTlvIter<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }
}

impl<'a> Iterator for BerTlvIter<'a> {
    type Item = (u32, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.buf.len() {
            return None;
        }
        let (tag, tag_len) = read_ber_oid(&self.buf[self.pos..])?;
        self.pos += tag_len;
        let (vlen, len_bytes) = read_ber_length(&self.buf[self.pos..])?;
        self.pos += len_bytes;
        if self.pos + vlen > self.buf.len() {
            // Tolerant truncation handling matching jMISB LogOnInvalidDataStrategy
            self.pos = self.buf.len();
            return None;
        }
        let val = &self.buf[self.pos..self.pos + vlen];
        self.pos += vlen;
        Some((tag, val))
    }
}

/// Reads a big-endian unsigned integer of length `1..=8` bytes.
pub fn read_uint_be(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    let mut v = 0u64;
    for &b in bytes {
        v = (v << 8) | (b as u64);
    }
    Some(v)
}

/// Encodes a minimal-width big-endian unsigned integer (`1..=8` bytes).
pub fn write_uint_be_min(val: u64) -> Vec<u8> {
    let be = val.to_be_bytes();
    let first_nz = be.iter().position(|&b| b != 0).unwrap_or(7);
    be[first_nz..].to_vec()
}

/// Reads a big-endian two's-complement signed integer of length `1..=8` bytes.
pub fn read_sint_be(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() || bytes.len() > 8 {
        return None;
    }
    let sign_ext = if (bytes[0] & 0x80) != 0 { -1i64 } else { 0i64 };
    let mut v = sign_ext;
    for &b in bytes {
        v = (v << 8) | (b as i64);
    }
    Some(v)
}
