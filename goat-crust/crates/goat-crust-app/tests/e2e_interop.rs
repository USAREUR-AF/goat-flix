//! End-to-end integration & Java `goat-cast` cross-language mTLS interoperability tests.

use goat_crust_sdk::stanag4609::{FmvTelemetry, RgbaFrame};
use goat_crust_sdk::{
    EmbeddedZenohRouter, GoatCastListener, GoatCastReceiver, GoatCastTransmitter,
    GoatReceiverConfig, GoatTransmitterConfig, ZenohEndpointConfig,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

struct FrameAndTelCapture {
    target_uas: String,
    telemetry: Mutex<Option<FmvTelemetry>>,
    frame_dims: Mutex<Option<(u32, u32)>>,
}

impl FrameAndTelCapture {
    fn new(target_uas: &str) -> Self {
        Self {
            target_uas: target_uas.to_string(),
            telemetry: Mutex::new(None),
            frame_dims: Mutex::new(None),
        }
    }

    fn is_complete(&self) -> bool {
        self.telemetry.lock().unwrap().is_some() && self.frame_dims.lock().unwrap().is_some()
    }
}

impl GoatCastListener for FrameAndTelCapture {
    fn on_telemetry(&self, uas_id: &str, telemetry: &FmvTelemetry) {
        if uas_id == self.target_uas {
            let mut slot = self.telemetry.lock().unwrap();
            if slot.is_none() {
                *slot = Some(telemetry.clone());
            }
        }
    }

    fn on_video_frame(
        &self,
        uas_id: &str,
        frame: &RgbaFrame,
        _pts_90k: i64,
        _latest_telemetry: Option<&FmvTelemetry>,
    ) {
        if uas_id == self.target_uas {
            let mut slot = self.frame_dims.lock().unwrap();
            if slot.is_none() {
                *slot = Some((frame.width, frame.height));
            }
        }
    }
}

#[test]
fn baltic_recon_720p_streams_over_mtls_end_to_end() {
    let root = repo_root();
    let baltic_ts = root.join("data/baltic_recon_demo_short.ts");
    assert!(baltic_ts.is_file(), "Expected bundled baltic_recon_demo_short.ts");

    let ca = root.join("certs/ca.pem");
    let mut router = EmbeddedZenohRouter::start_mtls(
        "127.0.0.1",
        0,
        &ca,
        &root.join("certs/router.pem"),
        &root.join("certs/router.key"),
    )
    .expect("start mTLS router");
    let ep = router.connect_endpoint("127.0.0.1");

    let rx = GoatCastReceiver::new(
        GoatReceiverConfig::builder()
            .zenoh(
                ZenohEndpointConfig::builder()
                    .endpoint(&ep)
                    .root_ca_cert_path(ca.to_string_lossy())
                    .client_cert_path(root.join("certs/receiver.pem").to_string_lossy())
                    .client_key_path(root.join("certs/receiver.key").to_string_lossy())
                    .verify_hostname(true)
                    .build(),
            )
            .decode_video_frames(true)
            .auto_reconnect(false)
            .build(),
    );
    let capture = Arc::new(FrameAndTelCapture::new("SKYDIO-01"));
    rx.add_listener(capture.clone());
    rx.start().expect("start receiver");

    let tx = GoatCastTransmitter::new(
        GoatTransmitterConfig::builder()
            .zenoh(
                ZenohEndpointConfig::builder()
                    .endpoint(&ep)
                    .root_ca_cert_path(ca.to_string_lossy())
                    .client_cert_path(root.join("certs/sender.pem").to_string_lossy())
                    .client_key_path(root.join("certs/sender.key").to_string_lossy())
                    .verify_hostname(true)
                    .build(),
            )
            .auto_reconnect(false)
            .build(),
    );
    tx.start().expect("start transmitter");

    let cap_stop = Arc::clone(&capture);
    tx.stream_file(
        &baltic_ts,
        None,
        0.0,
        false,
        || cap_stop.is_complete(),
        |_| {},
    )
    .expect("stream baltic .ts");

    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !capture.is_complete() {
        std::thread::sleep(Duration::from_millis(30));
    }

    tx.stop();
    rx.stop();
    router.close();

    let tel = capture.telemetry.lock().unwrap().clone().expect("SKYDIO-01 KLV");
    assert_eq!(tel.display_callsign(), "SKYDIO-01");
    assert!(tel.has_valid_footprint_corners());
    assert!(tel.klv_tags.len() >= 45);
    assert_eq!(*capture.frame_dims.lock().unwrap(), Some((1280, 720)));
}

#[test]
fn cross_language_java_goat_cast_tx_to_rust_goat_crust_rx_over_mtls() {
    let java_jar = Path::new("D:/DEV/PROJECTS/goat-cast/target/goat-cast-1.0.0-all.jar");
    if !java_jar.is_file() {
        // Skip gracefully on CI machines where sibling Java repo jar isn't built
        return;
    }

    let root = repo_root();
    let ca = root.join("certs/ca.pem");
    let mut router = EmbeddedZenohRouter::start_mtls(
        "127.0.0.1",
        0,
        &ca,
        &root.join("certs/router.pem"),
        &root.join("certs/router.key"),
    )
    .expect("start Rust mTLS Zenoh router");
    let ep = router.connect_endpoint("127.0.0.1");

    let rx = GoatCastReceiver::new(
        GoatReceiverConfig::builder()
            .zenoh(
                ZenohEndpointConfig::builder()
                    .endpoint(&ep)
                    .root_ca_cert_path(ca.to_string_lossy())
                    .client_cert_path(root.join("certs/receiver.pem").to_string_lossy())
                    .client_key_path(root.join("certs/receiver.key").to_string_lossy())
                    .verify_hostname(true)
                    .build(),
            )
            .decode_video_frames(true)
            .auto_reconnect(false)
            .build(),
    );
    let capture = Arc::new(FrameAndTelCapture::new("SKYDIO-01"));
    rx.add_listener(capture.clone());
    rx.start().expect("start Rust receiver");

    // Launch Java goat-cast CLI transmitter over mTLS against Rust Zenoh router!
    let mut child = Command::new("java")
        .current_dir("D:/DEV/PROJECTS/goat-cast")
        .args([
            "-Djava.awt.headless=true",
            "-jar",
            &java_jar.to_string_lossy(),
            "tx",
            "--cli",
            "--endpoint",
            &ep,
            "--ca",
            "certs/ca.pem",
            "--cert",
            "certs/sender.pem",
            "--key",
            "certs/sender.key",
            "--verify-hostname",
            "--speed",
            "4.0",
        ])
        .spawn()
        .expect("spawn java goat-cast CLI transmitter");

    let deadline = Instant::now() + Duration::from_secs(12);
    while Instant::now() < deadline && !capture.is_complete() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();

    rx.stop();
    router.close();

    let tel = capture
        .telemetry
        .lock()
        .unwrap()
        .clone()
        .expect("Rust GoatCastReceiver must decode KLV sent by Java GoatCastTransmitter");
    assert_eq!(tel.display_callsign(), "SKYDIO-01");
    assert_eq!(
        *capture.frame_dims.lock().unwrap(),
        Some((1280, 720)),
        "Rust GoatCastReceiver must decode 720p H.264 sent by Java GoatCastTransmitter"
    );
}
