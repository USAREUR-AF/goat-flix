//! MISB ST 0903.5 / ST 0903.6 Video Moving Target Indicator (VMTI) Local Set decoder and encoder.

use crate::ber::{
    frame_ul_packet_with_checksum, read_ber_length, read_ber_oid, read_uint_be, write_ber_length,
    write_ber_oid, write_tlv, write_uint_be_min, BerTlvIter, UL_ST0903_LOCAL_SET,
};
use crate::imap::{imapb_decode, imapb_encode};
use serde::{Deserialize, Serialize};

/// Geographic target location decoded from MISB ST 0903 `LocationPack` (`Tag 17`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LocationPackData {
    pub lat_deg: f64,
    pub lon_deg: f64,
    pub hae_m: Option<f64>,
}

impl LocationPackData {
    /// Decodes a 10-byte, 12-byte, or 18-byte MISB ST 0903 `LocationPack`.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 10 {
            return None;
        }
        let lat_deg = imapb_decode(&bytes[0..4], -90.0, 90.0)?;
        let lon_deg = imapb_decode(&bytes[4..8], -180.0, 180.0)?;
        let hae_m = imapb_decode(&bytes[8..10], -900.0, 19_000.0);
        Some(Self {
            lat_deg,
            lon_deg,
            hae_m,
        })
    }

    /// Encodes a compact 10-byte MISB ST 0903 `LocationPack` (`lat`, `lon`, `hae`).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(10);
        out.extend_from_slice(&imapb_encode(self.lat_deg, -90.0, 90.0, 4));
        out.extend_from_slice(&imapb_encode(self.lon_deg, -180.0, 180.0, 4));
        out.extend_from_slice(&imapb_encode(self.hae_m.unwrap_or(0.0), -900.0, 19_000.0, 2));
        out
    }
}

/// Single moving target pack inside `VTargetSeries` (`ST 0903 Tag 101`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VTargetPackData {
    pub target_id: u32,
    pub target_centroid_pixel_num: Option<u64>,
    pub centroid_pix_row: Option<u32>,
    pub centroid_pix_col: Option<u32>,
    pub target_priority: Option<u8>,
    pub target_confidence_level: Option<u8>,
    pub target_location: Option<LocationPackData>,
    pub target_location_offset_lat: Option<f64>,
    pub target_location_offset_lon: Option<f64>,
    pub target_hae_m: Option<f64>,
}

impl VTargetPackData {
    pub fn decode(pack_bytes: &[u8]) -> Option<Self> {
        let (target_id, id_len) = read_ber_oid(pack_bytes)?;
        let mut out = Self {
            target_id,
            ..Self::default()
        };
        for (tag, val) in BerTlvIter::new(&pack_bytes[id_len..]) {
            match tag {
                1 => out.target_centroid_pixel_num = read_uint_be(val),
                4 => out.target_priority = val.first().copied(),
                5 => out.target_confidence_level = val.first().copied(),
                10 => out.target_location_offset_lat = imapb_decode(val, -19.2, 19.2),
                11 => out.target_location_offset_lon = imapb_decode(val, -19.2, 19.2),
                12 => out.target_hae_m = imapb_decode(val, -900.0, 19_000.0),
                17 => out.target_location = LocationPackData::decode(val),
                19 => out.centroid_pix_row = read_uint_be(val).map(|v| v as u32),
                20 => out.centroid_pix_col = read_uint_be(val).map(|v| v as u32),
                _ => {}
            }
        }
        Some(out)
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32);
        write_ber_oid(self.target_id, &mut out);
        if let Some(cnum) = self.target_centroid_pixel_num {
            write_tlv(1, &write_uint_be_min(cnum), &mut out);
        }
        if let Some(prio) = self.target_priority {
            write_tlv(4, &[prio], &mut out);
        }
        if let Some(conf) = self.target_confidence_level {
            write_tlv(5, &[conf], &mut out);
        }
        if let Some(dlat) = self.target_location_offset_lat {
            write_tlv(10, &imapb_encode(dlat, -19.2, 19.2, 3), &mut out);
        }
        if let Some(dlon) = self.target_location_offset_lon {
            write_tlv(11, &imapb_encode(dlon, -19.2, 19.2, 3), &mut out);
        }
        if let Some(hae) = self.target_hae_m {
            write_tlv(12, &imapb_encode(hae, -900.0, 19_000.0, 2), &mut out);
        }
        if let Some(ref loc) = self.target_location {
            write_tlv(17, &loc.encode(), &mut out);
        }
        if let Some(row) = self.centroid_pix_row {
            write_tlv(19, &write_uint_be_min(row as u64), &mut out);
        }
        if let Some(col) = self.centroid_pix_col {
            write_tlv(20, &write_uint_be_min(col as u64), &mut out);
        }
        out
    }
}

/// Decoded MISB ST 0903 VMTI Local Set (either nested under ST 0601 Tag 74 or standalone).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VmtiLocalSetData {
    pub version_number: Option<u16>,
    pub precision_timestamp_us: Option<u64>,
    pub system_name: Option<String>,
    pub frame_width: Option<u32>,
    pub frame_height: Option<u32>,
    pub targets: Vec<VTargetPackData>,
}

impl VmtiLocalSetData {
    /// Decodes a nested VMTI Local Set body (no 16-byte UL header).
    pub fn decode_local_set(buf: &[u8]) -> Self {
        let mut out = Self::default();
        for (tag, val) in BerTlvIter::new(buf) {
            match tag {
                2 => out.precision_timestamp_us = read_uint_be(val),
                3 => {
                    let s = String::from_utf8_lossy(val).trim().to_string();
                    if !s.is_empty() {
                        out.system_name = Some(s);
                    }
                }
                4 => out.version_number = read_uint_be(val).map(|v| v as u16),
                8 => out.frame_width = read_uint_be(val).map(|v| v as u32),
                9 => out.frame_height = read_uint_be(val).map(|v| v as u32),
                101 => out.targets = decode_vtarget_series(val),
                _ => {}
            }
        }
        out
    }

    /// Encodes a nested VMTI Local Set body (suitable for ST 0601 Tag 74).
    pub fn encode_nested_local_set(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        if let Some(ts) = self.precision_timestamp_us {
            write_tlv(2, &ts.to_be_bytes(), &mut out);
        }
        if let Some(ref sys) = self.system_name {
            if !sys.is_empty() {
                write_tlv(3, sys.as_bytes(), &mut out);
            }
        }
        let ver = self.version_number.unwrap_or(5);
        write_tlv(4, &write_uint_be_min(ver as u64), &mut out);
        if let Some(fw) = self.frame_width {
            write_tlv(8, &write_uint_be_min(fw as u64), &mut out);
        }
        if let Some(fh) = self.frame_height {
            write_tlv(9, &write_uint_be_min(fh as u64), &mut out);
        }
        if !self.targets.is_empty() {
            let mut series_buf = Vec::new();
            for t in &self.targets {
                let pbytes = t.encode();
                write_ber_length(pbytes.len(), &mut series_buf);
                series_buf.extend_from_slice(&pbytes);
            }
            write_tlv(101, &series_buf, &mut out);
        }
        out
    }

    /// Encodes a standalone SMPTE 336M ST 0903 KLV packet with UL and Tag 1 Checksum.
    pub fn encode_standalone_packet(&self) -> Vec<u8> {
        let body = self.encode_nested_local_set();
        frame_ul_packet_with_checksum(&UL_ST0903_LOCAL_SET, &body)
    }
}

fn decode_vtarget_series(buf: &[u8]) -> Vec<VTargetPackData> {
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < buf.len() {
        let Some((pack_len, len_bytes)) = read_ber_length(&buf[pos..]) else {
            break;
        };
        pos += len_bytes;
        if pos + pack_len > buf.len() {
            break;
        }
        if let Some(pack) = VTargetPackData::decode(&buf[pos..pos + pack_len]) {
            out.push(pack);
        }
        pos += pack_len;
    }
    out
}
