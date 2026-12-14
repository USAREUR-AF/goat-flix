//! MISB ST 0102.12 Security Metadata Local Set decoder and encoder.

use crate::ber::{read_uint_be, write_tlv, BerTlvIter};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
pub enum SecurityClassification {
    Unclassified = 1,
    Restricted = 2,
    Confidential = 3,
    Secret = 4,
    TopSecret = 5,
}

impl SecurityClassification {
    pub fn from_byte(b: u8) -> Option<Self> {
        match b {
            1 => Some(Self::Unclassified),
            2 => Some(Self::Restricted),
            3 => Some(Self::Confidential),
            4 => Some(Self::Secret),
            5 => Some(Self::TopSecret),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unclassified => "UNCLASSIFIED",
            Self::Restricted => "RESTRICTED",
            Self::Confidential => "CONFIDENTIAL",
            Self::Secret => "SECRET",
            Self::TopSecret => "TOP SECRET",
        }
    }
}

/// Decoded MISB ST 0102 Security Metadata Local Set (typically nested under ST 0601 Tag 48).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecurityMetadata {
    pub classification: Option<String>,
    pub cc_coding_method: Option<u8>,
    pub classifying_country: Option<String>,
    pub caveats: Option<String>,
    pub releasable_to: Option<String>,
    pub object_country_coding_method: Option<u8>,
    pub object_country_codes: Option<String>,
    pub version: Option<u16>,
}

impl SecurityMetadata {
    pub fn decode_local_set(buf: &[u8]) -> Self {
        let mut out = Self::default();
        for (tag, val) in BerTlvIter::new(buf) {
            match tag {
                1 => {
                    if let Some(&b) = val.first() {
                        out.classification = Some(
                            SecurityClassification::from_byte(b)
                                .map(|c| c.as_str().to_string())
                                .unwrap_or_else(|| format!("UNKNOWN({b})")),
                        );
                    }
                }
                2 => {
                    if let Some(&b) = val.first() {
                        out.cc_coding_method = Some(b);
                    }
                }
                3 => out.classifying_country = decode_trimmed_utf8(val),
                4 | 5 => {
                    // Tag 4 = Security-SCI/SHI, Tag 5 = Caveats
                    if let Some(s) = decode_trimmed_utf8(val) {
                        if tag == 5 || out.caveats.is_none() {
                            out.caveats = Some(s);
                        }
                    }
                }
                6 => out.releasable_to = decode_trimmed_utf8(val),
                12 => {
                    if let Some(&b) = val.first() {
                        out.object_country_coding_method = Some(b);
                    }
                }
                13 => out.object_country_codes = decode_utf16be_or_utf8(val),
                22 => {
                    if let Some(v) = read_uint_be(val) {
                        out.version = Some(v as u16);
                    }
                }
                _ => {}
            }
        }
        out
    }

    pub fn encode_local_set(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(48);
        let cls_byte = match self.classification.as_deref().map(|s| s.to_ascii_uppercase()) {
            Some(ref s) if s.contains("TOP") => 5u8,
            Some(ref s) if s.contains("SECRET") => 4u8,
            Some(ref s) if s.contains("CONFIDENTIAL") => 3u8,
            Some(ref s) if s.contains("RESTRICTED") => 2u8,
            _ => 1u8,
        };
        write_tlv(1, &[cls_byte], &mut out);
        let cc_method = self.cc_coding_method.unwrap_or(0x02); // ISO-3166 Three Letter
        write_tlv(2, &[cc_method], &mut out);
        if let Some(ref cc) = self.classifying_country {
            if !cc.trim().is_empty() {
                write_tlv(3, cc.trim().as_bytes(), &mut out);
            }
        }
        if let Some(ref cav) = self.caveats {
            if !cav.trim().is_empty() {
                write_tlv(5, cav.trim().as_bytes(), &mut out);
            }
        }
        if let Some(ref rel) = self.releasable_to {
            if !rel.trim().is_empty() {
                write_tlv(6, rel.trim().as_bytes(), &mut out);
            }
        }
        if let Some(ocm) = self.object_country_coding_method {
            write_tlv(12, &[ocm], &mut out);
        }
        if let Some(ref occ) = self.object_country_codes {
            if !occ.is_empty() {
                let mut u16buf = Vec::with_capacity(occ.len() * 2);
                for ch in occ.encode_utf16() {
                    u16buf.extend_from_slice(&ch.to_be_bytes());
                }
                write_tlv(13, &u16buf, &mut out);
            }
        }
        let ver = self.version.unwrap_or(12);
        write_tlv(22, &ver.to_be_bytes(), &mut out);
        out
    }
}

fn decode_trimmed_utf8(bytes: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(bytes);
    let trimmed = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn decode_utf16be_or_utf8(bytes: &[u8]) -> Option<String> {
    if bytes.len() >= 2 && bytes.len() % 2 == 0 && bytes[0] == 0x00 {
        let units: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        let s = String::from_utf16_lossy(&units);
        let trimmed = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    decode_trimmed_utf8(bytes)
}
