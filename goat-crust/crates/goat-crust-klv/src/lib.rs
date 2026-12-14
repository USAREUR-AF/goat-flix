//! Pure-Rust MISB ST 0601.19, ST 0102.12 Security, ST 0903.5/.6 VMTI,
//! and ST 1201 IMAPB KLV decoder and encoder.

pub mod ber;
pub mod imap;
pub mod st0102;
pub mod st0601;
pub mod st0903;

use ber::{
    find_smpte_ul_offset, read_ber_length, read_ber_packet_total_len, UL_ST0102_LOCAL_SET,
    UL_ST0601_LOCAL_SET, UL_ST0903_LOCAL_SET,
};
pub use st0102::{SecurityClassification, SecurityMetadata};
pub use st0601::{st0601_tag_name, UasDatalinkPacket};
pub use st0903::{LocationPackData, VTargetPackData, VmtiLocalSetData};

/// Top-level decoded MISB message discovered inside an MPEG-TS PES payload or raw KLV stream.
#[derive(Debug, Clone, PartialEq)]
pub enum DecodedMisbMessage {
    St0601 {
        packet: UasDatalinkPacket,
        raw_klv: Vec<u8>,
    },
    St0903 {
        vmti: VmtiLocalSetData,
        raw_klv: Vec<u8>,
    },
    St0102 {
        security: SecurityMetadata,
        raw_klv: Vec<u8>,
    },
}

/// Scans an arbitrary PES payload (including Synchronous `0x15` Metadata AU headers or
/// Asynchronous `0x06` raw BER-TLV buffers) and decodes all SMPTE 336M MISB messages.
pub fn parse_misb_pes_payload(pes_payload: &[u8]) -> Vec<DecodedMisbMessage> {
    if pes_payload.len() < 18 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut cursor = 0usize;
    while cursor + 18 <= pes_payload.len() {
        let Some(ul_idx) = find_smpte_ul_offset(pes_payload, cursor) else {
            break;
        };
        if ul_idx + 17 > pes_payload.len() {
            break;
        }
        let Some(total_len) = read_ber_packet_total_len(pes_payload, ul_idx) else {
            cursor = ul_idx + 4;
            continue;
        };
        let exact = &pes_payload[ul_idx..ul_idx + total_len];
        if let Some((val_len, len_bytes)) = read_ber_length(&exact[16..]) {
            let body_start = 16 + len_bytes;
            let body_end = (body_start + val_len).min(exact.len());
            let body = &exact[body_start..body_end];
            let ul = &exact[0..16];

            if matches_ul_family(ul, &UL_ST0601_LOCAL_SET) {
                let packet = UasDatalinkPacket::decode_local_set(body);
                out.push(DecodedMisbMessage::St0601 {
                    packet,
                    raw_klv: exact.to_vec(),
                });
            } else if matches_ul_family(ul, &UL_ST0903_LOCAL_SET) {
                let vmti = VmtiLocalSetData::decode_local_set(body);
                out.push(DecodedMisbMessage::St0903 {
                    vmti,
                    raw_klv: exact.to_vec(),
                });
            } else if matches_ul_family(ul, &UL_ST0102_LOCAL_SET) {
                let security = SecurityMetadata::decode_local_set(body);
                out.push(DecodedMisbMessage::St0102 {
                    security,
                    raw_klv: exact.to_vec(),
                });
            }
        }
        cursor = ul_idx + total_len;
    }
    out
}

/// Matches 16-byte SMPTE ULs ignoring the version byte (`ul[7]`) so ST 0601.1..19 and ST 0903.3..6 all match.
#[inline]
fn matches_ul_family(ul: &[u8], expected: &[u8; 16]) -> bool {
    ul.len() == 16 && ul[0..7] == expected[0..7] && ul[8..13] == expected[8..13]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ber::verify_misb_checksum;

    fn hex_to_bytes(hex: &str) -> Vec<u8> {
        (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect()
    }

    #[test]
    fn decodes_baltic_recon_frame0_matching_jmisb_within_1e6() {
        let raw_hex = "060e2b34020b01010e01030101000000820148\
02080006622007b50fb0\
0311464d562d53494d2d42414c5449432d3031\
040955532d5832442d3037\
0502f2680602eccd07020000080116\
0a1d546163746963616c205265636f6e20517561642028465056204f534429\
0b0c454f2d48442047696d62616c\
0c065747532d3834\
0d04512c9ada0e04114d0dff0f02113d\
10022d8311021a1012041baf198a1304e3d89571140401ccfec715040008800316020985\
1704512e13971804114d95fc19020bab\
1a0204211b02fc091c02018d1d0208101e02fd361f0202c22002feff2102fa7f\
301c01010102010203052f2f5553410c01020d060055005300411602000c\
3801163b09534b5944494f2d30314101104b02117e\
5204512ef50f5304114d29ba5404512e68435504114e72335604512d7b5e5704114de1445804512ddcc55904114cffad\
5a04fbbbbbbc5b04000000007103029c4701027c7c";
        let raw = hex_to_bytes(raw_hex);
        assert!(verify_misb_checksum(&raw), "ST 0601 CRC-16 checksum 0x7c7c must verify");

        let parsed = parse_misb_pes_payload(&raw);
        assert_eq!(parsed.len(), 1);
        let DecodedMisbMessage::St0601 { packet: p, .. } = &parsed[0] else {
            panic!("Expected ST 0601 packet");
        };

        assert_eq!(p.display_tags.len(), 47, "Must populate all 47 displayable MISB tags");
        assert_eq!(p.precision_timestamp_us, Some(1_796_739_568_046_000));
        assert_eq!(p.mission_id.as_deref(), Some("FMV-SIM-BALTIC-01"));
        assert_eq!(p.tail_number.as_deref(), Some("US-X2D-07"));
        assert_eq!(p.callsign.as_deref(), Some("SKYDIO-01"));
        assert_eq!(p.designation.as_deref(), Some("Tactical Recon Quad (FPV OSD)"));
        assert_eq!(p.sensor_name.as_deref(), Some("EO-HD Gimbal"));

        assert!((p.sensor_lat_deg.unwrap() - 57.07563601298054).abs() < 1e-9);
        assert!((p.sensor_lon_deg.unwrap() - 24.329523967732452).abs() < 1e-9);
        assert!((p.alt_msl_m.unwrap() - 440.027466239414).abs() < 1e-6);
        assert!((p.alt_hae_m.unwrap() - 459.7650110627908).abs() < 1e-6);
        assert!((p.alt_agl_m.unwrap() - 436.5546875).abs() < 1e-6);
        assert!((p.heading_deg.unwrap() - 340.8889906157015).abs() < 1e-6);
        assert!((p.pitch_deg.unwrap() - (-2.999999990221113)).abs() < 1e-6);
        assert!((p.roll_deg.unwrap() - 0.0).abs() < 1e-9);
        assert!((p.hfov_deg.unwrap() - 32.0009155413138).abs() < 1e-6);
        assert!((p.vfov_deg.unwrap() - 18.325474937056534).abs() < 1e-6);
        assert!((p.rel_az_deg.unwrap() - 38.93060172883109).abs() < 1e-6);
        assert!((p.rel_el_deg.unwrap() - (-39.5915199162399)).abs() < 1e-6);
        assert!((p.slant_range_m.unwrap() - 648.5020277668959).abs() < 1e-6);
        assert!((p.center_lat_deg.unwrap() - 57.079677976239324).abs() < 1e-9);
        assert!((p.center_lon_deg.unwrap() - 24.33244195968492).abs() < 1e-9);

        let sec = p.security.as_ref().expect("ST 0102 security");
        assert_eq!(sec.classification.as_deref(), Some("UNCLASSIFIED"));
        assert_eq!(sec.classifying_country.as_deref(), Some("//USA"));
        assert_eq!(sec.object_country_codes.as_deref(), Some("USA"));
        assert_eq!(sec.version, Some(12));
    }

    #[test]
    fn decodes_and_verifies_jmisb_st0903_vmti_fixture() {
        let standalone_hex = "060e2b34020b01010e010303060000003b\
0401050802028009020168\
652a2965010301e24004010205015f0a0326672b0b0326651f110a45d99ce02ffcd01305231301b414020140\
01029c86";
        let raw = hex_to_bytes(standalone_hex);
        assert!(verify_misb_checksum(&raw), "ST 0903 standalone checksum 0x9c86 must verify");

        let msgs = parse_misb_pes_payload(&raw);
        assert_eq!(msgs.len(), 1);
        let DecodedMisbMessage::St0903 { vmti, .. } = &msgs[0] else {
            panic!("Expected ST 0903 packet");
        };
        assert_eq!(vmti.frame_width, Some(640));
        assert_eq!(vmti.frame_height, Some(360));
        assert_eq!(vmti.targets.len(), 1);
        let t = &vmti.targets[0];
        assert_eq!(t.target_id, 101);
        assert_eq!(t.target_centroid_pixel_num, Some(123_456));
        assert_eq!(t.target_priority, Some(2));
        assert_eq!(t.target_confidence_level, Some(95));
        assert_eq!(t.centroid_pix_row, Some(180));
        assert_eq!(t.centroid_pix_col, Some(320));
        assert!((t.target_location_offset_lat.unwrap() - 0.0015).abs() < 2e-5);
        assert!((t.target_location_offset_lon.unwrap() - (-0.0025)).abs() < 2e-5);
        let loc = t.target_location.unwrap();
        assert!((loc.lat_deg - 49.7001).abs() < 1e-6);
        assert!((loc.lon_deg - 11.9502).abs() < 1e-6);
        assert!((loc.hae_m.unwrap() - 415.0).abs() < 1e-6);
    }

    #[test]
    fn encodes_and_roundtrips_st0601_st0102_st0903_packet() {
        let pkt = UasDatalinkPacket {
            precision_timestamp_us: Some(1_700_000_000_000_000),
            mission_id: Some("GOAT-CRUST-TEST".into()),
            tail_number: Some("AF-09-011".into()),
            designation: Some("MQ-9A".into()),
            callsign: Some("REAPER-11".into()),
            sensor_name: Some("MTS-B EO/IR".into()),
            sensor_lat_deg: Some(49.6980),
            sensor_lon_deg: Some(11.9390),
            alt_msl_m: Some(1350.0),
            alt_agl_m: Some(935.0),
            heading_deg: Some(123.45),
            pitch_deg: Some(0.8),
            roll_deg: Some(-12.0),
            ground_speed_mps: Some(58.0),
            hfov_deg: Some(18.0),
            vfov_deg: Some(10.2),
            rel_az_deg: Some(85.5),
            rel_el_deg: Some(-30.25),
            rel_roll_deg: Some(0.0),
            slant_range_m: Some(1850.0),
            center_lat_deg: Some(49.7000),
            center_lon_deg: Some(11.9500),
            center_elev_msl_m: Some(415.0),
            full_corner_lats: [Some(49.702), Some(49.702), Some(49.698), Some(49.698)],
            full_corner_lons: [Some(11.946), Some(11.954), Some(11.954), Some(11.946)],
            security: Some(SecurityMetadata {
                classification: Some("UNCLASSIFIED".into()),
                cc_coding_method: Some(2),
                classifying_country: Some("//USA".into()),
                version: Some(12),
                ..Default::default()
            }),
            vmti: Some(VmtiLocalSetData {
                version_number: Some(5),
                frame_width: Some(640),
                frame_height: Some(360),
                targets: vec![VTargetPackData {
                    target_id: 101,
                    target_centroid_pixel_num: Some(180 * 640 + 320 + 1),
                    target_location: Some(LocationPackData {
                        lat_deg: 49.7001,
                        lon_deg: 11.9502,
                        hae_m: Some(415.0),
                    }),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };

        let bytes = pkt.encode_packet();
        assert!(verify_misb_checksum(&bytes));
        let parsed = parse_misb_pes_payload(&bytes);
        assert_eq!(parsed.len(), 1);
        let DecodedMisbMessage::St0601 { packet: rt, .. } = &parsed[0] else {
            panic!("Expected ST 0601");
        };
        assert_eq!(rt.callsign.as_deref(), Some("REAPER-11"));
        assert!((rt.sensor_lat_deg.unwrap() - 49.6980).abs() < 1e-6);
        assert!((rt.alt_agl_m.unwrap() - 935.0).abs() < 0.02);
        assert_eq!(rt.vmti.as_ref().unwrap().targets[0].target_id, 101);
    }
}
