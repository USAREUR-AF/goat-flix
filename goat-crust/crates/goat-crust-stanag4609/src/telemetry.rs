//! Decoded STANAG 4609 / MISB ST 0601 + ST 0102 + ST 0903 telemetry snapshot (`FmvTelemetry`)
//! and `goat.fmv.telemetry.v1` JSON hydration.

use crate::projector::{
    project_from_sensor_pose, project_normalized_image_uv_to_lat_lon, TerrainElevationProvider,
};
use goat_crust_klv::{parse_misb_pes_payload, DecodedMisbMessage, UasDatalinkPacket, VmtiLocalSetData};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

/// Geo-projected MISB ST 0903 Video Moving Target Indicator (VMTI) detection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VmtiTarget {
    #[serde(rename = "targetId")]
    pub target_id: i32,
    pub lat: f64,
    pub lon: f64,
    #[serde(rename = "altHaeM")]
    pub alt_hae_m: f64,
    #[serde(rename = "pixelCol")]
    pub pixel_col: i32,
    #[serde(rename = "pixelRow")]
    pub pixel_row: i32,
    pub confidence: i32,
    pub priority: i32,
}

impl VmtiTarget {
    pub fn to_json_value(&self) -> Value {
        json!({
            "targetId": self.target_id,
            "lat": self.lat,
            "lon": self.lon,
            "altHaeM": if self.alt_hae_m.is_finite() { self.alt_hae_m } else { 0.0 },
            "pixelCol": self.pixel_col,
            "pixelRow": self.pixel_row,
            "confidence": self.confidence,
            "priority": self.priority,
        })
    }
}

/// Decoded telemetry frame from a NATO STANAG 4609 KLV packet or `goat.fmv.telemetry.v1` JSON message.
#[derive(Debug, Clone)]
pub struct FmvTelemetry {
    pub stream_id: String,
    pub program_number: i32,
    pub utc_epoch_ms: i64,
    pub precision_timestamp_us: i64,
    pub pts_90k: i64,
    pub raw_klv_bytes: Option<Vec<u8>>,

    pub mission_id: Option<String>,
    pub tail_number: Option<String>,
    pub designation: Option<String>,
    pub callsign: Option<String>,
    pub sensor_name: Option<String>,
    pub classification: Option<String>,
    pub country_coding: Option<String>,
    pub caveats: Option<String>,

    pub sensor_lat: f64,
    pub sensor_lon: f64,
    pub alt_msl_m: f64,
    pub alt_hae_m: f64,
    pub alt_agl_m: f64,
    pub heading_deg: f64,
    pub pitch_deg: f64,
    pub roll_deg: f64,
    pub ground_speed_mps: f64,
    pub true_airspeed_mps: f64,

    pub hfov_deg: f64,
    pub vfov_deg: f64,
    pub rel_az_deg: f64,
    pub rel_el_deg: f64,
    pub rel_roll_deg: f64,
    pub slant_range_m: f64,
    pub target_width_m: f64,

    pub center_lat: f64,
    pub center_lon: f64,
    pub center_elev_msl_m: f64,
    pub corner_lats: Option<[f64; 4]>,
    pub corner_lons: Option<[f64; 4]>,
    pub corners_computed_by_ray_cast: bool,

    pub vmti_targets: Vec<VmtiTarget>,
    pub klv_tags: IndexMap<String, String>,
}

impl FmvTelemetry {
    pub fn has_valid_ownship_position(&self) -> bool {
        self.sensor_lat.is_finite()
            && self.sensor_lon.is_finite()
            && self.sensor_lat.abs() <= 90.0
            && self.sensor_lon.abs() <= 180.0
            && !(self.sensor_lat.abs() < 1e-6 && self.sensor_lon.abs() < 1e-6)
    }

    pub fn has_valid_frame_center(&self) -> bool {
        self.center_lat.is_finite()
            && self.center_lon.is_finite()
            && self.center_lat.abs() <= 90.0
            && self.center_lon.abs() <= 180.0
            && !(self.center_lat.abs() < 1e-6 && self.center_lon.abs() < 1e-6)
    }

    pub fn has_valid_footprint_corners(&self) -> bool {
        let (Some(lats), Some(lons)) = (&self.corner_lats, &self.corner_lons) else {
            return false;
        };
        for i in 0..4 {
            if !lats[i].is_finite()
                || !lons[i].is_finite()
                || lats[i].abs() > 90.0
                || lons[i].abs() > 180.0
            {
                return false;
            }
        }
        true
    }

    pub fn effective_alt_m(&self) -> f64 {
        if self.alt_msl_m.is_finite() {
            self.alt_msl_m
        } else if self.alt_hae_m.is_finite() {
            self.alt_hae_m
        } else if self.alt_agl_m.is_finite() {
            self.alt_agl_m
        } else {
            0.0
        }
    }

    pub fn display_callsign(&self) -> &str {
        for cand in [&self.callsign, &self.tail_number, &self.mission_id] {
            if let Some(s) = cand.as_deref() {
                if !s.trim().is_empty() {
                    return s.trim();
                }
            }
        }
        &self.stream_id
    }

    pub fn has_raw_klv_bytes(&self) -> bool {
        self.raw_klv_bytes.as_ref().is_some_and(|b| !b.is_empty())
    }

    /// Hydrates an `FmvTelemetry` snapshot from a GOAT `goat.fmv.telemetry.v1` JSON object.
    pub fn from_goat_telemetry_json(root: &Value) -> Option<Self> {
        let obj = root.as_object()?;
        let uas_id = obj
            .get("uas_id")
            .and_then(Value::as_str)
            .unwrap_or("UAS")
            .to_string();
        let now_us = now_epoch_ms() * 1000;
        let precision_us = obj
            .get("precision_timestamp_us")
            .and_then(Value::as_i64)
            .unwrap_or(now_us);
        let pts_90k = obj.get("pts_90khz").and_then(Value::as_i64).unwrap_or(0);
        let mission_id = opt_str(obj.get("mission_id"));
        let tail_number = opt_str(obj.get("tail_number"));
        let designation = opt_str(obj.get("designation"));

        let plat = obj.get("platform");
        let s_lat = opt_f64(plat, "lat_deg");
        let s_lon = opt_f64(plat, "lon_deg");
        let alt_hae = opt_f64(plat, "alt_hae_m");
        let alt_msl = opt_f64(plat, "alt_msl_m");
        let alt_agl = opt_f64(plat, "alt_agl_m");
        let hdg = opt_f64(plat, "heading_deg");
        let pitch = opt_f64(plat, "pitch_deg");
        let roll = opt_f64(plat, "roll_deg");
        let gs = opt_f64(plat, "ground_speed_mps");
        let tas = opt_f64(plat, "true_airspeed_mps");

        let sens = obj.get("sensor");
        let rel_az = opt_f64(sens, "rel_azimuth_deg");
        let rel_el = opt_f64(sens, "rel_elevation_deg");
        let rel_roll = opt_f64(sens, "rel_roll_deg");
        let hfov = opt_f64(sens, "hfov_deg");
        let vfov = opt_f64(sens, "vfov_deg");
        let slant = opt_f64(sens, "slant_range_m");
        let sensor_name = sens.and_then(|s| opt_str(s.get("sensor_name")));

        let fp = obj.get("footprint");
        let c_lat = opt_f64(fp, "center_lat_deg");
        let c_lon = opt_f64(fp, "center_lon_deg");
        let c_msl = opt_f64(fp, "center_elev_msl_m");
        let mut c_lats = None;
        let mut c_lons = None;
        let mut ray_cast = false;
        if let Some(fp_obj) = fp {
            if let (Some(ja_lat), Some(ja_lon)) = (
                fp_obj.get("corner_lats").and_then(Value::as_array),
                fp_obj.get("corner_lons").and_then(Value::as_array),
            ) {
                if ja_lat.len() == 4 && ja_lon.len() == 4 {
                    let mut la = [f64::NAN; 4];
                    let mut lo = [f64::NAN; 4];
                    for i in 0..4 {
                        la[i] = ja_lat[i].as_f64().unwrap_or(f64::NAN);
                        lo[i] = ja_lon[i].as_f64().unwrap_or(f64::NAN);
                    }
                    c_lats = Some(la);
                    c_lons = Some(lo);
                }
            }
            if let Some(es) = fp_obj.get("elevation_source").and_then(Value::as_str) {
                ray_cast = es.eq_ignore_ascii_case("SKYLORD_TERRAIN_RAYCAST")
                    || es.eq_ignore_ascii_case("TERRAIN_RAYCAST");
            }
        }

        let sec = obj.get("security");
        let cls = sec.and_then(|s| opt_str(s.get("classification")));
        let cc = sec.and_then(|s| opt_str(s.get("country_coding")));
        let cav = sec.and_then(|s| opt_str(s.get("caveats")));

        let mut vmti_list = Vec::new();
        if let Some(va) = obj.get("vmti_targets").and_then(Value::as_array) {
            for (idx, item) in va.iter().enumerate() {
                if let Some(to) = item.as_object() {
                    vmti_list.push(VmtiTarget {
                        target_id: to
                            .get("targetId")
                            .and_then(Value::as_i64)
                            .unwrap_or((idx + 1) as i64) as i32,
                        lat: to.get("lat").and_then(Value::as_f64).unwrap_or(f64::NAN),
                        lon: to.get("lon").and_then(Value::as_f64).unwrap_or(f64::NAN),
                        alt_hae_m: to.get("altHaeM").and_then(Value::as_f64).unwrap_or(0.0),
                        pixel_col: to.get("pixelCol").and_then(Value::as_i64).unwrap_or(-1) as i32,
                        pixel_row: to.get("pixelRow").and_then(Value::as_i64).unwrap_or(-1) as i32,
                        confidence: to.get("confidence").and_then(Value::as_i64).unwrap_or(80) as i32,
                        priority: to.get("priority").and_then(Value::as_i64).unwrap_or(1) as i32,
                    });
                }
            }
        }

        let mut tags = IndexMap::new();
        tags.insert(
            "Schema".to_string(),
            obj.get("schema")
                .and_then(Value::as_str)
                .unwrap_or("goat.fmv.telemetry.v1")
                .to_string(),
        );
        tags.insert("UAS ID".to_string(), uas_id.clone());
        if let Some(ref m) = mission_id {
            tags.insert("MissionId".to_string(), m.clone());
        }
        if let Some(ref c) = cls {
            tags.insert("SecurityClassification".to_string(), c.clone());
        }

        Some(Self {
            stream_id: uas_id.clone(),
            program_number: 1,
            utc_epoch_ms: precision_us / 1000,
            precision_timestamp_us: precision_us,
            pts_90k,
            raw_klv_bytes: None,
            mission_id,
            tail_number,
            designation,
            callsign: Some(uas_id),
            sensor_name,
            classification: cls,
            country_coding: cc,
            caveats: cav,
            sensor_lat: s_lat,
            sensor_lon: s_lon,
            alt_msl_m: alt_msl,
            alt_hae_m: alt_hae,
            alt_agl_m: alt_agl,
            heading_deg: hdg,
            pitch_deg: pitch,
            roll_deg: roll,
            ground_speed_mps: gs,
            true_airspeed_mps: tas,
            hfov_deg: hfov,
            vfov_deg: vfov,
            rel_az_deg: rel_az,
            rel_el_deg: rel_el,
            rel_roll_deg: rel_roll,
            slant_range_m: slant,
            target_width_m: f64::NAN,
            center_lat: c_lat,
            center_lon: c_lon,
            center_elev_msl_m: c_msl,
            corner_lats: c_lats,
            corner_lons: c_lons,
            corners_computed_by_ray_cast: ray_cast,
            vmti_targets: vmti_list,
            klv_tags: tags,
        })
    }
}

/// Parses an Asynchronous (`0x06`), Synchronous (`0x15`), or raw BER-TLV KLV payload into `FmvTelemetry` frames.
pub fn parse_klv_pes_payload(
    pes_payload: &[u8],
    stream_id_hint: Option<&str>,
    program_number: i32,
    pts_90k: i64,
    enable_ray_cast_fallback: bool,
    terrain_provider: Option<&dyn TerrainElevationProvider>,
) -> Vec<FmvTelemetry> {
    let messages = parse_misb_pes_payload(pes_payload);
    if messages.is_empty() {
        return Vec::new();
    }

    let mut standalone_vmti: Option<&VmtiLocalSetData> = None;
    for m in &messages {
        if let DecodedMisbMessage::St0903 { vmti, .. } = m {
            standalone_vmti = Some(vmti);
        }
    }

    let mut out = Vec::new();
    for m in &messages {
        if let DecodedMisbMessage::St0601 { packet, raw_klv } = m {
            out.push(extract_uas_datalink(
                packet,
                standalone_vmti,
                stream_id_hint,
                program_number,
                pts_90k,
                enable_ray_cast_fallback,
                terrain_provider,
                raw_klv.clone(),
            ));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn extract_uas_datalink(
    pkt: &UasDatalinkPacket,
    standalone_vmti: Option<&VmtiLocalSetData>,
    stream_id_hint: Option<&str>,
    program_number: i32,
    pts_90k: i64,
    enable_ray_cast_fallback: bool,
    terrain_provider: Option<&dyn TerrainElevationProvider>,
    raw_klv: Vec<u8>,
) -> FmvTelemetry {
    let now_ms = now_epoch_ms();
    let (utc_epoch_ms, precision_timestamp_us) = match pkt.precision_timestamp_us {
        Some(us) if us > 0 => ((us / 1000) as i64, us as i64),
        _ => (now_ms, now_ms * 1000),
    };

    let (classification, country_coding, caveats) = match &pkt.security {
        Some(sec) => (
            sec.classification.clone(),
            sec.classifying_country.clone(),
            sec.caveats.clone(),
        ),
        None => (None, None, None),
    };

    let sensor_lat = pkt.sensor_lat_deg.unwrap_or(f64::NAN);
    let sensor_lon = pkt.sensor_lon_deg.unwrap_or(f64::NAN);
    let alt_msl_m = pkt.alt_msl_m.unwrap_or(f64::NAN);
    let alt_hae_m = pkt.alt_hae_m.unwrap_or(f64::NAN);
    let alt_agl_m = pkt.alt_agl_m.unwrap_or(f64::NAN);

    let heading_deg = pkt.heading_deg.unwrap_or(f64::NAN);
    let pitch_deg = pkt.pitch_deg.unwrap_or(f64::NAN);
    let roll_deg = pkt.roll_deg.unwrap_or(f64::NAN);
    let true_airspeed_mps = pkt.true_airspeed_mps.unwrap_or(f64::NAN);
    let ground_speed_mps = pkt.ground_speed_mps.unwrap_or(true_airspeed_mps);

    let hfov_deg = pkt.hfov_deg.unwrap_or(f64::NAN);
    let vfov_deg = pkt.vfov_deg.unwrap_or(f64::NAN);
    let rel_az_deg = pkt.rel_az_deg.unwrap_or(f64::NAN);
    let rel_el_deg = pkt.rel_el_deg.unwrap_or(f64::NAN);
    let rel_roll_deg = pkt.rel_roll_deg.unwrap_or(f64::NAN);
    let mut slant_range_m = pkt.slant_range_m.unwrap_or(f64::NAN);
    let target_width_m = pkt.target_width_m.unwrap_or(f64::NAN);

    let mut center_lat = pkt.center_lat_deg.unwrap_or(f64::NAN);
    let mut center_lon = pkt.center_lon_deg.unwrap_or(f64::NAN);
    let mut center_elev_msl_m = pkt.center_elev_msl_m.unwrap_or(f64::NAN);

    let mut corner_lats: Option<[f64; 4]> = None;
    let mut corner_lons: Option<[f64; 4]> = None;
    let mut ray_cast_used = false;

    if pkt.full_corner_lats.iter().all(|v| v.is_some_and(f64::is_finite))
        && pkt.full_corner_lons.iter().all(|v| v.is_some_and(f64::is_finite))
    {
        corner_lats = Some(pkt.full_corner_lats.map(|v| v.unwrap()));
        corner_lons = Some(pkt.full_corner_lons.map(|v| v.unwrap()));
    } else if center_lat.is_finite()
        && center_lon.is_finite()
        && pkt.offset_corner_lats.iter().all(|v| v.is_some_and(f64::is_finite))
        && pkt.offset_corner_lons.iter().all(|v| v.is_some_and(f64::is_finite))
    {
        corner_lats = Some(pkt.offset_corner_lats.map(|v| center_lat + v.unwrap()));
        corner_lons = Some(pkt.offset_corner_lons.map(|v| center_lon + v.unwrap()));
    }

    if corner_lats.is_none()
        && enable_ray_cast_fallback
        && sensor_lat.is_finite()
        && sensor_lon.is_finite()
    {
        let eff_alt = if alt_msl_m.is_finite() {
            alt_msl_m
        } else if alt_hae_m.is_finite() {
            alt_hae_m
        } else {
            500.0
        };
        if let Some(proj) = project_from_sensor_pose(
            sensor_lat,
            sensor_lon,
            eff_alt,
            heading_deg,
            pitch_deg,
            roll_deg,
            rel_az_deg,
            rel_el_deg,
            rel_roll_deg,
            hfov_deg,
            vfov_deg,
            terrain_provider,
        ) {
            corner_lats = Some(proj.corner_lats);
            corner_lons = Some(proj.corner_lons);
            ray_cast_used = true;
            if !center_lat.is_finite() || !center_lon.is_finite() {
                center_lat = proj.center_lat;
                center_lon = proj.center_lon;
                center_elev_msl_m = proj.center_elev_msl_m;
            }
            if !slant_range_m.is_finite() {
                slant_range_m = proj.slant_range_m;
            }
        }
    }

    if (!center_lat.is_finite() || !center_lon.is_finite()) && corner_lats.is_some() {
        let la = corner_lats.unwrap();
        let lo = corner_lons.unwrap();
        center_lat = 0.25 * (la[0] + la[1] + la[2] + la[3]);
        center_lon = 0.25 * (lo[0] + lo[1] + lo[2] + lo[3]);
    }

    let vmti_src = pkt.vmti.as_ref().or(standalone_vmti);
    let vmti_targets = extract_vmti_targets(
        vmti_src,
        center_lat,
        center_lon,
        center_elev_msl_m,
        corner_lats.as_ref(),
        corner_lons.as_ref(),
    );

    let resolved_stream_id = resolve_stable_stream_id(
        stream_id_hint,
        program_number,
        pkt.callsign.as_deref(),
        pkt.tail_number.as_deref(),
        pkt.mission_id.as_deref(),
    );

    FmvTelemetry {
        stream_id: resolved_stream_id,
        program_number,
        utc_epoch_ms,
        precision_timestamp_us,
        pts_90k,
        raw_klv_bytes: Some(raw_klv),
        mission_id: pkt.mission_id.clone(),
        tail_number: pkt.tail_number.clone(),
        designation: pkt.designation.clone(),
        callsign: pkt.callsign.clone(),
        sensor_name: pkt.sensor_name.clone(),
        classification,
        country_coding,
        caveats,
        sensor_lat,
        sensor_lon,
        alt_msl_m,
        alt_hae_m,
        alt_agl_m,
        heading_deg,
        pitch_deg,
        roll_deg,
        ground_speed_mps,
        true_airspeed_mps,
        hfov_deg,
        vfov_deg,
        rel_az_deg,
        rel_el_deg,
        rel_roll_deg,
        slant_range_m,
        target_width_m,
        center_lat,
        center_lon,
        center_elev_msl_m,
        corner_lats,
        corner_lons,
        corners_computed_by_ray_cast: ray_cast_used,
        vmti_targets,
        klv_tags: pkt.display_tags.clone(),
    }
}

fn extract_vmti_targets(
    vmti: Option<&VmtiLocalSetData>,
    center_lat: f64,
    center_lon: f64,
    center_elev_msl_m: f64,
    corner_lats: Option<&[f64; 4]>,
    corner_lons: Option<&[f64; 4]>,
) -> Vec<VmtiTarget> {
    let Some(vmti) = vmti else {
        return Vec::new();
    };
    if vmti.targets.is_empty() {
        return Vec::new();
    }
    let frame_w = vmti.frame_width.filter(|&v| v > 0).unwrap_or(1920);
    let frame_h = vmti.frame_height.filter(|&v| v > 0).unwrap_or(1080);

    let mut out = Vec::with_capacity(vmti.targets.len());
    for pack in &vmti.targets {
        let mut pix_col: i32 = pack.centroid_pix_col.map(|v| v as i32).unwrap_or(-1);
        let mut pix_row: i32 = pack.centroid_pix_row.map(|v| v as i32).unwrap_or(-1);
        if (pix_col < 0 || pix_row < 0) && frame_w > 0 {
            if let Some(pnum) = pack.target_centroid_pixel_num {
                let num = pnum.saturating_sub(1);
                pix_row = (num / (frame_w as u64)) as i32;
                pix_col = (num % (frame_w as u64)) as i32;
            }
        }

        let mut t_lat = f64::NAN;
        let mut t_lon = f64::NAN;
        let mut t_hae = pack
            .target_hae_m
            .filter(|v| v.is_finite())
            .unwrap_or(if center_elev_msl_m.is_finite() { center_elev_msl_m } else { 0.0 });

        if let Some(loc) = &pack.target_location {
            t_lat = loc.lat_deg;
            t_lon = loc.lon_deg;
            if let Some(h) = loc.hae_m.filter(|v| v.is_finite()) {
                t_hae = h;
            }
        }
        if !t_lat.is_finite() && center_lat.is_finite() && center_lon.is_finite() {
            if let (Some(dlat), Some(dlon)) =
                (pack.target_location_offset_lat, pack.target_location_offset_lon)
            {
                t_lat = center_lat + dlat;
                t_lon = center_lon + dlon;
            }
        }
        if !t_lat.is_finite() && pix_col >= 0 && pix_row >= 0 {
            if let (Some(c_lats), Some(c_lons)) = (corner_lats, corner_lons) {
                let u = (pix_col as f64) / (frame_w as f64);
                let v = (pix_row as f64) / (frame_h as f64);
                let [la, lo] = project_normalized_image_uv_to_lat_lon(u, v, c_lats, c_lons);
                t_lat = la;
                t_lon = lo;
            }
        }

        if t_lat.is_finite() && t_lon.is_finite() && t_lat.abs() <= 90.0 && t_lon.abs() <= 180.0 {
            out.push(VmtiTarget {
                target_id: pack.target_id as i32,
                lat: t_lat,
                lon: t_lon,
                alt_hae_m: t_hae,
                pixel_col: pix_col,
                pixel_row: pix_row,
                confidence: pack.target_confidence_level.map(|v| v as i32).unwrap_or(80),
                priority: pack.target_priority.map(|v| v as i32).unwrap_or(1),
            });
        }
    }
    out
}

fn resolve_stable_stream_id(
    hint: Option<&str>,
    program_number: i32,
    callsign: Option<&str>,
    tail_number: Option<&str>,
    mission_id: Option<&str>,
) -> String {
    for cand in [callsign, tail_number, mission_id, hint] {
        if let Some(s) = cand {
            let t = s.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    if program_number > 1 {
        format!("UAS-P{program_number}")
    } else {
        "UAS".to_string()
    }
}

fn opt_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn opt_f64(parent: Option<&Value>, key: &str) -> f64 {
    parent
        .and_then(|p| p.get(key))
        .and_then(Value::as_f64)
        .unwrap_or(f64::NAN)
}

pub fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
