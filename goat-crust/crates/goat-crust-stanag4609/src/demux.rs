//! Streaming ISO/IEC 13818-1 (188-byte) MPEG-2 Transport Stream demultiplexer for STANAG 4609.

use goat_crust_klv::ber::find_smpte_ul_offset;
use std::collections::HashMap;
use std::time::Instant;

pub const TS_PACKET_SIZE: usize = 188;
pub const TS_SYNC_BYTE: u8 = 0x47;
const MAX_GOP_BUFFER_BYTES: usize = 2 * 1024 * 1024;
const MAX_AU_BUFFER_BYTES: usize = 2 * 1024 * 1024;

/// Events emitted synchronously by [`MpegTsDemuxer::feed`] and [`MpegTsDemuxer::flush_pending`].
pub trait MpegTsDemuxListener {
    fn on_aligned_ts_packets(&mut self, _ts_bytes: &[u8]) {}

    fn on_klv_pes_packet(
        &mut self,
        program_number: i32,
        pid: u16,
        stream_type: u8,
        pts_90k: i64,
        klv_pes_payload: &[u8],
    );

    fn on_video_access_unit(
        &mut self,
        _program_number: i32,
        _video_stream_type: u8,
        _pts_90k: i64,
        _keyframe: bool,
        _au_ts_packets: &[u8],
        _video_elementary_bytes: &[u8],
    ) {
    }

    fn on_stream_discontinuity(&mut self) {}
}

#[derive(Default)]
struct PesAssembler {
    program_number: i32,
    pid: u16,
    stream_type: u8,
    buf: Vec<u8>,
    raw_ts_buf: Vec<u8>,
    pts_90k: i64,
    expected_pes_payload_len: isize,
    started: bool,
}

impl PesAssembler {
    fn new(program_number: i32, pid: u16, stream_type: u8) -> Self {
        Self {
            program_number,
            pid,
            stream_type,
            buf: Vec::with_capacity(512),
            raw_ts_buf: Vec::with_capacity(564),
            pts_90k: -1,
            expected_pes_payload_len: -1,
            started: false,
        }
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.raw_ts_buf.clear();
        self.pts_90k = -1;
        self.expected_pes_payload_len = -1;
        self.started = false;
    }
}

/// Pure-Rust stateful STANAG 4609 MPEG-TS demultiplexer matching `MpegTsDemuxer.java`.
pub struct MpegTsDemuxer {
    residual: Vec<u8>,
    pmt_pid_to_program: HashMap<u16, i32>,
    pid_to_stream_type: HashMap<u16, u8>,
    pid_to_program: HashMap<u16, i32>,
    klv_assemblers: HashMap<u16, PesAssembler>,

    last_pat_packet: Option<[u8; TS_PACKET_SIZE]>,
    last_pmt_packets: HashMap<u16, [u8; TS_PACKET_SIZE]>,
    last_sps_ts_packet: Option<[u8; TS_PACKET_SIZE]>,
    last_pps_ts_packet: Option<[u8; TS_PACKET_SIZE]>,
    last_sps_es_slice: Option<Vec<u8>>,
    last_pps_es_slice: Option<Vec<u8>>,
    last_klv_ts_bytes: Option<Vec<u8>>,

    gop_starts_with_sps: bool,
    gop_ts_ring: Vec<u8>,
    gop_has_keyframe: bool,

    current_au_ts_buf: Vec<u8>,
    current_au_es_buf: Vec<u8>,
    current_au_started: bool,
    current_au_keyframe: bool,
    current_au_has_sps: bool,
    current_au_has_pps: bool,
    current_au_program: i32,
    current_au_pts_90k: i64,

    last_keyframe_au_ts: Option<Vec<u8>>,
    last_keyframe_au_es: Option<Vec<u8>>,
    total_ts_packets: u64,
    total_klv_packets: u64,
    video_codec_stream_type: u8,
    active_video_pid: Option<u16>,
    last_feed_instant: Option<Instant>,
    last_video_pts_90k: i64,
    last_keyframe_pts_90k: i64,
    pending_discontinuity_notify: bool,
}

impl Default for MpegTsDemuxer {
    fn default() -> Self {
        Self::new()
    }
}

impl MpegTsDemuxer {
    pub fn new() -> Self {
        Self {
            residual: Vec::with_capacity(TS_PACKET_SIZE * 2),
            pmt_pid_to_program: HashMap::new(),
            pid_to_stream_type: HashMap::new(),
            pid_to_program: HashMap::new(),
            klv_assemblers: HashMap::new(),
            last_pat_packet: None,
            last_pmt_packets: HashMap::new(),
            last_sps_ts_packet: None,
            last_pps_ts_packet: None,
            last_sps_es_slice: None,
            last_pps_es_slice: None,
            last_klv_ts_bytes: None,
            gop_starts_with_sps: false,
            gop_ts_ring: Vec::with_capacity(256 * 1024),
            gop_has_keyframe: false,
            current_au_ts_buf: Vec::with_capacity(32 * 1024),
            current_au_es_buf: Vec::with_capacity(32 * 1024),
            current_au_started: false,
            current_au_keyframe: false,
            current_au_has_sps: false,
            current_au_has_pps: false,
            current_au_program: 1,
            current_au_pts_90k: -1,
            last_keyframe_au_ts: None,
            last_keyframe_au_es: None,
            total_ts_packets: 0,
            total_klv_packets: 0,
            video_codec_stream_type: 0x1B,
            active_video_pid: None,
            last_feed_instant: None,
            last_video_pts_90k: -1,
            last_keyframe_pts_90k: -1,
            pending_discontinuity_notify: false,
        }
    }

    pub fn total_ts_packets(&self) -> u64 {
        self.total_ts_packets
    }

    pub fn total_klv_packets(&self) -> u64 {
        self.total_klv_packets
    }

    pub fn video_codec_stream_type(&self) -> u8 {
        self.video_codec_stream_type
    }

    pub fn last_keyframe_au_ts(&self) -> Option<&[u8]> {
        self.last_keyframe_au_ts.as_deref()
    }

    pub fn last_keyframe_au_es(&self) -> Option<&[u8]> {
        self.last_keyframe_au_es.as_deref()
    }

    pub fn last_keyframe_pts_90k(&self) -> i64 {
        self.last_keyframe_pts_90k
    }

    /// Strips an optional RFC 2250 RTP header (`V=2, PT=33`) if present ahead of `0x47`.
    pub fn strip_optional_rtp_header(data: &[u8]) -> &[u8] {
        if data.len() >= TS_PACKET_SIZE && data[0] == TS_SYNC_BYTE {
            return data;
        }
        if data.len() >= 12 + TS_PACKET_SIZE {
            let v = (data[0] >> 6) & 0x03;
            let pt = data[1] & 0x7F;
            if v == 2 && pt == 33 {
                let cc = (data[0] & 0x0F) as usize;
                let ext = (data[0] & 0x10) != 0;
                let mut hdr_len = 12 + cc * 4;
                if ext && data.len() >= hdr_len + 4 {
                    let ext_words =
                        u16::from_be_bytes([data[hdr_len + 2], data[hdr_len + 3]]) as usize;
                    hdr_len += 4 + ext_words * 4;
                }
                if hdr_len < data.len()
                    && (data.len() - hdr_len) >= TS_PACKET_SIZE
                    && data[hdr_len] == TS_SYNC_BYTE
                {
                    return &data[hdr_len..];
                }
            }
        }
        data
    }

    pub fn snapshot_instant_join_gop_ts(&self) -> Vec<u8> {
        if self.gop_ts_ring.is_empty() && self.last_pat_packet.is_none() {
            return Vec::new();
        }
        let mut out = Vec::with_capacity(self.gop_ts_ring.len() + 752);
        if let Some(pat) = &self.last_pat_packet {
            out.extend_from_slice(pat);
        }
        for pmt in self.last_pmt_packets.values() {
            out.extend_from_slice(pmt);
        }
        if let Some(sps) = &self.last_sps_ts_packet {
            if !self.gop_starts_with_sps {
                out.extend_from_slice(sps);
                if let Some(pps) = &self.last_pps_ts_packet {
                    out.extend_from_slice(pps);
                }
            }
        }
        out.extend_from_slice(&self.gop_ts_ring);
        out
    }

    pub fn feed(&mut self, data: &[u8], listener: &mut dyn MpegTsDemuxListener) {
        if data.is_empty() {
            return;
        }

        let now = Instant::now();
        if let Some(prev) = self.last_feed_instant {
            if now.duration_since(prev).as_millis() > 2_500 && self.total_ts_packets > 0 {
                if self.current_au_started && !self.current_au_ts_buf.is_empty() {
                    self.flush_video_access_unit(listener);
                }
                self.reset_for_discontinuity();
                self.pending_discontinuity_notify = true;
            }
        }
        self.last_feed_instant = Some(now);

        let combined: Vec<u8>;
        let work: &[u8] = if !self.residual.is_empty() {
            let mut c = Vec::with_capacity(self.residual.len() + data.len());
            c.extend_from_slice(&self.residual);
            c.extend_from_slice(data);
            self.residual.clear();
            combined = c;
            &combined
        } else {
            data
        };

        let work_len = work.len();
        let mut pos = 0usize;
        let mut aligned_run_start: Option<usize> = None;
        let mut aligned_run_bytes = 0usize;

        while pos + TS_PACKET_SIZE <= work_len {
            if work[pos] != TS_SYNC_BYTE {
                if let Some(start) = aligned_run_start.take() {
                    if aligned_run_bytes > 0 {
                        listener.on_aligned_ts_packets(&work[start..start + aligned_run_bytes]);
                        aligned_run_bytes = 0;
                    }
                }
                let mut sync_found = None;
                for s in (pos + 1)..=(work_len - TS_PACKET_SIZE) {
                    if work[s] == TS_SYNC_BYTE
                        && (s + TS_PACKET_SIZE == work_len
                            || work[s + TS_PACKET_SIZE] == TS_SYNC_BYTE)
                    {
                        sync_found = Some(s);
                        break;
                    }
                }
                match sync_found {
                    Some(s) => pos = s,
                    None => {
                        pos = work_len;
                        break;
                    }
                }
            }

            if aligned_run_start.is_none() {
                aligned_run_start = Some(pos);
            }
            aligned_run_bytes += TS_PACKET_SIZE;
            let pkt: &[u8; TS_PACKET_SIZE] = work[pos..pos + TS_PACKET_SIZE].try_into().unwrap();
            self.process_single_ts_packet(pkt, listener);
            pos += TS_PACKET_SIZE;
        }

        if let Some(start) = aligned_run_start {
            if aligned_run_bytes > 0 {
                listener.on_aligned_ts_packets(&work[start..start + aligned_run_bytes]);
            }
        }

        let rem = work_len - pos;
        if rem > 0 && rem < TS_PACKET_SIZE * 2 {
            self.residual.extend_from_slice(&work[pos..]);
        }

        if self.pending_discontinuity_notify {
            self.pending_discontinuity_notify = false;
            listener.on_stream_discontinuity();
        }
    }

    pub fn flush_pending(&mut self, listener: &mut dyn MpegTsDemuxListener) {
        if self.current_au_started && !self.current_au_ts_buf.is_empty() {
            self.flush_video_access_unit(listener);
            self.current_au_ts_buf.clear();
            self.current_au_es_buf.clear();
            self.current_au_started = false;
        }
        let pids: Vec<u16> = self.klv_assemblers.keys().copied().collect();
        for pid in pids {
            if let Some(mut asm) = self.klv_assemblers.remove(&pid) {
                if asm.started && asm.buf.len() >= 18 {
                    self.flush_klv_assembler(&asm, listener);
                }
                asm.reset();
                self.klv_assemblers.insert(pid, asm);
            }
        }
    }

    fn reset_for_discontinuity(&mut self) {
        self.gop_ts_ring.clear();
        self.gop_has_keyframe = false;
        self.gop_starts_with_sps = false;
        self.last_sps_ts_packet = None;
        self.last_pps_ts_packet = None;
        self.last_sps_es_slice = None;
        self.last_pps_es_slice = None;
        self.last_klv_ts_bytes = None;
        self.current_au_ts_buf.clear();
        self.current_au_es_buf.clear();
        self.current_au_started = false;
        self.current_au_keyframe = false;
        self.current_au_has_sps = false;
        self.current_au_has_pps = false;
        self.last_keyframe_au_ts = None;
        self.last_keyframe_au_es = None;
        self.last_video_pts_90k = -1;
        self.last_keyframe_pts_90k = -1;
        for pa in self.klv_assemblers.values_mut() {
            pa.reset();
        }
    }

    fn process_single_ts_packet(
        &mut self,
        pkt: &[u8; TS_PACKET_SIZE],
        listener: &mut dyn MpegTsDemuxListener,
    ) {
        self.total_ts_packets += 1;
        let b1 = pkt[1];
        let b2 = pkt[2];
        let b3 = pkt[3];

        if (b1 & 0x80) != 0 {
            return; // TEI set
        }
        let pusi = (b1 & 0x40) != 0;
        let pid = (((b1 & 0x1F) as u16) << 8) | (b2 as u16);
        if pid == 0x1FFF {
            return;
        }

        let afc = (b3 >> 4) & 0x03;
        let mut payload_off = 4usize;
        let mut random_access_indicator = false;
        if afc == 2 {
            return;
        } else if afc == 3 {
            let af_len = pkt[payload_off] as usize;
            if af_len > 0 && payload_off + 1 < TS_PACKET_SIZE {
                random_access_indicator = (pkt[payload_off + 1] & 0x40) != 0;
            }
            payload_off += 1 + af_len;
        }
        if payload_off >= TS_PACKET_SIZE {
            return;
        }
        let payload = &pkt[payload_off..];

        if pid == 0x0000 {
            self.last_pat_packet = Some(*pkt);
            self.parse_pat(payload, pusi);
            return;
        }

        if let Some(&prog_for_pmt) = self.pmt_pid_to_program.get(&pid) {
            self.last_pmt_packets.insert(pid, *pkt);
            self.parse_pmt(prog_for_pmt, payload, pusi, listener);
            return;
        }

        let mut stream_type = self.pid_to_stream_type.get(&pid).copied();
        if stream_type.is_none() && pusi && looks_like_klv_pes_start(payload) {
            stream_type = Some(0x06);
            self.pid_to_stream_type.insert(pid, 0x06);
            self.pid_to_program.entry(pid).or_insert(1);
        }

        let Some(st) = stream_type else {
            return;
        };

        if st == 0x1B || st == 0x24 || st == 0x02 {
            self.video_codec_stream_type = st;
            let mut has_sps = false;
            let mut has_idr = false;
            let mut has_pps = false;
            let mut es_slice = payload;
            let mut pes_pts_90k = -1i64;
            if pusi {
                pes_pts_90k = extract_video_pes_pts_90k(payload);
                es_slice = skip_video_pes_header(payload);
            }
            if (st == 0x1B || st == 0x24)
                && es_slice.len() > 4
                && (pusi
                    || (self.current_au_started
                        && (!self.current_au_keyframe || !self.current_au_has_pps)
                        && self.current_au_es_buf.len() < 16_384))
            {
                let flags = scan_video_keyframe_nals(st, es_slice);
                has_sps = (flags & 1) != 0;
                has_idr = (flags & 2) != 0;
                has_pps = (flags & 4) != 0;
            }
            let is_keyframe_start = pusi && (random_access_indicator || has_sps || has_idr);
            if pusi && pes_pts_90k >= 0 {
                let backward_jump = self.last_video_pts_90k >= 0
                    && pes_pts_90k < self.last_video_pts_90k
                    && (self.last_video_pts_90k - pes_pts_90k) > 45_000
                    && (self.last_video_pts_90k - pes_pts_90k) < 0x1_C000_0000;
                let keyframe_backward = is_keyframe_start
                    && self.last_keyframe_pts_90k >= 0
                    && pes_pts_90k < self.last_keyframe_pts_90k
                    && (self.last_keyframe_pts_90k - pes_pts_90k) < 0x1_C000_0000;
                let forward_jump = self.last_video_pts_90k >= 0
                    && pes_pts_90k > self.last_video_pts_90k
                    && (pes_pts_90k - self.last_video_pts_90k) > 900_000
                    && (pes_pts_90k - self.last_video_pts_90k) < 0x1_C000_0000;
                if backward_jump || keyframe_backward || forward_jump {
                    if self.current_au_started && !self.current_au_ts_buf.is_empty() {
                        self.flush_video_access_unit(listener);
                    }
                    self.reset_for_discontinuity();
                    self.pending_discontinuity_notify = true;
                }
                self.last_video_pts_90k = pes_pts_90k;
                if is_keyframe_start {
                    self.last_keyframe_pts_90k = pes_pts_90k;
                }
            }

            if has_sps && !es_slice.is_empty() {
                self.last_sps_ts_packet = Some(*pkt);
                self.last_sps_es_slice = Some(es_slice.to_vec());
                if has_pps {
                    self.last_pps_ts_packet = None;
                    self.last_pps_es_slice = None;
                }
            } else if has_pps && !es_slice.is_empty() {
                self.last_pps_ts_packet = Some(*pkt);
                self.last_pps_es_slice = Some(es_slice.to_vec());
            }

            if pusi {
                if self.current_au_started && !self.current_au_ts_buf.is_empty() {
                    self.flush_video_access_unit(listener);
                }
                self.current_au_ts_buf.clear();
                self.current_au_es_buf.clear();
                self.current_au_started = true;
                self.current_au_keyframe = is_keyframe_start;
                self.current_au_has_sps = has_sps;
                self.current_au_has_pps = has_pps;
                self.current_au_program = self.pid_to_program.get(&pid).copied().unwrap_or(1);
                self.current_au_pts_90k = pes_pts_90k;
                if is_keyframe_start {
                    let mut pre_ts = Vec::new();
                    self.write_self_contained_ts_preamble(&mut pre_ts, has_sps, has_pps);
                    self.current_au_ts_buf.extend_from_slice(&pre_ts);

                    let mut pre_es = Vec::new();
                    self.write_self_contained_es_preamble(&mut pre_es, has_sps, has_pps);
                    self.current_au_es_buf.extend_from_slice(&pre_es);
                }
            } else if self.current_au_started {
                if has_sps {
                    self.current_au_has_sps = true;
                }
                if has_pps {
                    self.current_au_has_pps = true;
                }
                if !self.current_au_keyframe && (random_access_indicator || has_sps || has_idr) {
                    self.current_au_keyframe = true;
                    if self.current_au_pts_90k >= 0 {
                        self.last_keyframe_pts_90k = self.current_au_pts_90k;
                    }
                    let prior_ts = std::mem::take(&mut self.current_au_ts_buf);
                    let mut new_ts = Vec::with_capacity(prior_ts.len() + 1024);
                    self.write_self_contained_ts_preamble(
                        &mut new_ts,
                        self.current_au_has_sps,
                        self.current_au_has_pps,
                    );
                    new_ts.extend_from_slice(&prior_ts);
                    self.current_au_ts_buf = new_ts;

                    let prior_es = std::mem::take(&mut self.current_au_es_buf);
                    let mut new_es = Vec::with_capacity(prior_es.len() + 256);
                    self.write_self_contained_es_preamble(
                        &mut new_es,
                        self.current_au_has_sps,
                        self.current_au_has_pps,
                    );
                    new_es.extend_from_slice(&prior_es);
                    self.current_au_es_buf = new_es;

                    self.gop_ts_ring.clear();
                    self.gop_has_keyframe = true;
                    self.gop_starts_with_sps = self.current_au_has_sps;
                    if prior_ts.len() <= MAX_GOP_BUFFER_BYTES {
                        self.gop_ts_ring.extend_from_slice(&prior_ts);
                    }
                }
            }

            if self.current_au_started {
                if self.current_au_ts_buf.len() + TS_PACKET_SIZE <= MAX_AU_BUFFER_BYTES {
                    self.current_au_ts_buf.extend_from_slice(pkt);
                }
                if !es_slice.is_empty()
                    && self.current_au_es_buf.len() + es_slice.len() <= MAX_AU_BUFFER_BYTES
                {
                    self.current_au_es_buf.extend_from_slice(es_slice);
                }
            }
            if is_keyframe_start {
                self.gop_ts_ring.clear();
                self.gop_has_keyframe = true;
                self.gop_starts_with_sps = has_sps;
            }
            if self.gop_has_keyframe || self.gop_ts_ring.len() < 256 * 1024 {
                if self.gop_ts_ring.len() + TS_PACKET_SIZE > MAX_GOP_BUFFER_BYTES {
                    self.gop_ts_ring.clear();
                }
                self.gop_ts_ring.extend_from_slice(pkt);
            }
        } else if st == 0x06 || st == 0x15 {
            if self.gop_ts_ring.len() + TS_PACKET_SIZE <= MAX_GOP_BUFFER_BYTES {
                self.gop_ts_ring.extend_from_slice(pkt);
            }
            if self.current_au_started
                && self.current_au_ts_buf.len() + TS_PACKET_SIZE <= MAX_AU_BUFFER_BYTES
            {
                self.current_au_ts_buf.extend_from_slice(pkt);
            }
            self.assemble_klv_pes(pid, st, pkt, payload, pusi, listener);
        }
    }

    fn parse_pat(&mut self, payload: &[u8], pusi: bool) {
        let mut idx = 0usize;
        if pusi {
            if payload.is_empty() {
                return;
            }
            idx += 1 + (payload[0] as usize);
        }
        if idx + 8 > payload.len() || payload[idx] != 0x00 {
            return;
        }
        let section_len = (((payload[idx + 1] & 0x0F) as usize) << 8) | (payload[idx + 2] as usize);
        let sec_end = payload.len().min((idx + 3 + section_len).saturating_sub(4));
        let mut p = idx + 8;
        let mut next_map = HashMap::new();
        while p + 4 <= sec_end {
            let prog_num = u16::from_be_bytes([payload[p], payload[p + 1]]) as i32;
            let pmt_pid = (((payload[p + 2] & 0x1F) as u16) << 8) | (payload[p + 3] as u16);
            if prog_num != 0 {
                next_map.insert(pmt_pid, prog_num);
            }
            p += 4;
        }
        if !next_map.is_empty() {
            self.last_pmt_packets.retain(|k, _| next_map.contains_key(k));
            self.pmt_pid_to_program = next_map;
        }
    }

    fn parse_pmt(
        &mut self,
        program_number: i32,
        payload: &[u8],
        pusi: bool,
        listener: &mut dyn MpegTsDemuxListener,
    ) {
        let mut idx = 0usize;
        if pusi {
            if payload.is_empty() {
                return;
            }
            idx += 1 + (payload[0] as usize);
        }
        if idx + 12 > payload.len() || payload[idx] != 0x02 {
            return;
        }
        let section_len = (((payload[idx + 1] & 0x0F) as usize) << 8) | (payload[idx + 2] as usize);
        let prog_info_len =
            (((payload[idx + 10] & 0x0F) as usize) << 8) | (payload[idx + 11] as usize);
        let sec_end = payload.len().min((idx + 3 + section_len).saturating_sub(4));
        let mut p = idx + 12 + prog_info_len;
        while p + 5 <= sec_end {
            let st = payload[p];
            let elem_pid = (((payload[p + 1] & 0x1F) as u16) << 8) | (payload[p + 2] as u16);
            let es_info_len = (((payload[p + 3] & 0x0F) as usize) << 8) | (payload[p + 4] as usize);
            let desc_start = p + 5;
            let desc_end = sec_end.min(desc_start + es_info_len);

            if st == 0x1B || st == 0x24 || st == 0x02 || st == 0x15 {
                if st == 0x1B || st == 0x24 || st == 0x02 {
                    if (self.active_video_pid.is_some() && self.active_video_pid != Some(elem_pid))
                        || (self.gop_has_keyframe && self.video_codec_stream_type != st)
                    {
                        if self.current_au_started && !self.current_au_ts_buf.is_empty() {
                            self.flush_video_access_unit(listener);
                        }
                        self.reset_for_discontinuity();
                        self.pending_discontinuity_notify = true;
                    }
                    self.active_video_pid = Some(elem_pid);
                }
                self.pid_to_stream_type.insert(elem_pid, st);
                self.pid_to_program.insert(elem_pid, program_number);
            } else if st == 0x06
                && (has_klva_descriptor(&payload[desc_start..desc_end])
                    || !self.pid_to_stream_type.contains_key(&elem_pid))
            {
                self.pid_to_stream_type.insert(elem_pid, 0x06);
                self.pid_to_program.insert(elem_pid, program_number);
            }
            p += 5 + es_info_len;
        }
    }

    fn write_self_contained_ts_preamble(
        &self,
        out: &mut Vec<u8>,
        au_already_has_sps: bool,
        au_already_has_pps: bool,
    ) {
        if let Some(pat) = &self.last_pat_packet {
            out.extend_from_slice(pat);
        }
        for pmt in self.last_pmt_packets.values() {
            out.extend_from_slice(pmt);
        }
        if !au_already_has_sps {
            if let Some(sps) = &self.last_sps_ts_packet {
                out.extend_from_slice(sps);
            }
        }
        if !au_already_has_pps {
            if let Some(pps) = &self.last_pps_ts_packet {
                out.extend_from_slice(pps);
            }
        }
        if let Some(klv) = &self.last_klv_ts_bytes {
            if klv.len() >= TS_PACKET_SIZE {
                out.extend_from_slice(klv);
            }
        }
    }

    fn write_self_contained_es_preamble(
        &self,
        out: &mut Vec<u8>,
        au_already_has_sps: bool,
        au_already_has_pps: bool,
    ) {
        if !au_already_has_sps {
            if let Some(sps) = &self.last_sps_es_slice {
                out.extend_from_slice(sps);
            }
        }
        if !au_already_has_pps {
            if let Some(pps) = &self.last_pps_es_slice {
                out.extend_from_slice(pps);
            }
        }
    }

    fn flush_video_access_unit(&mut self, listener: &mut dyn MpegTsDemuxListener) {
        if !self.current_au_ts_buf.is_empty() {
            let au_ts = self.current_au_ts_buf.clone();
            let au_es = self.current_au_es_buf.clone();
            if self.current_au_keyframe {
                self.last_keyframe_au_ts = Some(au_ts.clone());
                self.last_keyframe_au_es = Some(au_es.clone());
            }
            listener.on_video_access_unit(
                self.current_au_program,
                self.video_codec_stream_type,
                self.current_au_pts_90k,
                self.current_au_keyframe,
                &au_ts,
                &au_es,
            );
        }
    }

    fn assemble_klv_pes(
        &mut self,
        pid: u16,
        stream_type: u8,
        pkt: &[u8; TS_PACKET_SIZE],
        payload: &[u8],
        pusi: bool,
        listener: &mut dyn MpegTsDemuxListener,
    ) {
        let prog = self.pid_to_program.get(&pid).copied().unwrap_or(1);
        let mut asm = self
            .klv_assemblers
            .remove(&pid)
            .unwrap_or_else(|| PesAssembler::new(prog, pid, stream_type));

        if pusi {
            if asm.started && asm.buf.len() >= 18 {
                self.flush_klv_assembler(&asm, listener);
            }
            asm.reset();
            if payload.len() >= 6 && payload[0..3] == [0x00, 0x00, 0x01] {
                let pes_stream_id = payload[3];
                let pes_packet_len = u16::from_be_bytes([payload[4], payload[5]]) as usize;
                let pay_off =
                    if pes_stream_id == 0xBF || payload.len() < 9 || (payload[6] & 0xC0) != 0x80 {
                        if pes_packet_len > 0 {
                            asm.expected_pes_payload_len = pes_packet_len as isize;
                        }
                        6usize
                    } else {
                        let flags2 = payload[7];
                        let pes_hdr_data_len = payload[8] as usize;
                        let off = 9 + pes_hdr_data_len;
                        if off > payload.len() {
                            self.klv_assemblers.insert(pid, asm);
                            return;
                        }
                        if (flags2 & 0x80) != 0 && pes_hdr_data_len >= 5 && payload.len() >= 14 {
                            asm.pts_90k = decode_pts_33(&payload[9..14]);
                        }
                        if pes_packet_len > 0 {
                            let hdr_total = 3 + pes_hdr_data_len;
                            asm.expected_pes_payload_len =
                                pes_packet_len.saturating_sub(hdr_total) as isize;
                        }
                        off
                    };
                asm.started = true;
                asm.buf.extend_from_slice(&payload[pay_off..]);
                if asm.raw_ts_buf.len() + TS_PACKET_SIZE <= 16 * TS_PACKET_SIZE {
                    asm.raw_ts_buf.extend_from_slice(pkt);
                }
            }
        } else if asm.started {
            asm.buf.extend_from_slice(payload);
            if asm.raw_ts_buf.len() + TS_PACKET_SIZE <= 16 * TS_PACKET_SIZE {
                asm.raw_ts_buf.extend_from_slice(pkt);
            }
        }

        if asm.started
            && asm.expected_pes_payload_len > 0
            && asm.buf.len() >= (asm.expected_pes_payload_len as usize)
        {
            self.flush_klv_assembler(&asm, listener);
            asm.reset();
        }
        self.klv_assemblers.insert(pid, asm);
    }

    fn flush_klv_assembler(&mut self, asm: &PesAssembler, listener: &mut dyn MpegTsDemuxListener) {
        let slice = if asm.expected_pes_payload_len > 0
            && asm.buf.len() > (asm.expected_pes_payload_len as usize)
        {
            &asm.buf[..asm.expected_pes_payload_len as usize]
        } else {
            &asm.buf[..]
        };
        if find_smpte_ul_offset(slice, 0).is_some() {
            self.total_klv_packets += 1;
            if asm.raw_ts_buf.len() >= TS_PACKET_SIZE {
                self.last_klv_ts_bytes = Some(asm.raw_ts_buf.clone());
            }
            listener.on_klv_pes_packet(
                asm.program_number,
                asm.pid,
                asm.stream_type,
                asm.pts_90k,
                slice,
            );
        }
    }
}

fn has_klva_descriptor(desc: &[u8]) -> bool {
    let mut p = 0usize;
    while p + 2 <= desc.len() {
        let tag = desc[p];
        let d_len = desc[p + 1] as usize;
        if tag == 0x05 && d_len >= 4 && p + 6 <= desc.len() && &desc[p + 2..p + 6] == b"KLVA" {
            return true;
        }
        p += 2 + d_len;
    }
    false
}

fn skip_video_pes_header(payload: &[u8]) -> &[u8] {
    if payload.len() >= 9 && payload[0..3] == [0x00, 0x00, 0x01] {
        let hdr_len = payload[8] as usize;
        let es_off = 9 + hdr_len;
        if es_off <= payload.len() {
            return &payload[es_off..];
        }
    }
    payload
}

fn extract_video_pes_pts_90k(payload: &[u8]) -> i64 {
    if payload.len() >= 14 && payload[0..3] == [0x00, 0x00, 0x01] {
        let flags2 = payload[7];
        let hdr_len = payload[8] as usize;
        if (flags2 & 0x80) != 0 && hdr_len >= 5 {
            return decode_pts_33(&payload[9..14]);
        }
    }
    -1
}

fn scan_video_keyframe_nals(stream_type: u8, buf: &[u8]) -> u8 {
    if buf.len() < 4 {
        return 0;
    }
    let mut flags = 0u8;
    let end = buf.len() - 4;
    for i in 0..=end {
        if buf[i] == 0x00 && buf[i + 1] == 0x00 {
            let nal_idx = if buf[i + 2] == 0x01 {
                Some(i + 3)
            } else if i + 4 < buf.len() && buf[i + 2] == 0x00 && buf[i + 3] == 0x01 {
                Some(i + 4)
            } else {
                None
            };
            if let Some(ni) = nal_idx {
                if ni < buf.len() {
                    let hdr = buf[ni];
                    if (hdr & 0x80) == 0 {
                        if stream_type == 0x24 {
                            let hevc_type = (hdr >> 1) & 0x3F;
                            if hevc_type == 32 || hevc_type == 33 {
                                flags |= 1;
                            }
                            if (16..=21).contains(&hevc_type) {
                                flags |= 2;
                            }
                            if hevc_type == 34 {
                                flags |= 4;
                            }
                        } else {
                            let nal_type = hdr & 0x1F;
                            if nal_type == 7 {
                                flags |= 1;
                            }
                            if nal_type == 5 {
                                flags |= 2;
                            }
                            if nal_type == 8 {
                                flags |= 4;
                            }
                        }
                    }
                }
            }
        }
    }
    flags
}

fn looks_like_klv_pes_start(payload: &[u8]) -> bool {
    if payload.len() < 22 || payload[0..3] != [0x00, 0x00, 0x01] {
        return false;
    }
    let stream_id = payload[3];
    if stream_id != 0xBD && stream_id != 0xBF && stream_id != 0xFC {
        return false;
    }
    let pay_start = if stream_id == 0xBF || (payload[6] & 0xC0) != 0x80 {
        6usize
    } else {
        9 + (payload[8] as usize)
    };
    if pay_start + 16 > payload.len() {
        return false;
    }
    let probe_end = payload.len().min(pay_start + 24);
    find_smpte_ul_offset(&payload[pay_start..probe_end], 0).is_some()
}

pub fn decode_pts_33(b: &[u8]) -> i64 {
    let p32_30 = ((b[0] >> 1) & 0x07) as i64;
    let p29_15 = ((b[1] as i64) << 7) | (((b[2] >> 1) & 0x7F) as i64);
    let p14_0 = ((b[3] as i64) << 7) | (((b[4] >> 1) & 0x7F) as i64);
    (p32_30 << 30) | (p29_15 << 15) | p14_0
}
