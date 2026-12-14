//! STANAG 4609 MPEG-TS demuxer/muxer, 3D WGS-84 footprint ray-caster,
//! PTS-paced file streamer, synthetic `.ts` sample generator, and pluggable H.264/HEVC video codecs.

pub use goat_crust_klv as klv;

pub mod demux;
pub mod mux;
pub mod projector;
pub mod sample_gen;
pub mod streamer;
pub mod telemetry;
pub mod video;

pub use demux::{MpegTsDemuxListener, MpegTsDemuxer, TS_PACKET_SIZE, TS_SYNC_BYTE};
pub use mux::Stanag4609TsMuxer;
pub use projector::{
    project_from_sensor_pose, project_normalized_image_uv_to_lat_lon, ConstantTerrainMsl,
    ProjectedFootprint, SeaLevelTerrain, TerrainElevationProvider,
};
pub use sample_gen::generate_orbit_sample_ts;
pub use streamer::stream_ts_file;
pub use telemetry::{parse_klv_pes_payload, FmvTelemetry, VmtiTarget};
pub use video::{create_default_video_decoder, CodecError, RgbaFrame, VideoDecoder};

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct Collector {
        klv_snaps: Vec<FmvTelemetry>,
        decoded_frames: usize,
        first_dims: Option<(u32, u32)>,
        keyframes: usize,
        decoder: Box<dyn VideoDecoder>,
    }

    impl Collector {
        fn new() -> Self {
            Self {
                klv_snaps: Vec::new(),
                decoded_frames: 0,
                first_dims: None,
                keyframes: 0,
                decoder: create_default_video_decoder(),
            }
        }
    }

    impl MpegTsDemuxListener for Collector {
        fn on_klv_pes_packet(
            &mut self,
            program_number: i32,
            _pid: u16,
            _stream_type: u8,
            pts_90k: i64,
            klv_pes_payload: &[u8],
        ) {
            let snaps = parse_klv_pes_payload(
                klv_pes_payload,
                Some("TEST"),
                program_number,
                pts_90k,
                true,
                Some(&SeaLevelTerrain),
            );
            self.klv_snaps.extend(snaps);
        }

        fn on_video_access_unit(
            &mut self,
            _program_number: i32,
            video_stream_type: u8,
            _pts_90k: i64,
            keyframe: bool,
            _au_ts_packets: &[u8],
            video_elementary_bytes: &[u8],
        ) {
            if keyframe {
                self.keyframes += 1;
            }
            if let Ok(frames) = self
                .decoder
                .decode_access_unit(video_stream_type, video_elementary_bytes)
            {
                for f in frames {
                    if self.first_dims.is_none() {
                        self.first_dims = Some((f.width, f.height));
                    }
                    self.decoded_frames += 1;
                }
            }
        }
    }

    #[test]
    fn demuxes_and_decodes_baltic_recon_ts() {
        let ts_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../data/baltic_recon_demo_short.ts");
        let raw_ts = std::fs::read(&ts_path).expect("read baltic_recon_demo_short.ts");

        let mut demux = MpegTsDemuxer::new();
        let mut col = Collector::new();
        // Feed in 1316-byte UDP-sized chunks to exercise boundary reassembly
        for chunk in raw_ts.chunks(7 * TS_PACKET_SIZE) {
            demux.feed(chunk, &mut col);
        }
        demux.flush_pending(&mut col);
        if let Ok(rem) = col.decoder.flush() {
            col.decoded_frames += rem.len();
        }

        assert_eq!(col.klv_snaps.len(), 643, "Must decode all 643 KLV packets");
        assert!(col.keyframes >= 10, "Must detect IDR keyframes");
        assert!(
            col.decoded_frames >= 640,
            "Expected ~643 decoded 720p frames, got {}",
            col.decoded_frames
        );
        assert_eq!(col.first_dims, Some((1280, 720)));
        assert_eq!(col.klv_snaps[0].display_callsign(), "SKYDIO-01");
        assert_eq!(col.klv_snaps[0].klv_tags.len(), 47);
    }

    #[test]
    fn generates_and_decodes_synthetic_reaper11_sample() {
        let out_path = std::env::temp_dir().join("goat_crust_reaper11_unit_test.ts");
        let _ = std::fs::remove_file(&out_path);
        generate_orbit_sample_ts(&out_path, Some("REAPER-11"), 2, 10)
            .expect("generate synthetic sample");
        let bytes = std::fs::read(&out_path).expect("read generated .ts");
        let _ = std::fs::remove_file(&out_path);
        assert!(bytes.len() > 20 * TS_PACKET_SIZE);

        let mut demux = MpegTsDemuxer::new();
        let mut col = Collector::new();
        demux.feed(&bytes, &mut col);
        demux.flush_pending(&mut col);
        if let Ok(rem) = col.decoder.flush() {
            col.decoded_frames += rem.len();
        }

        assert_eq!(col.klv_snaps.len(), 20);
        assert_eq!(col.first_dims, Some((640, 360)));
        assert!(col.decoded_frames >= 18, "Decoded {} frames", col.decoded_frames);
        assert_eq!(col.klv_snaps[0].display_callsign(), "REAPER-11");
        assert!(col.klv_snaps[0].has_valid_footprint_corners());
        assert_eq!(col.klv_snaps[0].vmti_targets.len(), 1);
        assert_eq!(col.klv_snaps[0].target_id_or_zero(), 101);
    }

    #[test]
    fn decodes_explosion_ts_sps_with_16bit_hrd_vui() {
        // Exact SPS + PPS from `baltic_recon_explosion.ts` (Main Profile L3.0, 640x360 cropped
        // from 40x23 MBs, with VUI HRD `bit_rate_value_minus1` having 16 leading zero bits).
        let explosion_sps_pps: [u8; 45] = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x4D, 0x40, 0x1E, 0x95, 0xA0, 0x28, 0x0B, 0xFE, 0x5C,
            0x04, 0x40, 0x00, 0x00, 0xFA, 0x00, 0x00, 0x2E, 0xE0, 0x38, 0x00, 0x00, 0x07, 0xA1,
            0x20, 0x00, 0x00, 0xF4, 0x24, 0x0B, 0xBC, 0xB8, 0x28, 0x00, 0x00, 0x00, 0x01, 0x68,
            0xCE, 0x3C, 0x80,
        ];
        #[cfg(feature = "openh264")]
        {
            let sanitized =
                crate::video::openh264_impl::sanitize_h264_sps_vui_for_openh264(&explosion_sps_pps[..37])
                    .expect("must strip HRD VUI from explosion SPS");
            assert_eq!(
                sanitized,
                vec![0x00, 0x00, 0x00, 0x01, 0x67, 0x4D, 0x40, 0x1E, 0x95, 0xA0, 0x28, 0x0B, 0xFE, 0x54]
            );
        }
        let mut dec = create_default_video_decoder();
        dec.decode_access_unit(0x1B, &explosion_sps_pps)
            .expect("SPS+PPS decode must succeed");

        // Also verify live `baltic_recon_explosion.ts` recording if available locally
        let exp_path = PathBuf::from(r"D:\DEV\PROJECTS\fmv-sim\data\recordings\baltic_recon_explosion.ts");
        if exp_path.is_file() {
            let raw = std::fs::read(&exp_path).expect("read explosion ts");
            let slice_len = raw.len().min(TS_PACKET_SIZE * 15_000);
            let mut demux = MpegTsDemuxer::new();
            let mut col = Collector::new();
            demux.feed(&raw[..slice_len], &mut col);
            demux.flush_pending(&mut col);
            assert!(
                col.decoded_frames >= 100,
                "Expected >= 100 decoded explosion frames, got {}",
                col.decoded_frames
            );
            assert_eq!(col.first_dims, Some((640, 360)));
            assert_eq!(col.klv_snaps[0].display_callsign(), "SKYDIO-02");
        }
    }
}

impl FmvTelemetry {
    #[cfg(test)]
    fn target_id_or_zero(&self) -> i32 {
        self.vmti_targets.first().map(|t| t.target_id).unwrap_or(0)
    }
}
