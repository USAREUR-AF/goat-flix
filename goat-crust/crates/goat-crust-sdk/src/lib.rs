//! High-level GOAT Pattern 3 Zenoh 1.x mTLS client SDK for STANAG 4609 FMV.

pub use goat_crust_klv as klv;
pub use goat_crust_stanag4609 as stanag4609;

pub mod config;
pub mod embedded_router;
pub mod formatter;
pub mod pkcs12;
pub mod receiver;
pub mod transmitter;

pub use config::{
    GoatReceiverConfig, GoatReceiverConfigBuilder, GoatTransmitterConfig,
    GoatTransmitterConfigBuilder, ZenohEndpointConfig, ZenohEndpointConfigBuilder,
    DEFAULT_ENDPOINT, DEFAULT_KLV_KEY_EXPR, DEFAULT_TELEMETRY_JSON_KEY_EXPR,
    DEFAULT_VIDEO_KEY_EXPR,
};
pub use embedded_router::EmbeddedZenohRouter;
pub use receiver::{GoatCastListener, GoatCastReceiver};
pub use transmitter::GoatCastTransmitter;
pub use zenoh::qos::{CongestionControl, Priority};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formatter::*;
    use goat_crust_stanag4609::{
        generate_orbit_sample_ts, FmvTelemetry, RgbaFrame, VmtiTarget, TS_PACKET_SIZE, TS_SYNC_BYTE,
    };
    use indexmap::IndexMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn repo_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap()
    }

    #[test]
    fn test_payload_formatter_and_key_expressions() {
        let anchor = sanitize_anchor("/volatile/usareur-af//g6/");
        assert_eq!(anchor, "usareur-af/g6");
        let uas = sanitize_uas_id("REAPER / 11*");
        assert_eq!(uas, "REAPER-11");

        assert_eq!(presence_key(&anchor, &uas), "usareur-af/g6/presence/REAPER-11");
        assert_eq!(cop_state_key(&anchor, &uas), "usareur-af/g6/fmv/state/v1/REAPER-11");
        assert_eq!(
            volatile_telemetry_key(&anchor, &uas),
            "volatile/usareur-af/g6/stream/fmv/telemetry/v1/REAPER-11"
        );
        assert_eq!(
            volatile_klv_key(&anchor, &uas),
            "volatile/usareur-af/g6/stream/fmv/klv/v1/REAPER-11"
        );
        assert_eq!(
            volatile_ts_key(&anchor, &uas),
            "volatile/usareur-af/g6/stream/fmv/ts/v1/REAPER-11"
        );

        let mut tags = IndexMap::new();
        tags.insert("PlatformCallSign (Tag 59)".to_string(), "REAPER-11".to_string());
        let tel = FmvTelemetry {
            stream_id: "REAPER-11".into(),
            program_number: 1,
            utc_epoch_ms: 1_700_000_000_000,
            precision_timestamp_us: 1_700_000_000_000_000,
            pts_90k: 90_000,
            raw_klv_bytes: Some(vec![0x06, 0x0E, 0x2B, 0x34]),
            mission_id: Some("MSN-1".into()),
            tail_number: Some("AF-11".into()),
            designation: Some("MQ-9A".into()),
            callsign: Some("REAPER-11".into()),
            sensor_name: Some("MTS-B".into()),
            classification: Some("UNCLASSIFIED".into()),
            country_coding: Some("//USA".into()),
            caveats: None,
            sensor_lat: 49.6980,
            sensor_lon: 11.9390,
            alt_msl_m: 1350.0,
            alt_hae_m: 1395.0,
            alt_agl_m: 935.0,
            heading_deg: 90.0,
            pitch_deg: 0.5,
            roll_deg: -10.0,
            ground_speed_mps: 58.0,
            true_airspeed_mps: 60.0,
            hfov_deg: 18.0,
            vfov_deg: 10.2,
            rel_az_deg: 0.0,
            rel_el_deg: -30.0,
            rel_roll_deg: 0.0,
            slant_range_m: 1850.0,
            target_width_m: 240.0,
            center_lat: 49.7000,
            center_lon: 11.9500,
            center_elev_msl_m: 415.0,
            corner_lats: Some([49.702, 49.702, 49.698, 49.698]),
            corner_lons: Some([11.946, 11.954, 11.954, 11.946]),
            corners_computed_by_ray_cast: false,
            vmti_targets: vec![VmtiTarget {
                target_id: 101,
                lat: 49.7001,
                lon: 11.9502,
                alt_hae_m: 415.0,
                pixel_col: 320,
                pixel_row: 180,
                confidence: 90,
                priority: 1,
            }],
            klv_tags: tags,
        };

        let json = format_telemetry_json(Some(&tel), Some("REAPER-11"), 5, 1.0, "UAS-{uas_id}", "");
        assert_eq!(json["schema"], "goat.fmv.telemetry.v1");
        assert_eq!(json["uas_id"], "REAPER-11");

        let rt = FmvTelemetry::from_goat_telemetry_json(&json).expect("hydrate JSON");
        assert!((rt.sensor_lat - 49.6980).abs() < 1e-4);
        assert!(rt.has_valid_footprint_corners());
        assert_eq!(rt.vmti_targets.len(), 1);
    }

    #[test]
    fn test_end_to_end_mtls_stanag4609_and_large_idr_and_unauth_rejection() {
        zenoh::init_log_from_env_or("error");
        let root = repo_root();
        let ca_pem = root.join("certs/ca.pem");
        let router_cert = root.join("certs/router.pem");
        let router_key = root.join("certs/router.key");
        let sender_cert = root.join("certs/sender.pem");
        let sender_key = root.join("certs/sender.key");
        let receiver_cert = root.join("certs/receiver.pem");
        let receiver_key = root.join("certs/receiver.key");

        let sample_ts = std::env::temp_dir().join("goat_crust_sdk_e2e_reaper11.ts");
        let _ = std::fs::remove_file(&sample_ts);
        generate_orbit_sample_ts(&sample_ts, Some("REAPER-11"), 2, 10).expect("generate sample");

        let mut router = EmbeddedZenohRouter::start_mtls(
            "127.0.0.1",
            0,
            &ca_pem,
            &router_cert,
            &router_key,
        )
        .expect("start mTLS router");
        let mtls_ep = router.connect_endpoint("localhost");

        // 1. Verify mTLS rejects an unauthenticated client without client certificate
        let unauth_cfg = GoatTransmitterConfig::builder()
            .zenoh(
                ZenohEndpointConfig::builder()
                    .endpoint(&mtls_ep)
                    .root_ca_cert_path(ca_pem.to_string_lossy())
                    .verify_hostname(true)
                    .handshake_timeout_ms(1_500)
                    .build(),
            )
            .auto_reconnect(false)
            .build();
        let unauth_tx = GoatCastTransmitter::new(unauth_cfg);
        assert!(
            unauth_tx.start().is_err(),
            "Unauthenticated client must be rejected by mTLS router"
        );

        // 1b. Verify PKCS#12 (.p12) keystore unpacker extracts valid PEM cert + PKCS#8 key in-memory
        let receiver_p12 = root.join("certs/receiver.p12");
        if receiver_p12.is_file() {
            let (p12_cert_pem, p12_key_pem) =
                crate::pkcs12::extract_client_identity_pem_from_p12(&receiver_p12, "changeit")
                    .expect("unpack receiver.p12");
            assert!(p12_cert_pem.contains("BEGIN CERTIFICATE"));
            assert!(p12_key_pem.contains("BEGIN PRIVATE KEY"));
        }

        // 2. Start authenticated GoatCastReceiver over mTLS using CA-signed receiver.pem + receiver.key
        let rx_zenoh = ZenohEndpointConfig::builder()
            .endpoint(&mtls_ep)
            .root_ca_cert_path(ca_pem.to_string_lossy())
            .client_cert_path(receiver_cert.to_string_lossy())
            .client_key_path(receiver_key.to_string_lossy())
            .verify_hostname(true)
            .handshake_timeout_ms(5_000)
            .build();

        let rx_cfg = GoatReceiverConfig::builder()
            .zenoh(rx_zenoh)
            .decode_video_frames(true)
            .auto_reconnect(false)
            .build();

        struct TestRxListener {
            telemetries: Mutex<Vec<FmvTelemetry>>,
            first_frame: Mutex<Option<(u32, u32)>>,
            grayeagle_ts_bytes: Mutex<usize>,
        }

        impl GoatCastListener for TestRxListener {
            fn on_telemetry(&self, uas_id: &str, telemetry: &FmvTelemetry) {
                if uas_id == "REAPER-11" {
                    self.telemetries.lock().unwrap().push(telemetry.clone());
                }
            }
            fn on_video_frame(
                &self,
                uas_id: &str,
                frame: &RgbaFrame,
                _pts_90k: i64,
                _latest_telemetry: Option<&FmvTelemetry>,
            ) {
                if uas_id == "REAPER-11" {
                    let mut ff = self.first_frame.lock().unwrap();
                    if ff.is_none() {
                        *ff = Some((frame.width, frame.height));
                    }
                }
            }
            fn on_raw_ts_packets(&self, uas_id: &str, ts_bytes: &[u8]) {
                if uas_id == "GRAYEAGLE-22" {
                    *self.grayeagle_ts_bytes.lock().unwrap() += ts_bytes.len();
                }
            }
        }

        let listener = Arc::new(TestRxListener {
            telemetries: Mutex::new(Vec::new()),
            first_frame: Mutex::new(None),
            grayeagle_ts_bytes: Mutex::new(0),
        });

        let rx = GoatCastReceiver::new(rx_cfg);
        rx.add_listener(listener.clone());
        rx.start().expect("start mTLS receiver");
        assert!(rx.is_connected());

        // 3. Start authenticated GoatCastTransmitter over mTLS
        let tx_cfg = GoatTransmitterConfig::builder()
            .zenoh(
                ZenohEndpointConfig::builder()
                    .endpoint(&mtls_ep)
                    .root_ca_cert_path(ca_pem.to_string_lossy())
                    .client_cert_path(sender_cert.to_string_lossy())
                    .client_key_path(sender_key.to_string_lossy())
                    .trust_server_cert(true)
                    .handshake_timeout_ms(5_000)
                    .build(),
            )
            .anchor("usareur-af/g6")
            .site("goat-crust-test")
            .publish_feed_catalog(true)
            .auto_reconnect(false)
            .build();

        let tx = GoatCastTransmitter::new(tx_cfg);
        tx.start().expect("start mTLS transmitter");
        assert!(tx.is_connected());

        tx.stream_file(&sample_ts, None, 8.0, false, || false, |_| {})
            .expect("stream sample .ts");
        let _ = std::fs::remove_file(&sample_ts);

        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline
            && (listener.first_frame.lock().unwrap().is_none()
                || listener.telemetries.lock().unwrap().is_empty())
        {
            std::thread::sleep(Duration::from_millis(30));
        }

        assert!(tx.ts_au_sent_count() > 0);
        assert!(tx.ts_idr_sent_count() > 0);
        assert!(tx.klv_sent_count() > 0);
        assert!(tx.state_sent_count() > 0);

        // 4. Also test > 64 KiB fragmented IDR keyframe delivery (750 TS packets = 141,000 bytes)
        let pkt_count = 750usize;
        let mut big_idr = vec![0u8; pkt_count * TS_PACKET_SIZE];
        for i in 0..pkt_count {
            big_idr[i * TS_PACKET_SIZE] = TS_SYNC_BYTE;
            big_idr[i * TS_PACKET_SIZE + 1] = 0x01;
            big_idr[i * TS_PACKET_SIZE + 2] = 0x00;
            big_idr[i * TS_PACKET_SIZE + 3] = 0x10;
        }
        tx.publish_video_access_unit("GRAYEAGLE-22", 0x1B, 180_000, true, None, &big_idr);

        let frag_deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < frag_deadline
            && *listener.grayeagle_ts_bytes.lock().unwrap() < big_idr.len()
        {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert_eq!(*listener.grayeagle_ts_bytes.lock().unwrap(), big_idr.len());

        // Stop transmitter and verify liveliness token declaration + withdrawal at router
        tx.stop();

        let tels = listener.telemetries.lock().unwrap();
        assert!(!tels.is_empty(), "Receiver must decode ST 0601 telemetry");
        assert_eq!(tels[0].display_callsign(), "REAPER-11");
        assert!(tels[0].has_valid_footprint_corners());
        assert!(!tels[0].vmti_targets.is_empty());
        assert_eq!(*listener.first_frame.lock().unwrap(), Some((640, 360)));

        let undecl_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < undecl_deadline && router.undeclared_tokens().is_empty() {
            std::thread::sleep(Duration::from_millis(25));
        }
        assert!(!router.declared_tokens().is_empty());
        assert!(!router.undeclared_tokens().is_empty());

        rx.stop();
        router.close();
    }
}
