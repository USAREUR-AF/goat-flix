//! MISB ST 0601.19 UAS Datalink Local Set decoder, metadata tag catalog (`Tags 1..143`), and encoder.

use crate::ber::{
    frame_ul_packet_with_checksum, read_sint_be, read_uint_be, write_tlv, BerTlvIter,
    UL_ST0601_LOCAL_SET,
};
use crate::imap::*;
use crate::st0102::SecurityMetadata;
use crate::st0903::VmtiLocalSetData;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

/// Decoded MISB ST 0601 UAS Datalink Local Set message.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UasDatalinkPacket {
    pub precision_timestamp_us: Option<u64>,
    pub mission_id: Option<String>,
    pub tail_number: Option<String>,
    pub designation: Option<String>,
    pub callsign: Option<String>,
    pub sensor_name: Option<String>,
    pub image_coordinate_system: Option<String>,

    pub sensor_lat_deg: Option<f64>,
    pub sensor_lon_deg: Option<f64>,
    pub alt_msl_m: Option<f64>,
    pub alt_hae_m: Option<f64>,
    pub alt_agl_m: Option<f64>,

    pub heading_deg: Option<f64>,
    pub course_deg: Option<f64>,
    pub pitch_deg: Option<f64>,
    pub roll_deg: Option<f64>,
    pub ground_speed_mps: Option<f64>,
    pub true_airspeed_mps: Option<f64>,
    pub vertical_speed_mps: Option<f64>,

    pub hfov_deg: Option<f64>,
    pub vfov_deg: Option<f64>,
    pub rel_az_deg: Option<f64>,
    pub rel_el_deg: Option<f64>,
    pub rel_roll_deg: Option<f64>,
    pub slant_range_m: Option<f64>,
    pub target_width_m: Option<f64>,

    pub center_lat_deg: Option<f64>,
    pub center_lon_deg: Option<f64>,
    pub center_elev_msl_m: Option<f64>,
    pub center_elev_hae_m: Option<f64>,

    pub offset_corner_lats: [Option<f64>; 4],
    pub offset_corner_lons: [Option<f64>; 4],
    pub full_corner_lats: [Option<f64>; 4],
    pub full_corner_lons: [Option<f64>; 4],

    pub lds_version: Option<u16>,
    pub security: Option<SecurityMetadata>,
    pub vmti: Option<VmtiLocalSetData>,

    /// Ordered human-readable tag map matching `jMISB` (`"<TagName> (Tag <N>)" -> "<DisplayValue>"`).
    pub display_tags: IndexMap<String, String>,
}

impl UasDatalinkPacket {
    /// Decodes the value body of a MISB ST 0601 Local Set (after the 16-byte UL and outer BER length).
    pub fn decode_local_set(body: &[u8]) -> Self {
        let mut pkt = Self::default();
        let mut narrow_pitch: Option<f64> = None;
        let mut full_pitch: Option<f64> = None;
        let mut narrow_roll: Option<f64> = None;
        let mut full_roll: Option<f64> = None;

        for (tag, val) in BerTlvIter::new(body) {
            if tag == 1 {
                // Checksum tag is an envelope trailer, not displayed in jMISB's getIdentifiers()
                continue;
            }
            let key_label = format!("{} (Tag {tag})", st0601_tag_name(tag));
            let mut disp: Option<String> = None;

            match tag {
                2 => {
                    if let Some(us) = read_uint_be(val) {
                        pkt.precision_timestamp_us = Some(us);
                        disp = Some(us.to_string());
                    }
                }
                3 => {
                    pkt.mission_id = decode_str(val);
                    disp = pkt.mission_id.clone();
                }
                4 => {
                    pkt.tail_number = decode_str(val);
                    disp = pkt.tail_number.clone();
                }
                5 => {
                    if let Some(v) = decode_angle360_u16(val) {
                        pkt.heading_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                6 => {
                    if let Some(v) = decode_pitch_i16(val) {
                        narrow_pitch = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                7 => {
                    if let Some(v) = decode_roll_i16(val) {
                        narrow_roll = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                8 => {
                    if let Some(&b) = val.first() {
                        pkt.true_airspeed_mps = Some(b as f64);
                        disp = Some(format!("{b}m/s"));
                    }
                }
                9 => {
                    if let Some(&b) = val.first() {
                        disp = Some(format!("{b}m/s"));
                    }
                }
                10 => {
                    pkt.designation = decode_str(val);
                    disp = pkt.designation.clone();
                }
                11 => {
                    pkt.sensor_name = decode_str(val);
                    disp = pkt.sensor_name.clone();
                }
                12 => {
                    pkt.image_coordinate_system = decode_str(val);
                    disp = pkt.image_coordinate_system.clone();
                }
                13 => {
                    if let Some(v) = decode_lat_i32(val) {
                        pkt.sensor_lat_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                14 => {
                    if let Some(v) = decode_lon_i32(val) {
                        pkt.sensor_lon_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                15 => {
                    if let Some(v) = decode_alt_u16(val) {
                        pkt.alt_msl_m = Some(v);
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                16 => {
                    if let Some(v) = decode_fov_u16(val) {
                        pkt.hfov_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                17 => {
                    if let Some(v) = decode_fov_u16(val) {
                        pkt.vfov_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                18 => {
                    if let Some(v) = decode_rel_az_u32(val) {
                        pkt.rel_az_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                19 => {
                    if let Some(v) = decode_rel_el_i32(val) {
                        pkt.rel_el_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                20 => {
                    if let Some(v) = decode_rel_roll_u32(val) {
                        pkt.rel_roll_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                21 => {
                    if let Some(v) = decode_range_u32(val) {
                        pkt.slant_range_m = Some(v);
                        disp = Some(format!("{v:.3}m"));
                    }
                }
                22 => {
                    if let Some(v) = decode_target_width_u16(val) {
                        pkt.target_width_m = Some(v);
                        disp = Some(format!("{v:.2}m"));
                    }
                }
                23 => {
                    if let Some(v) = decode_lat_i32(val) {
                        pkt.center_lat_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                24 => {
                    if let Some(v) = decode_lon_i32(val) {
                        pkt.center_lon_deg = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                25 => {
                    if let Some(v) = decode_alt_u16(val) {
                        pkt.center_elev_msl_m = Some(v);
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                26..=33 => {
                    if let Some(v) = decode_corner_offset_i16(val) {
                        let idx = ((tag - 26) / 2) as usize;
                        if (tag - 26) % 2 == 0 {
                            pkt.offset_corner_lats[idx] = Some(v);
                        } else {
                            pkt.offset_corner_lons[idx] = Some(v);
                        }
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                35 | 64 | 71 => {
                    if let Some(v) = decode_angle360_u16(val) {
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                36 => {
                    if let Some(&b) = val.first() {
                        disp = Some(format!("{b}m/s"));
                    }
                }
                38 | 69 | 76 => {
                    if let Some(v) = decode_alt_u16(val) {
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                40 | 67 => {
                    if let Some(v) = decode_lat_i32(val) {
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                41 | 68 => {
                    if let Some(v) = decode_lon_i32(val) {
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                42 => {
                    if let Some(v) = decode_alt_u16(val) {
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                48 => {
                    pkt.security = Some(SecurityMetadata::decode_local_set(val));
                    disp = Some("[Security metadata]".to_string());
                }
                51 => {
                    if let Some(v) = decode_vertical_speed(val) {
                        pkt.vertical_speed_mps = Some(v);
                        disp = Some(format!("{v:.2}m/s"));
                    }
                }
                56 => {
                    if let Some(&b) = val.first() {
                        pkt.ground_speed_mps = Some(b as f64);
                        disp = Some(format!("{b}m/s"));
                    }
                }
                57 => {
                    if let Some(v) = decode_range_u32(val) {
                        disp = Some(format!("{v:.3}m"));
                    }
                }
                59 => {
                    pkt.callsign = decode_str(val);
                    disp = pkt.callsign.clone();
                }
                65 => {
                    if let Some(v) = read_uint_be(val) {
                        pkt.lds_version = Some(v as u16);
                        disp = Some(v.to_string());
                    }
                }
                70 | 106 | 107 | 108 | 129 | 135 => {
                    disp = decode_str(val);
                }
                74 => {
                    pkt.vmti = Some(VmtiLocalSetData::decode_local_set(val));
                    disp = Some("[VMTI]".to_string());
                }
                75 => {
                    if let Some(v) = decode_alt_u16(val) {
                        pkt.alt_hae_m = Some(v);
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                78 => {
                    if let Some(v) = decode_alt_u16(val) {
                        pkt.center_elev_hae_m = Some(v);
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                82..=89 => {
                    let idx = ((tag - 82) / 2) as usize;
                    if (tag - 82) % 2 == 0 {
                        if let Some(v) = decode_lat_i32(val) {
                            pkt.full_corner_lats[idx] = Some(v);
                            disp = Some(format!("{v:.4}\u{00B0}"));
                        }
                    } else if let Some(v) = decode_lon_i32(val) {
                        pkt.full_corner_lons[idx] = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                90 => {
                    if let Some(v) = decode_pitch_full_i32(val) {
                        full_pitch = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                91 => {
                    if let Some(v) = decode_roll_full_i32(val) {
                        full_roll = Some(v);
                        disp = Some(format!("{v:.4}\u{00B0}"));
                    }
                }
                96 => {
                    if let Some(v) = imapb_decode(val, 0.0, 1_500_000.0) {
                        pkt.target_width_m = Some(v);
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                104 => {
                    if let Some(v) = imapb_decode(val, -900.0, 40_000.0) {
                        pkt.alt_hae_m = Some(v);
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                112 => {
                    if let Some(v) = imapb_decode(val, 0.0, 360.0) {
                        pkt.course_deg = Some(v);
                        disp = Some(format!("{v:.2}\u{00B0}"));
                    }
                }
                113 | 114 => {
                    if let Some(v) = imapb_decode(val, -900.0, 40_000.0) {
                        if tag == 113 {
                            pkt.alt_agl_m = Some(v);
                        }
                        disp = Some(format!("{v:.1}m"));
                    }
                }
                _ => {
                    disp = Some(fallback_display_value(val));
                }
            }

            if let Some(d) = disp {
                pkt.display_tags.insert(key_label, d);
            }
        }

        // Full-range angles (Tags 90/91) take precedence over narrow i16 angles (Tags 6/7), matching MisbKlvExtractor.java
        pkt.pitch_deg = full_pitch.or(narrow_pitch);
        pkt.roll_deg = full_roll.or(narrow_roll);
        if pkt.ground_speed_mps.is_none() {
            pkt.ground_speed_mps = pkt.true_airspeed_mps;
        }
        pkt
    }

    /// Encodes this `UasDatalinkPacket` into a complete SMPTE 336M ST 0601 KLV packet
    /// (16-byte UL + BER length + sorted MISB ST 0601 tags + Tag 1 Checksum).
    pub fn encode_packet(&self) -> Vec<u8> {
        let mut body = Vec::with_capacity(256);

        if let Some(ts) = self.precision_timestamp_us {
            write_tlv(2, &ts.to_be_bytes(), &mut body);
        }
        if let Some(ref s) = self.mission_id {
            write_tlv(3, s.as_bytes(), &mut body);
        }
        if let Some(ref s) = self.tail_number {
            write_tlv(4, s.as_bytes(), &mut body);
        }
        if let Some(hdg) = self.heading_deg {
            write_tlv(5, &encode_angle360_u16(hdg), &mut body);
        }
        if let Some(tas) = self.true_airspeed_mps {
            write_tlv(8, &[tas.clamp(0.0, 255.0).round() as u8], &mut body);
        }
        if let Some(ref s) = self.designation {
            write_tlv(10, s.as_bytes(), &mut body);
        }
        if let Some(ref s) = self.sensor_name {
            write_tlv(11, s.as_bytes(), &mut body);
        }
        if let Some(ref s) = self.image_coordinate_system {
            write_tlv(12, s.as_bytes(), &mut body);
        }
        if let Some(lat) = self.sensor_lat_deg {
            write_tlv(13, &encode_lat_i32(lat), &mut body);
        }
        if let Some(lon) = self.sensor_lon_deg {
            write_tlv(14, &encode_lon_i32(lon), &mut body);
        }
        if let Some(alt) = self.alt_msl_m {
            write_tlv(15, &encode_alt_u16(alt), &mut body);
        }
        if let Some(hfov) = self.hfov_deg {
            write_tlv(16, &encode_fov_u16(hfov), &mut body);
        }
        if let Some(vfov) = self.vfov_deg {
            write_tlv(17, &encode_fov_u16(vfov), &mut body);
        }
        if let Some(raz) = self.rel_az_deg {
            write_tlv(18, &encode_rel_az_u32(raz), &mut body);
        }
        if let Some(rel) = self.rel_el_deg {
            write_tlv(19, &encode_rel_el_i32(rel), &mut body);
        }
        if let Some(rrl) = self.rel_roll_deg {
            write_tlv(20, &encode_rel_roll_u32(rrl), &mut body);
        }
        if let Some(sr) = self.slant_range_m {
            write_tlv(21, &encode_range_u32(sr), &mut body);
        }
        if let Some(tw) = self.target_width_m {
            write_tlv(22, &encode_target_width_u16(tw), &mut body);
        }
        if let Some(clat) = self.center_lat_deg {
            write_tlv(23, &encode_lat_i32(clat), &mut body);
        }
        if let Some(clon) = self.center_lon_deg {
            write_tlv(24, &encode_lon_i32(clon), &mut body);
        }
        if let Some(celev) = self.center_elev_msl_m {
            write_tlv(25, &encode_alt_u16(celev), &mut body);
        }
        if let Some(ref sec) = self.security {
            write_tlv(48, &sec.encode_local_set(), &mut body);
        }
        if let Some(gs) = self.ground_speed_mps {
            write_tlv(56, &[gs.clamp(0.0, 255.0).round() as u8], &mut body);
        }
        if let Some(ref cs) = self.callsign {
            write_tlv(59, cs.as_bytes(), &mut body);
        }
        let ver = self.lds_version.unwrap_or(19);
        write_tlv(65, &[ver.min(255) as u8], &mut body);
        if let Some(ref vmti) = self.vmti {
            write_tlv(74, &vmti.encode_nested_local_set(), &mut body);
        }
        if let Some(hae) = self.alt_hae_m {
            write_tlv(75, &encode_alt_u16(hae), &mut body);
        }
        for i in 0..4 {
            if let (Some(lat), Some(lon)) = (self.full_corner_lats[i], self.full_corner_lons[i]) {
                let lat_tag = 82 + (i as u32) * 2;
                let lon_tag = lat_tag + 1;
                write_tlv(lat_tag, &encode_lat_i32(lat), &mut body);
                write_tlv(lon_tag, &encode_lon_i32(lon), &mut body);
            }
        }
        if let Some(pitch) = self.pitch_deg {
            write_tlv(90, &encode_pitch_full_i32(pitch), &mut body);
        }
        if let Some(roll) = self.roll_deg {
            write_tlv(91, &encode_roll_full_i32(roll), &mut body);
        }
        if let Some(course) = self.course_deg {
            write_tlv(112, &imapb_encode(course, 0.0, 360.0, 2), &mut body);
        }
        if let Some(agl) = self.alt_agl_m {
            write_tlv(113, &imapb_encode(agl, -900.0, 40_000.0, 3), &mut body);
        }

        frame_ul_packet_with_checksum(&UL_ST0601_LOCAL_SET, &body)
    }
}

fn decode_str(bytes: &[u8]) -> Option<String> {
    let s = String::from_utf8_lossy(bytes);
    let t = s.trim_matches(|c: char| c.is_whitespace() || c == '\0');
    if t.is_empty() {
        None
    } else {
        Some(t.to_string())
    }
}

fn fallback_display_value(val: &[u8]) -> String {
    if val.len() <= 4 {
        if let Some(u) = read_uint_be(val) {
            return u.to_string();
        }
    }
    if val.iter().all(|&b| (0x20..=0x7E).contains(&b)) {
        return String::from_utf8_lossy(val).to_string();
    }
    if let Some(s) = read_sint_be(val) {
        return s.to_string();
    }
    let mut hex = String::with_capacity(val.len() * 2 + 2);
    hex.push_str("0x");
    for &b in val.iter().take(16) {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02X}");
    }
    hex
}

/// Canonical `jMISB`-compatible tag names for MISB ST 0601.19 (`Tags 1..=143`).
pub fn st0601_tag_name(tag: u32) -> &'static str {
    match tag {
        1 => "Checksum",
        2 => "PrecisionTimeStamp",
        3 => "MissionId",
        4 => "PlatformTailNumber",
        5 => "PlatformHeadingAngle",
        6 => "PlatformPitchAngle",
        7 => "PlatformRollAngle",
        8 => "PlatformTrueAirspeed",
        9 => "PlatformIndicatedAirspeed",
        10 => "PlatformDesignation",
        11 => "ImageSourceSensor",
        12 => "ImageCoordinateSystem",
        13 => "SensorLatitude",
        14 => "SensorLongitude",
        15 => "SensorTrueAltitude",
        16 => "SensorHorizontalFov",
        17 => "SensorVerticalFov",
        18 => "SensorRelativeAzimuthAngle",
        19 => "SensorRelativeElevationAngle",
        20 => "SensorRelativeRollAngle",
        21 => "SlantRange",
        22 => "TargetWidth",
        23 => "FrameCenterLatitude",
        24 => "FrameCenterLongitude",
        25 => "FrameCenterElevation",
        26 => "OffsetCornerLatitudePoint1",
        27 => "OffsetCornerLongitudePoint1",
        28 => "OffsetCornerLatitudePoint2",
        29 => "OffsetCornerLongitudePoint2",
        30 => "OffsetCornerLatitudePoint3",
        31 => "OffsetCornerLongitudePoint3",
        32 => "OffsetCornerLatitudePoint4",
        33 => "OffsetCornerLongitudePoint4",
        34 => "IcingDetected",
        35 => "WindDirection",
        36 => "WindSpeed",
        37 => "StaticPressure",
        38 => "DensityAltitude",
        39 => "OutsideAirTemp",
        40 => "TargetLocationLatitude",
        41 => "TargetLocationLongitude",
        42 => "TargetLocationElevation",
        43 => "TargetTrackGateWidth",
        44 => "TargetTrackGateHeight",
        45 => "TargetErrorCe90",
        46 => "TargetErrorLe90",
        47 => "GenericFlagData01",
        48 => "SecurityLocalMetadataSet",
        49 => "DifferentialPressure",
        50 => "PlatformAngleOfAttack",
        51 => "PlatformVerticalSpeed",
        52 => "PlatformSideslipAngle",
        53 => "AirfieldBarometricPressure",
        54 => "AirfieldElevation",
        55 => "RelativeHumidity",
        56 => "PlatformGroundSpeed",
        57 => "GroundRange",
        58 => "PlatformFuelRemaining",
        59 => "PlatformCallSign",
        60 => "WeaponLoad",
        61 => "WeaponFired",
        62 => "LaserPrfCode",
        63 => "SensorFovName",
        64 => "PlatformMagneticHeading",
        65 => "UasLdsVersionNumber",
        66 => "TargetLocationCovariance",
        67 => "AlternatePlatformLatitude",
        68 => "AlternatePlatformLongitude",
        69 => "AlternatePlatformAltitude",
        70 => "AlternatePlatformName",
        71 => "AlternatePlatformHeading",
        72 => "EventStartTimeUtc",
        73 => "RvtLocalDataSet",
        74 => "VmtiLocalDataSet",
        75 => "SensorEllipsoidHeight",
        76 => "AlternatePlatformEllipsoidHeight",
        77 => "OperationalMode",
        78 => "FrameCenterHae",
        79 => "SensorNorthVelocity",
        80 => "SensorEastVelocity",
        81 => "ImageHorizonPixelPack",
        82 => "CornerLatPt1",
        83 => "CornerLonPt1",
        84 => "CornerLatPt2",
        85 => "CornerLonPt2",
        86 => "CornerLatPt3",
        87 => "CornerLonPt3",
        88 => "CornerLatPt4",
        89 => "CornerLonPt4",
        90 => "PlatformPitchAngleFull",
        91 => "PlatformRollAngleFull",
        92 => "PlatformAngleOfAttackFull",
        93 => "PlatformSideSlipAngle",
        94 => "MiisCoreIdentifier",
        95 => "SarMotionImageryMetadata",
        96 => "TargetWidthExtended",
        97 => "RangeImage",
        98 => "Georegistration",
        99 => "CompositeImaging",
        100 => "Segment",
        101 => "Amend",
        102 => "SdccFlp",
        103 => "DensityAltitudeExtended",
        104 => "SensorEllipsoidHeightExtended",
        105 => "AlternatePlatformEllipsoidHeightExtended",
        106 => "StreamDesignator",
        107 => "OperationalBase",
        108 => "BroadcastSource",
        109 => "RangeToRecoveryLocation",
        110 => "TimeAirborne",
        111 => "PropulsionUnitSpeed",
        112 => "PlatformCourseAngle",
        113 => "AltitudeAgl",
        114 => "RadarAltimeter",
        115 => "ControlCommand",
        116 => "ControlCommandVerification",
        117 => "SensorAzimuthRate",
        118 => "SensorElevationRate",
        119 => "SensorRollRate",
        120 => "OnBoardMiStoragePercentFull",
        121 => "ActiveWavelengthList",
        122 => "CountryCodes",
        123 => "NumberNavsatsInView",
        124 => "PositioningMethodSource",
        125 => "PlatformStatus",
        126 => "SensorControlMode",
        127 => "SensorFrameRatePack",
        128 => "WavelengthsList",
        129 => "TargetId",
        130 => "AirbaseLocations",
        131 => "TakeOffTime",
        132 => "TransmissionFrequency",
        133 => "OnBoardMiStorageCapacity",
        134 => "ZoomPercentage",
        135 => "CommunicationsMethod",
        136 => "LeapSeconds",
        137 => "CorrectionOffset",
        138 => "PayloadList",
        139 => "ActivePayloads",
        140 => "WeaponsStores",
        141 => "WaypointList",
        142 => "ViewDomain",
        143 => "MetadataSubstreamId",
        _ => "UnknownUasTag",
    }
}
