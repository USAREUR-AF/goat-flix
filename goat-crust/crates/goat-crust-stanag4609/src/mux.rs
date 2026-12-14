//! Pure-Rust ISO/IEC 13818-1 Single-Program Transport Stream (SPTS) muxer for STANAG 4609
//! (H.264 Annex-B video `PID 0x0100` + Asynchronous `KLVA` KLV `PID 0x0101`).

use crate::demux::{TS_PACKET_SIZE, TS_SYNC_BYTE};

pub const PID_PAT: u16 = 0x0000;
pub const PID_PMT: u16 = 0x1000;
pub const PID_VIDEO: u16 = 0x0100;
pub const PID_KLV: u16 = 0x0101;

pub struct Stanag4609TsMuxer {
    cc_pat: u8,
    cc_pmt: u8,
    cc_video: u8,
    cc_klv: u8,
}

impl Default for Stanag4609TsMuxer {
    fn default() -> Self {
        Self::new()
    }
}

impl Stanag4609TsMuxer {
    pub fn new() -> Self {
        Self {
            cc_pat: 0,
            cc_pmt: 0,
            cc_video: 0,
            cc_klv: 0,
        }
    }

    /// Appends PAT (`PID 0x0000`) and PMT (`PID 0x1000`) 188-byte TS packets into `out`.
    pub fn write_pat_and_pmt(&mut self, out: &mut Vec<u8>) {
        // 1. PAT section: Program 1 -> PMT PID 0x1000
        let mut pat_sec = vec![
            0x00, // table_id = PAT
            0xB0, 0x0D, // section_syntax_indicator=1, section_length=13
            0x00, 0x01, // transport_stream_id = 1
            0xC1, // version=0, current_next=1
            0x00, // section_number
            0x00, // last_section_number
            0x00, 0x01, // program_number = 1
            0xE0 | ((PID_PMT >> 8) as u8),
            (PID_PMT & 0xFF) as u8,
        ];
        let pat_crc = mpeg2_crc32(&pat_sec);
        pat_sec.extend_from_slice(&pat_crc.to_be_bytes());
        write_psi_packet(PID_PAT, &mut self.cc_pat, &pat_sec, out);

        // 2. PMT section: PCR PID 0x0100, Video H.264 (0x1B) @ 0x0100, Async KLV (0x06 + "KLVA") @ 0x0101
        let mut pmt_sec = vec![
            0x02, // table_id = PMT
            0xB0, 0x1D, // section_length = 29 bytes
            0x00, 0x01, // program_number = 1
            0xC1, // version=0, current_next=1
            0x00, 0x00,
            0xE0 | ((PID_VIDEO >> 8) as u8),
            (PID_VIDEO & 0xFF) as u8, // PCR_PID = 0x0100
            0xF0, 0x00, // program_info_length = 0
            // Stream 1: H.264 Video
            0x1B,
            0xE0 | ((PID_VIDEO >> 8) as u8),
            (PID_VIDEO & 0xFF) as u8,
            0xF0, 0x00,
            // Stream 2: Asynchronous KLV (0x06 + registration_descriptor 0x05 "KLVA")
            0x06,
            0xE0 | ((PID_KLV >> 8) as u8),
            (PID_KLV & 0xFF) as u8,
            0xF0, 0x06,
            0x05, 0x04, b'K', b'L', b'V', b'A',
        ];
        let pmt_crc = mpeg2_crc32(&pmt_sec);
        pmt_sec.extend_from_slice(&pmt_crc.to_be_bytes());
        write_psi_packet(PID_PMT, &mut self.cc_pmt, &pmt_sec, out);
    }

    /// Packetizes an Asynchronous STANAG 4609 KLV payload (`SMPTE 336M`) into `PID 0x0101` TS packets.
    pub fn write_klv_pes(&mut self, pts_90k: u64, raw_klv: &[u8], out: &mut Vec<u8>) {
        let mut pes = Vec::with_capacity(14 + raw_klv.len());
        pes.extend_from_slice(&[0x00, 0x00, 0x01, 0xBD]); // private_stream_1
        let pes_len = 3 + 5 + raw_klv.len();
        let len_u16 = if pes_len <= 0xFFFF { pes_len as u16 } else { 0 };
        pes.extend_from_slice(&len_u16.to_be_bytes());
        pes.push(0x84); // MPEG-2 PES, data_alignment_indicator = 1
        pes.push(0x80); // PTS_DTS_flags = 10 (PTS present)
        pes.push(0x05); // PES_header_data_length = 5
        pes.extend_from_slice(&encode_pts_33(pts_90k));
        pes.extend_from_slice(raw_klv);

        packetize_pes(PID_KLV, &mut self.cc_klv, &pes, None, false, out);
    }

    /// Packetizes an Annex-B H.264 Access Unit into `PID 0x0100` TS packets (embedding PCR & RAI on keyframes).
    pub fn write_h264_access_unit(
        &mut self,
        pts_90k: u64,
        keyframe: bool,
        annex_b: &[u8],
        out: &mut Vec<u8>,
    ) {
        let mut pes = Vec::with_capacity(20 + annex_b.len());
        pes.extend_from_slice(&[0x00, 0x00, 0x01, 0xE0]); // video stream 0
        pes.extend_from_slice(&[0x00, 0x00]); // unbounded video PES packet length
        pes.push(0x84); // data_alignment_indicator = 1
        pes.push(0x80); // PTS present
        pes.push(0x05);
        pes.extend_from_slice(&encode_pts_33(pts_90k));
        // Ensure Access Unit Delimiter (NAL 9) at start if absent so external players (VLC/FFplay) sync cleanly
        if !starts_with_aud(annex_b) {
            pes.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, 0x09, 0xF0]);
        }
        pes.extend_from_slice(annex_b);

        packetize_pes(PID_VIDEO, &mut self.cc_video, &pes, Some(pts_90k), keyframe, out);
    }
}

fn starts_with_aud(b: &[u8]) -> bool {
    if b.len() >= 5 && b[0..4] == [0, 0, 0, 1] {
        (b[4] & 0x1F) == 9
    } else if b.len() >= 4 && b[0..3] == [0, 0, 1] {
        (b[3] & 0x1F) == 9
    } else {
        false
    }
}

fn write_psi_packet(pid: u16, cc: &mut u8, section: &[u8], out: &mut Vec<u8>) {
    let mut pkt = [0xFFu8; TS_PACKET_SIZE];
    pkt[0] = TS_SYNC_BYTE;
    pkt[1] = 0x40 | ((pid >> 8) as u8 & 0x1F); // PUSI = 1
    pkt[2] = (pid & 0xFF) as u8;
    pkt[3] = 0x10 | (*cc & 0x0F); // payload only
    *cc = (*cc + 1) & 0x0F;
    pkt[4] = 0x00; // pointer_field = 0
    let copy_len = section.len().min(TS_PACKET_SIZE - 5);
    pkt[5..5 + copy_len].copy_from_slice(&section[..copy_len]);
    out.extend_from_slice(&pkt);
}

fn packetize_pes(
    pid: u16,
    cc: &mut u8,
    pes: &[u8],
    pcr_90k: Option<u64>,
    random_access: bool,
    out: &mut Vec<u8>,
) {
    let mut offset = 0usize;
    let mut first = true;
    while offset < pes.len() {
        let mut pkt = [0xFFu8; TS_PACKET_SIZE];
        pkt[0] = TS_SYNC_BYTE;
        pkt[1] = (if first { 0x40 } else { 0x00 }) | ((pid >> 8) as u8 & 0x1F);
        pkt[2] = (pid & 0xFF) as u8;

        let min_af = if first && pcr_90k.is_some() {
            8usize // af_len(1) + flags(1) + pcr(6)
        } else if first && random_access {
            2usize // af_len(1) + flags(1)
        } else {
            0usize
        };

        let rem_pes = pes.len() - offset;
        let max_payload_without_stuffing = TS_PACKET_SIZE - 4 - min_af;

        if min_af == 0 && rem_pes >= TS_PACKET_SIZE - 4 {
            pkt[3] = 0x10 | (*cc & 0x0F);
            pkt[4..TS_PACKET_SIZE].copy_from_slice(&pes[offset..offset + (TS_PACKET_SIZE - 4)]);
            offset += TS_PACKET_SIZE - 4;
        } else {
            let take_pes = rem_pes.min(max_payload_without_stuffing);
            let total_af_space = (TS_PACKET_SIZE - 4) - take_pes; // >= min_af and >= 1
            pkt[3] = 0x30 | (*cc & 0x0F); // adaptation + payload
            let af_len = total_af_space - 1;
            pkt[4] = af_len as u8;
            if af_len >= 1 {
                let mut flags = 0u8;
                if first && random_access {
                    flags |= 0x40; // random_access_indicator
                }
                if first && pcr_90k.is_some() && af_len >= 7 {
                    flags |= 0x10; // PCR_flag
                }
                pkt[5] = flags;
                if (flags & 0x10) != 0 {
                    let base = pcr_90k.unwrap_or(0) & 0x1_FFFF_FFFF;
                    pkt[6] = (base >> 25) as u8;
                    pkt[7] = (base >> 17) as u8;
                    pkt[8] = (base >> 9) as u8;
                    pkt[9] = (base >> 1) as u8;
                    pkt[10] = (((base & 1) as u8) << 7) | 0x7E;
                    pkt[11] = 0x00;
                }
            }
            let pay_start = 4 + total_af_space;
            pkt[pay_start..TS_PACKET_SIZE].copy_from_slice(&pes[offset..offset + take_pes]);
            offset += take_pes;
        }

        *cc = (*cc + 1) & 0x0F;
        first = false;
        out.extend_from_slice(&pkt);
    }
}

pub fn encode_pts_33(pts_90k: u64) -> [u8; 5] {
    let p = pts_90k & 0x1_FFFF_FFFF;
    [
        0x21 | ((((p >> 30) & 0x07) as u8) << 1),
        ((p >> 22) & 0xFF) as u8,
        0x01 | ((((p >> 15) & 0x7F) as u8) << 1),
        ((p >> 7) & 0xFF) as u8,
        0x01 | (((p & 0x7F) as u8) << 1),
    ]
}

pub fn mpeg2_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04C1_1DB7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}
