//! GOAT Pattern 3 STANAG 4609 Full Motion Video Receiver over Eclipse Zenoh 1.x mTLS.

use crate::config::GoatReceiverConfig;
use goat_crust_stanag4609::{
    create_default_video_decoder, parse_klv_pes_payload, FmvTelemetry, MpegTsDemuxListener,
    MpegTsDemuxer, RgbaFrame, SeaLevelTerrain, TerrainElevationProvider, VideoDecoder,
    TS_PACKET_SIZE,
};
use serde_json::Value;
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use zenoh::{Session, Wait};

const IDLE_AU_FLUSH_MS: u128 = 45;

/// Callback trait for receiving STANAG 4609 video, decoded RGBA frames, and MISB ST 0601/0102/0903 telemetry.
pub trait GoatCastListener: Send + Sync {
    fn on_connection_state_changed(&self, _connected: bool, _detail: &str) {}

    fn on_telemetry(&self, _uas_id: &str, _telemetry: &FmvTelemetry) {}

    #[allow(clippy::too_many_arguments)]
    fn on_video_access_unit(
        &self,
        _uas_id: &str,
        _video_stream_type: u8,
        _pts_90k: i64,
        _keyframe: bool,
        _au_ts_packets: &[u8],
        _video_elementary_bytes: &[u8],
        _latest_telemetry: Option<&FmvTelemetry>,
    ) {
    }

    fn on_video_frame(
        &self,
        _uas_id: &str,
        _frame: &RgbaFrame,
        _pts_90k: i64,
        _latest_telemetry: Option<&FmvTelemetry>,
    ) {
    }

    fn on_raw_ts_packets(&self, _uas_id: &str, _ts_bytes: &[u8]) {}

    fn on_log(&self, _message: &str) {}
}

struct UasStreamState {
    demuxer: MpegTsDemuxer,
    video_decoder: Option<Box<dyn VideoDecoder>>,
    latest_telemetry: Option<FmvTelemetry>,
    last_sample_instant: Option<Instant>,
    flushed_idle_au: bool,
}

impl UasStreamState {
    fn new(decode_video: bool) -> Self {
        Self {
            demuxer: MpegTsDemuxer::new(),
            video_decoder: if decode_video {
                Some(create_default_video_decoder())
            } else {
                None
            },
            latest_telemetry: None,
            last_sample_instant: None,
            flushed_idle_au: true,
        }
    }
}

enum RxDemuxEvent {
    AlignedTs(Vec<u8>),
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
        video_es: Vec<u8>,
    },
    Discontinuity,
}

struct RxEventCollector {
    events: Vec<RxDemuxEvent>,
}

impl MpegTsDemuxListener for RxEventCollector {
    fn on_aligned_ts_packets(&mut self, ts_bytes: &[u8]) {
        self.events.push(RxDemuxEvent::AlignedTs(ts_bytes.to_vec()));
    }

    fn on_klv_pes_packet(
        &mut self,
        program_number: i32,
        _pid: u16,
        _stream_type: u8,
        pts_90k: i64,
        klv_pes_payload: &[u8],
    ) {
        self.events.push(RxDemuxEvent::KlvPes {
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
        video_elementary_bytes: &[u8],
    ) {
        self.events.push(RxDemuxEvent::VideoAu {
            video_stream_type,
            pts_90k,
            keyframe,
            au_ts_packets: au_ts_packets.to_vec(),
            video_es: video_elementary_bytes.to_vec(),
        });
    }

    fn on_stream_discontinuity(&mut self) {
        self.events.push(RxDemuxEvent::Discontinuity);
    }
}

struct ReceiverShared {
    config: GoatReceiverConfig,
    running: AtomicBool,
    was_started: AtomicBool,
    last_error: Mutex<Option<String>>,
    listeners: Mutex<Vec<Arc<dyn GoatCastListener>>>,
    streams: Mutex<HashMap<String, Mutex<UasStreamState>>>,
    terrain_provider: Mutex<Arc<dyn TerrainElevationProvider>>,

    zenoh_samples_received: AtomicU64,
    bytes_received: AtomicU64,
    ts_packets_received: AtomicU64,
    klv_frames_decoded: AtomicU64,
    video_access_units_received: AtomicU64,
    video_frames_decoded: AtomicU64,
}

impl ReceiverShared {
    fn ingest_ts_bytes(&self, uas_id: &str, ts_bytes: &[u8]) {
        if ts_bytes.is_empty() {
            return;
        }
        let clean_id = if uas_id.trim().is_empty() {
            "UAS"
        } else {
            uas_id.trim()
        };
        let clean = MpegTsDemuxer::strip_optional_rtp_header(ts_bytes);
        if clean.is_empty() {
            return;
        }

        self.ensure_stream(clean_id);
        let mut collector = RxEventCollector { events: Vec::new() };
        {
            let map = self.streams.lock().unwrap();
            if let Some(st_mtx) = map.get(clean_id) {
                let mut st = st_mtx.lock().unwrap();
                st.last_sample_instant = Some(Instant::now());
                st.flushed_idle_au = false;
                st.demuxer.feed(clean, &mut collector);
            }
        }
        self.process_demux_events(clean_id, collector.events);
    }

    fn ensure_stream(&self, uas_id: &str) {
        let mut map = self.streams.lock().unwrap();
        if !map.contains_key(uas_id) {
            map.insert(
                uas_id.to_string(),
                Mutex::new(UasStreamState::new(self.config.decode_video_frames)),
            );
        }
    }

    fn process_demux_events(&self, uas_id: &str, events: Vec<RxDemuxEvent>) {
        let listeners = self.listeners.lock().unwrap().clone();
        for ev in events {
            match ev {
                RxDemuxEvent::AlignedTs(raw) => {
                    self.ts_packets_received
                        .fetch_add((raw.len() / TS_PACKET_SIZE) as u64, Ordering::Relaxed);
                    for l in &listeners {
                        l.on_raw_ts_packets(uas_id, &raw);
                    }
                }
                RxDemuxEvent::KlvPes {
                    program_number,
                    pts_90k,
                    payload,
                } => {
                    self.handle_raw_klv_payload(uas_id, program_number, pts_90k, &payload);
                }
                RxDemuxEvent::VideoAu {
                    video_stream_type,
                    pts_90k,
                    keyframe,
                    au_ts_packets,
                    video_es,
                } => {
                    self.video_access_units_received
                        .fetch_add(1, Ordering::Relaxed);
                    let (latest_tel, decoded_frames) = {
                        let map = self.streams.lock().unwrap();
                        if let Some(st_mtx) = map.get(uas_id) {
                            let mut st = st_mtx.lock().unwrap();
                            let tel = st.latest_telemetry.clone();
                            let frames = if let Some(dec) = st.video_decoder.as_mut() {
                                if !video_es.is_empty() {
                                    dec.decode_access_unit(video_stream_type, &video_es)
                                        .unwrap_or_default()
                                } else {
                                    Vec::new()
                                }
                            } else {
                                Vec::new()
                            };
                            (tel, frames)
                        } else {
                            (None, Vec::new())
                        }
                    };

                    for l in &listeners {
                        l.on_video_access_unit(
                            uas_id,
                            video_stream_type,
                            pts_90k,
                            keyframe,
                            &au_ts_packets,
                            &video_es,
                            latest_tel.as_ref(),
                        );
                    }

                    for img in &decoded_frames {
                        self.video_frames_decoded.fetch_add(1, Ordering::Relaxed);
                        for l in &listeners {
                            l.on_video_frame(uas_id, img, pts_90k, latest_tel.as_ref());
                        }
                    }
                }
                RxDemuxEvent::Discontinuity => {
                    let map = self.streams.lock().unwrap();
                    if let Some(st_mtx) = map.get(uas_id) {
                        let mut st = st_mtx.lock().unwrap();
                        if let Some(dec) = st.video_decoder.as_mut() {
                            dec.reset();
                        }
                    }
                }
            }
        }
    }

    fn handle_raw_klv_payload(&self, uas_id: &str, program_number: i32, pts_90k: i64, payload: &[u8]) {
        self.ensure_stream(uas_id);
        let terrain = self.terrain_provider.lock().unwrap().clone();
        let snaps = parse_klv_pes_payload(
            payload,
            Some(uas_id),
            program_number,
            pts_90k,
            self.config.terrain_ray_cast_fallback,
            Some(terrain.as_ref()),
        );
        let listeners = self.listeners.lock().unwrap().clone();

        for snap in snaps {
            let is_dup = {
                let map = self.streams.lock().unwrap();
                if let Some(st_mtx) = map.get(uas_id) {
                    let mut st = st_mtx.lock().unwrap();
                    let dup = st.latest_telemetry.as_ref().is_some_and(|prev| {
                        prev.precision_timestamp_us > 0
                            && prev.precision_timestamp_us == snap.precision_timestamp_us
                            && (prev.sensor_lat - snap.sensor_lat).abs() < 1e-8
                            && (prev.sensor_lon - snap.sensor_lon).abs() < 1e-8
                    });
                    if !dup {
                        st.latest_telemetry = Some(snap.clone());
                    }
                    dup
                } else {
                    false
                }
            };

            if !is_dup {
                self.klv_frames_decoded.fetch_add(1, Ordering::Relaxed);
                for l in &listeners {
                    l.on_telemetry(uas_id, &snap);
                }
            }
        }
    }

    fn handle_telemetry_json_payload(&self, uas_id: &str, payload: &[u8]) {
        let Ok(root) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        let Some(snap) = FmvTelemetry::from_goat_telemetry_json(&root) else {
            return;
        };
        self.ensure_stream(uas_id);
        let should_emit = {
            let map = self.streams.lock().unwrap();
            if let Some(st_mtx) = map.get(uas_id) {
                let mut st = st_mtx.lock().unwrap();
                if st
                    .latest_telemetry
                    .as_ref()
                    .is_none_or(|t| !t.has_raw_klv_bytes())
                {
                    st.latest_telemetry = Some(snap.clone());
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if should_emit {
            self.klv_frames_decoded.fetch_add(1, Ordering::Relaxed);
            let listeners = self.listeners.lock().unwrap().clone();
            for l in &listeners {
                l.on_telemetry(uas_id, &snap);
            }
        }
    }

    fn flush_idle_access_units(&self) {
        if !self.was_started.load(Ordering::Relaxed) {
            return;
        }
        let now = Instant::now();
        let uas_ids: Vec<String> = self.streams.lock().unwrap().keys().cloned().collect();
        for uas_id in uas_ids {
            let mut collector = RxEventCollector { events: Vec::new() };
            {
                let map = self.streams.lock().unwrap();
                if let Some(st_mtx) = map.get(&uas_id) {
                    let mut st = st_mtx.lock().unwrap();
                    if !st.flushed_idle_au
                        && st
                            .last_sample_instant
                            .is_some_and(|t| now.duration_since(t).as_millis() >= IDLE_AU_FLUSH_MS)
                    {
                        st.flushed_idle_au = true;
                        st.demuxer.flush_pending(&mut collector);
                    }
                }
            }
            if !collector.events.is_empty() {
                self.process_demux_events(&uas_id, collector.events);
            }
        }
    }

    fn emit_log(&self, msg: &str) {
        let listeners = self.listeners.lock().unwrap().clone();
        for l in &listeners {
            l.on_log(msg);
        }
    }

    fn notify_connection(&self, connected: bool, detail: &str) {
        let listeners = self.listeners.lock().unwrap().clone();
        for l in &listeners {
            l.on_connection_state_changed(connected, detail);
        }
    }
}

/// Thread-safe GOAT STANAG 4609 Zenoh 1.x Receiver matching `GoatCastReceiver.java`.
pub struct GoatCastReceiver {
    shared: Arc<ReceiverShared>,
    session: Mutex<Option<Session>>,
}

impl GoatCastReceiver {
    pub fn new(config: GoatReceiverConfig) -> Self {
        Self {
            shared: Arc::new(ReceiverShared {
                config,
                running: AtomicBool::new(false),
                was_started: AtomicBool::new(false),
                last_error: Mutex::new(None),
                listeners: Mutex::new(Vec::new()),
                streams: Mutex::new(HashMap::new()),
                terrain_provider: Mutex::new(Arc::new(SeaLevelTerrain)),
                zenoh_samples_received: AtomicU64::new(0),
                bytes_received: AtomicU64::new(0),
                ts_packets_received: AtomicU64::new(0),
                klv_frames_decoded: AtomicU64::new(0),
                video_access_units_received: AtomicU64::new(0),
                video_frames_decoded: AtomicU64::new(0),
            }),
            session: Mutex::new(None),
        }
    }

    pub fn config(&self) -> &GoatReceiverConfig {
        &self.shared.config
    }

    pub fn add_listener(&self, listener: Arc<dyn GoatCastListener>) {
        self.shared.listeners.lock().unwrap().push(listener);
    }

    pub fn set_terrain_elevation_provider(&self, provider: Arc<dyn TerrainElevationProvider>) {
        *self.shared.terrain_provider.lock().unwrap() = provider;
    }

    pub fn is_connected(&self) -> bool {
        self.shared.running.load(Ordering::Relaxed)
            && self
                .session
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|s| !s.is_closed())
    }

    pub fn zenoh_samples_received(&self) -> u64 {
        self.shared.zenoh_samples_received.load(Ordering::Relaxed)
    }
    pub fn bytes_received(&self) -> u64 {
        self.shared.bytes_received.load(Ordering::Relaxed)
    }
    pub fn ts_packets_received(&self) -> u64 {
        self.shared.ts_packets_received.load(Ordering::Relaxed)
    }
    pub fn klv_frames_decoded(&self) -> u64 {
        self.shared.klv_frames_decoded.load(Ordering::Relaxed)
    }
    pub fn video_access_units_received(&self) -> u64 {
        self.shared
            .video_access_units_received
            .load(Ordering::Relaxed)
    }
    pub fn video_frames_decoded(&self) -> u64 {
        self.shared.video_frames_decoded.load(Ordering::Relaxed)
    }
    pub fn last_error(&self) -> Option<String> {
        self.shared.last_error.lock().unwrap().clone()
    }

    pub fn active_uas_ids(&self) -> Vec<String> {
        self.shared.streams.lock().unwrap().keys().cloned().collect()
    }

    pub fn latest_telemetry(&self, uas_id: &str) -> Option<FmvTelemetry> {
        let map = self.shared.streams.lock().unwrap();
        map.get(uas_id)
            .and_then(|m| m.lock().unwrap().latest_telemetry.clone())
    }

    /// Direct offline/loopback MPEG-TS byte injection helper.
    pub fn ingest_ts_bytes(&self, uas_id: &str, ts_bytes: &[u8]) {
        self.shared.ingest_ts_bytes(uas_id, ts_bytes);
    }

    /// Opens the Zenoh 1.x session and subscribes to configured video, companion KLV, and JSON telemetry topics.
    pub fn start(&self) -> io::Result<()> {
        if self.is_connected() {
            return Ok(());
        }
        self.shared.was_started.store(true, Ordering::Relaxed);
        let zcfg = match self.shared.config.zenoh.build_zenoh_client_config() {
            Ok(c) => c,
            Err(e) => {
                let msg = e.to_string();
                *self.shared.last_error.lock().unwrap() = Some(msg.clone());
                self.shared.emit_log(&msg);
                self.shared.notify_connection(false, &msg);
                return Err(e);
            }
        };

        let s = match zenoh::open(zcfg).wait() {
            Ok(session) => {
                let routers: Vec<_> = session.info().routers_zid().wait().collect();
                if routers.is_empty() {
                    let _ = session.close().wait();
                    let err = format!(
                        "Receiver mTLS handshake / router connect failed for {}",
                        self.shared.config.zenoh.endpoint
                    );
                    *self.shared.last_error.lock().unwrap() = Some(err.clone());
                    self.shared.emit_log(&err);
                    self.shared.notify_connection(false, &err);
                    return Err(io::Error::new(io::ErrorKind::ConnectionRefused, err));
                }
                session
            }
            Err(e) => {
                let err = format!("Receiver Zenoh open failed: {e}");
                *self.shared.last_error.lock().unwrap() = Some(err.clone());
                self.shared.emit_log(&err);
                self.shared.notify_connection(false, &err);
                return Err(io::Error::new(io::ErrorKind::ConnectionRefused, err));
            }
        };

        // 1. Video MPEG-TS subscription
        let v_sub = s
            .declare_subscriber(&self.shared.config.video_key_expr)
            .wait()
            .map_err(|e| io::Error::other(format!("Video subscribe failed: {e}")))?;
        {
            let sh = Arc::clone(&self.shared);
            std::thread::Builder::new()
                .name("goat-crust-rx-video".into())
                .spawn(move || {
                    while sh.was_started.load(Ordering::Relaxed) {
                        match v_sub.recv_timeout(Duration::from_millis(80)) {
                            Ok(Some(sample)) => {
                                let bytes = sample.payload().to_bytes();
                                if !bytes.is_empty() {
                                    sh.zenoh_samples_received.fetch_add(1, Ordering::Relaxed);
                                    sh.bytes_received
                                        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                                    let uas_id = extract_final_key_segment(sample.key_expr().as_str());
                                    sh.ingest_ts_bytes(uas_id, &bytes);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                })
                .ok();
        }

        // 2. Companion raw KLV subscription
        if self.shared.config.subscribe_companion_klv
            && !self.shared.config.klv_key_expr.is_empty()
        {
            let k_sub = s
                .declare_subscriber(&self.shared.config.klv_key_expr)
                .wait()
                .map_err(|e| io::Error::other(format!("KLV subscribe failed: {e}")))?;
            let sh = Arc::clone(&self.shared);
            std::thread::Builder::new()
                .name("goat-crust-rx-klv".into())
                .spawn(move || {
                    while sh.was_started.load(Ordering::Relaxed) {
                        match k_sub.recv_timeout(Duration::from_millis(80)) {
                            Ok(Some(sample)) => {
                                let bytes = sample.payload().to_bytes();
                                if !bytes.is_empty() {
                                    sh.zenoh_samples_received.fetch_add(1, Ordering::Relaxed);
                                    sh.bytes_received
                                        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                                    let uas_id = extract_final_key_segment(sample.key_expr().as_str());
                                    sh.handle_raw_klv_payload(uas_id, 1, -1, &bytes);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                })
                .ok();
        }

        // 3. Companion JSON telemetry subscription
        if self.shared.config.subscribe_telemetry_json
            && !self.shared.config.telemetry_json_key_expr.is_empty()
        {
            let j_sub = s
                .declare_subscriber(&self.shared.config.telemetry_json_key_expr)
                .wait()
                .map_err(|e| io::Error::other(format!("Telemetry JSON subscribe failed: {e}")))?;
            let sh = Arc::clone(&self.shared);
            std::thread::Builder::new()
                .name("goat-crust-rx-json".into())
                .spawn(move || {
                    while sh.was_started.load(Ordering::Relaxed) {
                        match j_sub.recv_timeout(Duration::from_millis(80)) {
                            Ok(Some(sample)) => {
                                let bytes = sample.payload().to_bytes();
                                if !bytes.is_empty() {
                                    sh.zenoh_samples_received.fetch_add(1, Ordering::Relaxed);
                                    sh.bytes_received
                                        .fetch_add(bytes.len() as u64, Ordering::Relaxed);
                                    let uas_id = extract_final_key_segment(sample.key_expr().as_str());
                                    sh.handle_telemetry_json_payload(uas_id, &bytes);
                                }
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                })
                .ok();
        }

        // 4. Periodic 25 ms idle Access Unit flusher (supports 1 Hz IDR-only mode & end-of-clip frames)
        {
            let sh = Arc::clone(&self.shared);
            std::thread::Builder::new()
                .name("goat-crust-rx-idle-flush".into())
                .spawn(move || {
                    while sh.was_started.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(25));
                        sh.flush_idle_access_units();
                    }
                })
                .ok();
        }

        *self.session.lock().unwrap() = Some(s);
        self.shared.running.store(true, Ordering::Relaxed);
        *self.shared.last_error.lock().unwrap() = None;

        let msg = format!(
            "Subscribed to '{}' via {}",
            self.shared.config.video_key_expr, self.shared.config.zenoh.endpoint
        );
        self.shared.emit_log(&msg);
        self.shared.notify_connection(true, &msg);
        Ok(())
    }

    pub fn stop(&self) {
        if !self.shared.was_started.swap(false, Ordering::Relaxed) {
            return;
        }
        self.shared.running.store(false, Ordering::Relaxed);
        if let Some(s) = self.session.lock().unwrap().take() {
            let _ = s.close().wait();
        }
        self.shared.streams.lock().unwrap().clear();
        self.shared.emit_log("Stopped GoatCastReceiver");
        self.shared.notify_connection(false, "Stopped");
    }
}

impl Drop for GoatCastReceiver {
    fn drop(&mut self) {
        self.stop();
    }
}

fn extract_final_key_segment(key: &str) -> &str {
    if key.is_empty() {
        return "UAS";
    }
    let seg = match key.rfind('/') {
        Some(idx) if idx + 1 < key.len() => &key[idx + 1..],
        _ => key,
    };
    let trimmed = seg.trim();
    if trimmed.is_empty() { "UAS" } else { trimmed }
}
