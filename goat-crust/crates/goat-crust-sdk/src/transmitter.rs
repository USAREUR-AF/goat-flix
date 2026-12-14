//! GOAT Pattern 3 STANAG 4609 Full Motion Video Transmitter over Eclipse Zenoh 1.x mTLS.

use crate::config::GoatTransmitterConfig;
use crate::formatter::{
    cop_state_key, feed_catalog_key, format_feed_catalog_json_bytes, format_telemetry_json_bytes,
    presence_key, resolve_uas_id, volatile_klv_key, volatile_telemetry_key, volatile_ts_key,
    SCHEMA_ATTEST_FEEDS_V1, SCHEMA_GOAT_FMV_TELEMETRY_V1,
};
use goat_crust_stanag4609::{
    parse_klv_pes_payload, stream_ts_file, FmvTelemetry, MpegTsDemuxListener, MpegTsDemuxer,
    SeaLevelTerrain, TerrainElevationProvider, TS_PACKET_SIZE,
};
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;
use zenoh::bytes::Encoding;
use zenoh::liveliness::LivelinessToken;
use zenoh::qos::CongestionControl;
use zenoh::{Session, Wait};

const CATALOG_INTERVAL_SEC: f64 = 5.0;

struct UasPublishState {
    uas_id: String,
    token: Option<LivelinessToken>,
    last_state_send: Option<Instant>,
    last_telemetry_send: Option<Instant>,
    last_telemetry_stream_sec: f64,
    last_catalog_send: Option<Instant>,
    first_frame_instant: Option<Instant>,
    telemetry_frame_count: u64,
    last_snapshot: Option<FmvTelemetry>,
}

impl UasPublishState {
    fn new(uas_id: String) -> Self {
        Self {
            uas_id,
            token: None,
            last_state_send: None,
            last_telemetry_send: None,
            last_telemetry_stream_sec: -1.0,
            last_catalog_send: None,
            first_frame_instant: None,
            telemetry_frame_count: 0,
            last_snapshot: None,
        }
    }
}

struct StreamDemuxState {
    demuxer: MpegTsDemuxer,
    klv_bound: bool,
    replayed_initial_idr: bool,
    latest_telemetry: Option<FmvTelemetry>,
}

impl StreamDemuxState {
    fn new() -> Self {
        Self {
            demuxer: MpegTsDemuxer::new(),
            klv_bound: false,
            replayed_initial_idr: false,
            latest_telemetry: None,
        }
    }
}

enum PendingDemuxEvent {
    AlignedTs(usize),
    KlvPes {
        program_number: i32,
        pts_90k: i64,
        payload: Vec<u8>,
    },
    VideoAu {
        video_stream_type: u8,
        pts_90k: i64,
        keyframe: bool,
        au_ts_packets: Vec<u8>,
    },
}

struct EventBuffer {
    events: Vec<PendingDemuxEvent>,
}

impl MpegTsDemuxListener for EventBuffer {
    fn on_aligned_ts_packets(&mut self, ts_bytes: &[u8]) {
        self.events
            .push(PendingDemuxEvent::AlignedTs(ts_bytes.len() / TS_PACKET_SIZE));
    }

    fn on_klv_pes_packet(
        &mut self,
        program_number: i32,
        _pid: u16,
        _stream_type: u8,
        pts_90k: i64,
        klv_pes_payload: &[u8],
    ) {
        self.events.push(PendingDemuxEvent::KlvPes {
            program_number,
            pts_90k,
            payload: klv_pes_payload.to_vec(),
        });
    }

    fn on_video_access_unit(
        &mut self,
        _program_number: i32,
        video_stream_type: u8,
        pts_90k: i64,
        keyframe: bool,
        au_ts_packets: &[u8],
        _video_elementary_bytes: &[u8],
    ) {
        self.events.push(PendingDemuxEvent::VideoAu {
            video_stream_type,
            pts_90k,
            keyframe,
            au_ts_packets: au_ts_packets.to_vec(),
        });
    }
}

pub type LogCallback = Arc<dyn Fn(&str) + Send + Sync>;
pub type TelemetryPublishedCallback = Arc<dyn Fn(&str, &FmvTelemetry) + Send + Sync>;

/// Thread-safe GOAT STANAG 4609 Zenoh 1.x Transmitter matching `GoatCastTransmitter.java`.
pub struct GoatCastTransmitter {
    config: GoatTransmitterConfig,
    session: Mutex<Option<Session>>,
    active: AtomicBool,
    was_started: AtomicBool,
    last_error: Mutex<Option<String>>,

    terrain_provider: Mutex<Arc<dyn TerrainElevationProvider>>,
    log_listener: Mutex<Option<LogCallback>>,
    telemetry_listener: Mutex<Option<TelemetryPublishedCallback>>,

    uas_by_stream_id: Mutex<HashMap<String, UasPublishState>>,
    demux_by_stream_id: Mutex<HashMap<String, StreamDemuxState>>,

    sent_count: AtomicU64,
    bytes_sent: AtomicU64,
    state_sent_count: AtomicU64,
    telemetry_sent_count: AtomicU64,
    klv_sent_count: AtomicU64,
    ts_au_sent_count: AtomicU64,
    ts_idr_sent_count: AtomicU64,
    catalog_sent_count: AtomicU64,
    ts_packets_demuxed: AtomicU64,
}

impl GoatCastTransmitter {
    pub fn new(config: GoatTransmitterConfig) -> Self {
        Self {
            config,
            session: Mutex::new(None),
            active: AtomicBool::new(false),
            was_started: AtomicBool::new(false),
            last_error: Mutex::new(None),
            terrain_provider: Mutex::new(Arc::new(SeaLevelTerrain)),
            log_listener: Mutex::new(None),
            telemetry_listener: Mutex::new(None),
            uas_by_stream_id: Mutex::new(HashMap::new()),
            demux_by_stream_id: Mutex::new(HashMap::new()),
            sent_count: AtomicU64::new(0),
            bytes_sent: AtomicU64::new(0),
            state_sent_count: AtomicU64::new(0),
            telemetry_sent_count: AtomicU64::new(0),
            klv_sent_count: AtomicU64::new(0),
            ts_au_sent_count: AtomicU64::new(0),
            ts_idr_sent_count: AtomicU64::new(0),
            catalog_sent_count: AtomicU64::new(0),
            ts_packets_demuxed: AtomicU64::new(0),
        }
    }

    pub fn config(&self) -> &GoatTransmitterConfig {
        &self.config
    }

    pub fn set_terrain_elevation_provider(&self, provider: Arc<dyn TerrainElevationProvider>) {
        *self.terrain_provider.lock().unwrap() = provider;
    }

    pub fn set_log_listener<F>(&self, cb: F)
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        *self.log_listener.lock().unwrap() = Some(Arc::new(cb));
    }

    pub fn set_telemetry_published_listener<F>(&self, cb: F)
    where
        F: Fn(&str, &FmvTelemetry) + Send + Sync + 'static,
    {
        *self.telemetry_listener.lock().unwrap() = Some(Arc::new(cb));
    }

    pub fn is_connected(&self) -> bool {
        self.active.load(Ordering::Relaxed)
            && self
                .session
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|s| !s.is_closed())
    }

    pub fn sent_count(&self) -> u64 {
        self.sent_count.load(Ordering::Relaxed)
    }
    pub fn bytes_sent(&self) -> u64 {
        self.bytes_sent.load(Ordering::Relaxed)
    }
    pub fn state_sent_count(&self) -> u64 {
        self.state_sent_count.load(Ordering::Relaxed)
    }
    pub fn telemetry_sent_count(&self) -> u64 {
        self.telemetry_sent_count.load(Ordering::Relaxed)
    }
    pub fn klv_sent_count(&self) -> u64 {
        self.klv_sent_count.load(Ordering::Relaxed)
    }
    pub fn ts_au_sent_count(&self) -> u64 {
        self.ts_au_sent_count.load(Ordering::Relaxed)
    }
    pub fn ts_idr_sent_count(&self) -> u64 {
        self.ts_idr_sent_count.load(Ordering::Relaxed)
    }
    pub fn catalog_sent_count(&self) -> u64 {
        self.catalog_sent_count.load(Ordering::Relaxed)
    }
    pub fn ts_packets_demuxed(&self) -> u64 {
        self.ts_packets_demuxed.load(Ordering::Relaxed)
    }
    pub fn last_error(&self) -> Option<String> {
        self.last_error.lock().unwrap().clone()
    }

    /// Opens the Zenoh 1.x session (performing full TLS/mTLS handshake before returning).
    pub fn start(&self) -> io::Result<()> {
        if self.is_connected() {
            return Ok(());
        }
        self.was_started.store(true, Ordering::Relaxed);
        let zcfg = match self.config.zenoh.build_zenoh_client_config() {
            Ok(c) => c,
            Err(e) => {
                self.record_error(&e.to_string());
                return Err(e);
            }
        };

        match zenoh::open(zcfg).wait() {
            Ok(s) => {
                // Verify at least one router/peer link established in client mode
                let routers: Vec<_> = s.info().routers_zid().wait().collect();
                if routers.is_empty() {
                    let _ = s.close().wait();
                    let err = format!(
                        "Zenoh mTLS handshake / router connect failed for {}",
                        self.config.zenoh.endpoint
                    );
                    self.record_error(&err);
                    return Err(io::Error::new(io::ErrorKind::ConnectionRefused, err));
                }

                *self.session.lock().unwrap() = Some(s);
                self.active.store(true, Ordering::Relaxed);
                *self.last_error.lock().unwrap() = None;
                self.emit_log(&format!(
                    "Connected to GOAT Zenoh router at {} (anchor={})",
                    self.config.zenoh.endpoint, self.config.anchor
                ));
                Ok(())
            }
            Err(e) => {
                let msg = format!("Zenoh session open failed: {e}");
                self.record_error(&msg);
                Err(io::Error::new(io::ErrorKind::ConnectionRefused, msg))
            }
        }
    }

    /// Undeclares all active presence liveliness tokens and closes the Zenoh session.
    pub fn stop(&self) {
        if !self.was_started.swap(false, Ordering::Relaxed) {
            return;
        }
        self.active.store(false, Ordering::Relaxed);

        {
            let mut uas_map = self.uas_by_stream_id.lock().unwrap();
            for st in uas_map.values_mut() {
                if let Some(tok) = st.token.take() {
                    let _ = tok.undeclare().wait();
                }
            }
            uas_map.clear();
        }
        self.demux_by_stream_id.lock().unwrap().clear();

        if let Some(s) = self.session.lock().unwrap().take() {
            let _ = s.close().wait();
        }
        self.emit_log("Stopped GoatCastTransmitter");
    }

    /// Feeds raw STANAG 4609 MPEG-TS (or RFC 2250 RTP-wrapped MP2T) bytes for `stream_id`.
    pub fn feed_ts_bytes(&self, stream_id: &str, ts_bytes: &[u8]) {
        if !self.was_started.load(Ordering::Relaxed) || ts_bytes.is_empty() {
            return;
        }
        let sid = if stream_id.trim().is_empty() {
            "UAS"
        } else {
            stream_id.trim()
        };
        let clean = MpegTsDemuxer::strip_optional_rtp_header(ts_bytes);
        if clean.is_empty() {
            return;
        }

        let mut buf = EventBuffer { events: Vec::new() };
        let (total_pkts, cached_idr_info) = {
            let mut map = self.demux_by_stream_id.lock().unwrap();
            let ctx = map
                .entry(sid.to_string())
                .or_insert_with(StreamDemuxState::new);
            ctx.demuxer.feed(clean, &mut buf);
            let cached = ctx.demuxer.last_keyframe_au_ts().map(|b| {
                (
                    ctx.demuxer.video_codec_stream_type(),
                    ctx.demuxer.last_keyframe_pts_90k(),
                    b.to_vec(),
                )
            });
            (ctx.demuxer.total_ts_packets(), cached)
        };

        self.dispatch_demux_events(sid, buf.events, total_pkts, cached_idr_info);
    }

    /// Flushes any trailing Access Unit or KLV packet buffered in the demuxer for `stream_id`.
    pub fn flush_stream(&self, stream_id: &str) {
        let sid = stream_id.trim();
        if sid.is_empty() {
            return;
        }
        let mut buf = EventBuffer { events: Vec::new() };
        let (total_pkts, cached_idr_info) = {
            let mut map = self.demux_by_stream_id.lock().unwrap();
            let Some(ctx) = map.get_mut(sid) else {
                return;
            };
            ctx.klv_bound = true;
            ctx.demuxer.flush_pending(&mut buf);
            let cached = ctx.demuxer.last_keyframe_au_ts().map(|b| {
                (
                    ctx.demuxer.video_codec_stream_type(),
                    ctx.demuxer.last_keyframe_pts_90k(),
                    b.to_vec(),
                )
            });
            (ctx.demuxer.total_ts_packets(), cached)
        };
        self.dispatch_demux_events(sid, buf.events, total_pkts, cached_idr_info);
    }

    /// Streams a `.ts` file through this transmitter using PTS pacing and optional looping.
    pub fn stream_file(
        &self,
        ts_file: &Path,
        stream_id_hint: Option<&str>,
        speed_multiplier: f64,
        loop_forever: bool,
        stop_signal: impl FnMut() -> bool,
        on_progress: impl FnMut(&str),
    ) -> io::Result<()> {
        stream_ts_file(
            ts_file,
            stream_id_hint,
            speed_multiplier,
            loop_forever,
            stop_signal,
            |sid, chunk| self.feed_ts_bytes(sid, chunk),
            |sid| self.flush_stream(sid),
            on_progress,
        )
    }

    fn dispatch_demux_events(
        &self,
        sid: &str,
        events: Vec<PendingDemuxEvent>,
        total_pkts: u64,
        cached_idr_info: Option<(u8, i64, Vec<u8>)>,
    ) {
        let terrain = self.terrain_provider.lock().unwrap().clone();
        for ev in events {
            match ev {
                PendingDemuxEvent::AlignedTs(n) => {
                    self.ts_packets_demuxed.fetch_add(n as u64, Ordering::Relaxed);
                }
                PendingDemuxEvent::KlvPes {
                    program_number,
                    pts_90k,
                    payload,
                } => {
                    let snaps = parse_klv_pes_payload(
                        &payload,
                        Some(sid),
                        program_number,
                        pts_90k,
                        true,
                        Some(terrain.as_ref()),
                    );
                    for snap in snaps {
                        let (first_bind, should_replay) = {
                            let mut map = self.demux_by_stream_id.lock().unwrap();
                            let ctx = map
                                .entry(sid.to_string())
                                .or_insert_with(StreamDemuxState::new);
                            let fb = !ctx.klv_bound;
                            ctx.klv_bound = true;
                            ctx.latest_telemetry = Some(snap.clone());
                            let sr = fb
                                && !ctx.replayed_initial_idr
                                && self.config.uas_id_override.is_empty()
                                && cached_idr_info.is_some();
                            if sr {
                                ctx.replayed_initial_idr = true;
                            }
                            (fb, sr)
                        };
                        let _ = first_bind;

                        let (f_idx, sec) = {
                            let uas_id =
                                resolve_uas_id(Some(&snap), &self.config.uas_id_override, sid);
                            let mut umap = self.uas_by_stream_id.lock().unwrap();
                            let st = umap
                                .entry(sid.to_string())
                                .or_insert_with(|| UasPublishState::new(uas_id));
                            st.telemetry_frame_count += 1;
                            let now = Instant::now();
                            let first = *st.first_frame_instant.get_or_insert(now);
                            (
                                st.telemetry_frame_count,
                                now.duration_since(first).as_secs_f64(),
                            )
                        };
                        self.publish_telemetry(sid, f_idx, sec, &snap);

                        if should_replay {
                            if let Some((vst, kpts, ref idr_bytes)) = cached_idr_info {
                                self.publish_video_access_unit(
                                    sid,
                                    vst,
                                    kpts,
                                    true,
                                    Some(&snap),
                                    idr_bytes,
                                );
                            }
                        }
                    }
                }
                PendingDemuxEvent::VideoAu {
                    video_stream_type,
                    pts_90k,
                    keyframe,
                    au_ts_packets,
                } => {
                    let (klv_bound, latest_tel) = {
                        let mut map = self.demux_by_stream_id.lock().unwrap();
                        let ctx = map
                            .entry(sid.to_string())
                            .or_insert_with(StreamDemuxState::new);
                        if !ctx.klv_bound
                            && self.config.uas_id_override.is_empty()
                            && total_pkts < 600
                        {
                            continue;
                        }
                        if keyframe {
                            ctx.replayed_initial_idr = true;
                        }
                        (ctx.klv_bound, ctx.latest_telemetry.clone())
                    };
                    let _ = klv_bound;
                    self.publish_video_access_unit(
                        sid,
                        video_stream_type,
                        pts_90k,
                        keyframe,
                        latest_tel.as_ref(),
                        &au_ts_packets,
                    );
                }
            }
        }
    }

    /// Publishes a decoded `FmvTelemetry` frame across configured GOAT state, volatile telemetry,
    /// raw KLV, presence, and feed-catalog topics.
    pub fn publish_telemetry(
        &self,
        stream_id: &str,
        frame_index: u64,
        stream_time_sec: f64,
        snap: &FmvTelemetry,
    ) {
        if !self.was_started.load(Ordering::Relaxed) {
            return;
        }
        let uas_id = resolve_uas_id(Some(snap), &self.config.uas_id_override, stream_id);

        if let Some(cb) = self.telemetry_listener.lock().unwrap().clone() {
            cb(&uas_id, snap);
        }

        let session_clone = self.session.lock().unwrap().clone();
        let Some(s) = session_clone else {
            return;
        };
        if !self.active.load(Ordering::Relaxed) || s.is_closed() {
            return;
        }

        let now = Instant::now();
        let state_interval_sec = (1.0 / self.config.state_rate_hz) * 0.96;
        let tel_interval_sec = (1.0 / self.config.telemetry_rate_hz) * 0.94;
        let stream_interval_sec = (1.0 / self.config.telemetry_rate_hz) * 0.90;

        let (need_token, due_state, due_tel, due_klv, due_catalog) = {
            let mut umap = self.uas_by_stream_id.lock().unwrap();
            let key = if stream_id.trim().is_empty() {
                uas_id.clone()
            } else {
                stream_id.trim().to_string()
            };
            let st = umap
                .entry(key)
                .or_insert_with(|| UasPublishState::new(uas_id.clone()));
            if st.uas_id != uas_id {
                if let Some(old_tok) = st.token.take() {
                    let _ = old_tok.undeclare().wait();
                }
                st.uas_id = uas_id.clone();
            }
            st.last_snapshot = Some(snap.clone());

            let tel_elapsed = st
                .last_telemetry_send
                .is_none_or(|t| now.duration_since(t).as_secs_f64() >= tel_interval_sec)
                || (st.last_telemetry_stream_sec >= 0.0
                    && (stream_time_sec < st.last_telemetry_stream_sec
                        || (stream_time_sec - st.last_telemetry_stream_sec) >= stream_interval_sec));

            let ds = self.config.publish_cop_state
                && st
                    .last_state_send
                    .is_none_or(|t| now.duration_since(t).as_secs_f64() >= state_interval_sec);
            let dt = self.config.publish_volatile_telemetry && tel_elapsed;
            let dk = self.config.publish_volatile_raw_klv && snap.has_raw_klv_bytes() && tel_elapsed;
            let dc = self.config.publish_feed_catalog
                && st
                    .last_catalog_send
                    .is_none_or(|t| now.duration_since(t).as_secs_f64() >= CATALOG_INTERVAL_SEC);

            if ds {
                st.last_state_send = Some(now);
            }
            if dt || dk {
                st.last_telemetry_send = Some(now);
                st.last_telemetry_stream_sec = stream_time_sec;
            }
            if dc {
                st.last_catalog_send = Some(now);
            }
            (self.config.publish_presence && st.token.is_none(), ds, dt, dk, dc)
        };

        if need_token {
            self.ensure_presence_token(&s, stream_id, &uas_id);
        }

        let json_bytes = if due_state || due_tel {
            Some(format_telemetry_json_bytes(
                Some(snap),
                Some(&uas_id),
                frame_index,
                stream_time_sec,
                &self.config.webrtc_path_template,
                &self.config.stanag_udp_uri,
            ))
        } else {
            None
        };

        let tel_enc = Encoding::APPLICATION_JSON.with_schema(SCHEMA_GOAT_FMV_TELEMETRY_V1);

        if due_state {
            if let Some(ref jb) = json_bytes {
                let key = cop_state_key(&self.config.anchor, &uas_id);
                if self.put_zenoh(&s, &key, jb, tel_enc.clone(), self.config.congestion_control) {
                    self.state_sent_count.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        if due_tel {
            if let Some(ref jb) = json_bytes {
                let key = volatile_telemetry_key(&self.config.anchor, &uas_id);
                if self.put_zenoh(&s, &key, jb, tel_enc, self.config.congestion_control) {
                    self.telemetry_sent_count.fetch_add(1, Ordering::Relaxed);
                }
            }
        }

        if due_klv {
            if let Some(ref raw_klv) = snap.raw_klv_bytes {
                if !raw_klv.is_empty() {
                    let key = volatile_klv_key(&self.config.anchor, &uas_id);
                    if self.put_zenoh(
                        &s,
                        &key,
                        raw_klv,
                        Encoding::APPLICATION_OCTET_STREAM,
                        self.config.congestion_control,
                    ) {
                        self.klv_sent_count.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }

        if due_catalog {
            let cat_key = feed_catalog_key(&self.config.site, &uas_id);
            let cat_bytes = format_feed_catalog_json_bytes(
                Some(snap),
                &self.config.anchor,
                &self.config.site,
                Some(&uas_id),
                &self.config.webrtc_path_template,
                &self.config.stanag_udp_uri,
            );
            let cat_enc = Encoding::APPLICATION_JSON.with_schema(SCHEMA_ATTEST_FEEDS_V1);
            if self.put_zenoh(&s, &cat_key, &cat_bytes, cat_enc, self.config.congestion_control) {
                self.catalog_sent_count.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Publishes a single Video Access Unit (188-byte MPEG-TS packets) onto
    /// `volatile/<anchor>/stream/fmv/ts/v1/<uas-id>` when full TS or IDR-only TS is enabled.
    pub fn publish_video_access_unit(
        &self,
        stream_id: &str,
        _video_stream_type: u8,
        _pts_90k: i64,
        keyframe: bool,
        latest_telemetry: Option<&FmvTelemetry>,
        au_ts_packets: &[u8],
    ) {
        if !self.was_started.load(Ordering::Relaxed) || au_ts_packets.is_empty() {
            return;
        }
        let should_publish =
            self.config.publish_volatile_raw_ts || (self.config.publish_volatile_ts_idr && keyframe);
        if !should_publish {
            return;
        }

        let uas_id = resolve_uas_id(latest_telemetry, &self.config.uas_id_override, stream_id);
        let session_clone = self.session.lock().unwrap().clone();
        let Some(s) = session_clone else {
            return;
        };
        if !self.active.load(Ordering::Relaxed) || s.is_closed() {
            return;
        }

        let need_token = {
            let mut umap = self.uas_by_stream_id.lock().unwrap();
            let key = if stream_id.trim().is_empty() {
                uas_id.clone()
            } else {
                stream_id.trim().to_string()
            };
            let st = umap
                .entry(key)
                .or_insert_with(|| UasPublishState::new(uas_id.clone()));
            if st.uas_id != uas_id {
                if let Some(old_tok) = st.token.take() {
                    let _ = old_tok.undeclare().wait();
                }
                st.uas_id = uas_id.clone();
            }
            self.config.publish_presence && st.token.is_none()
        };

        if need_token {
            self.ensure_presence_token(&s, stream_id, &uas_id);
        }

        let ts_key = volatile_ts_key(&self.config.anchor, &uas_id);
        let ts_enc = Encoding::ZENOH_BYTES.with_schema("video/mp2t");
        let cc = if keyframe {
            CongestionControl::Block
        } else {
            self.config.congestion_control
        };

        if self.put_zenoh(&s, &ts_key, au_ts_packets, ts_enc, cc) {
            self.ts_au_sent_count.fetch_add(1, Ordering::Relaxed);
            if keyframe {
                self.ts_idr_sent_count.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn ensure_presence_token(&self, s: &Session, stream_id: &str, uas_id: &str) {
        let pres_key = presence_key(&self.config.anchor, uas_id);
        if let Ok(tok) = s.liveliness().declare_token(&pres_key).wait() {
            let mut umap = self.uas_by_stream_id.lock().unwrap();
            let key = if stream_id.trim().is_empty() {
                uas_id.to_string()
            } else {
                stream_id.trim().to_string()
            };
            let st = umap
                .entry(key)
                .or_insert_with(|| UasPublishState::new(uas_id.to_string()));
            st.token = Some(tok);
            drop(umap);
            self.emit_log(&format!("Declared presence liveliness token: {pres_key}"));
        }
    }

    fn put_zenoh(
        &self,
        s: &Session,
        key: &str,
        payload: &[u8],
        encoding: Encoding,
        cc: CongestionControl,
    ) -> bool {
        match s
            .put(key, payload)
            .encoding(encoding)
            .priority(self.config.qos_priority)
            .congestion_control(cc)
            .wait()
        {
            Ok(()) => {
                self.sent_count.fetch_add(1, Ordering::Relaxed);
                self.bytes_sent
                    .fetch_add(payload.len() as u64, Ordering::Relaxed);
                true
            }
            Err(e) => {
                self.record_error(&format!("Publish error: {e}"));
                false
            }
        }
    }

    fn record_error(&self, err: &str) {
        *self.last_error.lock().unwrap() = Some(err.to_string());
        self.emit_log(err);
    }

    fn emit_log(&self, msg: &str) {
        if let Some(cb) = self.log_listener.lock().unwrap().clone() {
            cb(msg);
        }
    }
}

impl Drop for GoatCastTransmitter {
    fn drop(&mut self) {
        self.stop();
    }
}
