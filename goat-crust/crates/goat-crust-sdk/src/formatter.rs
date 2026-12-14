//! Key-expression and JSON payload formatter for the GOAT STANAG 4609 FMV publishing architecture
//! (Pattern 3: Split Hierarchical Keys with version-first `v1`, entity-last `<uas-id>`,
//! and `volatile/` prefix ahead of `<anchor>`).

use goat_crust_stanag4609::FmvTelemetry;
use serde_json::{json, Map, Value};
use std::time::{SystemTime, UNIX_EPOCH};

pub const SCHEMA_GOAT_FMV_TELEMETRY_V1: &str = "goat.fmv.telemetry.v1";
pub const SCHEMA_ATTEST_FEEDS_V1: &str = "attest/schema/feeds/v1";
pub const DEFAULT_ANCHOR: &str = "usareur-af/g6";
pub const DEFAULT_SITE: &str = "goat-cast";
pub const DEFAULT_WEBRTC_TEMPLATE: &str = "UAS-{uas_id}";

pub fn sanitize_anchor(raw_anchor: &str) -> String {
    let mut s = raw_anchor.trim();
    if let Some(rest) = s.strip_prefix("volatile/") {
        s = rest;
    }
    let mut sb = String::with_capacity(s.len());
    let mut prev_slash = true;
    for c in s.chars() {
        if c == '/' || c == '\\' {
            if !prev_slash {
                sb.push('/');
                prev_slash = true;
            }
        } else if c == '*' || c == '?' || c == '$' || c == '#' || c.is_whitespace() {
            sb.push('-');
            prev_slash = false;
        } else if ('\x21'..='\x7E').contains(&c) {
            sb.push(c);
            prev_slash = false;
        }
    }
    while sb.ends_with('/') {
        sb.pop();
    }
    let mut cleaned = sb.as_str();
    while let Some(rest) = cleaned.strip_prefix("volatile/") {
        cleaned = rest;
    }
    if cleaned.is_empty() {
        DEFAULT_ANCHOR.to_string()
    } else {
        cleaned.to_string()
    }
}

pub fn sanitize_segment(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let mut sb = String::with_capacity(trimmed.len());
    let mut prev_dash = false;
    for c in trimmed.chars() {
        let safe = c.is_ascii_alphanumeric() || c == '_' || c == '.';
        if safe {
            sb.push(c);
            prev_dash = false;
        } else if !prev_dash && !sb.is_empty() {
            sb.push('-');
            prev_dash = true;
        }
    }
    while sb.ends_with('-') {
        sb.pop();
    }
    if sb.is_empty() {
        fallback.to_string()
    } else {
        sb
    }
}

pub fn sanitize_uas_id(raw_uas_id: &str) -> String {
    sanitize_segment(raw_uas_id, "UAS-UNKNOWN")
}

pub fn sanitize_site(raw_site: &str) -> String {
    sanitize_segment(raw_site, DEFAULT_SITE)
}

pub fn resolve_uas_id(
    snap: Option<&FmvTelemetry>,
    uas_id_override: &str,
    fallback_stream_id: &str,
) -> String {
    if !uas_id_override.trim().is_empty() {
        return sanitize_uas_id(uas_id_override);
    }
    if let Some(s) = snap {
        let disp = s.display_callsign();
        if !disp.trim().is_empty() {
            return sanitize_uas_id(disp);
        }
    }
    sanitize_uas_id(fallback_stream_id)
}

/// `<anchor>/presence/<uas-id>` liveliness token key.
pub fn presence_key(anchor: &str, uas_id: &str) -> String {
    format!("{}/presence/{}", sanitize_anchor(anchor), sanitize_uas_id(uas_id))
}

/// `<anchor>/fmv/state/v1/<uas-id>` persisted 1–10 Hz COP state key.
pub fn cop_state_key(anchor: &str, uas_id: &str) -> String {
    format!("{}/fmv/state/v1/{}", sanitize_anchor(anchor), sanitize_uas_id(uas_id))
}

/// `volatile/<anchor>/stream/fmv/telemetry/v1/<uas-id>` 30 Hz telemetry key.
pub fn volatile_telemetry_key(anchor: &str, uas_id: &str) -> String {
    format!(
        "volatile/{}/stream/fmv/telemetry/v1/{}",
        sanitize_anchor(anchor),
        sanitize_uas_id(uas_id)
    )
}

/// `volatile/<anchor>/stream/fmv/klv/v1/<uas-id>` 30 Hz raw BER-TLV KLV key.
pub fn volatile_klv_key(anchor: &str, uas_id: &str) -> String {
    format!(
        "volatile/{}/stream/fmv/klv/v1/{}",
        sanitize_anchor(anchor),
        sanitize_uas_id(uas_id)
    )
}

/// `volatile/<anchor>/stream/fmv/ts/v1/<uas-id>` AU-batched MPEG-TS video key.
pub fn volatile_ts_key(anchor: &str, uas_id: &str) -> String {
    format!(
        "volatile/{}/stream/fmv/ts/v1/{}",
        sanitize_anchor(anchor),
        sanitize_uas_id(uas_id)
    )
}

/// `attest/queryable/feeds/<site>/<uas-id>` feed catalog advertisement key.
pub fn feed_catalog_key(site: &str, uas_id: &str) -> String {
    format!(
        "attest/queryable/feeds/{}/{}",
        sanitize_site(site),
        sanitize_uas_id(uas_id)
    )
}

pub fn resolve_webrtc_path(template: &str, uas_id: &str) -> String {
    let clean_uas = sanitize_uas_id(uas_id);
    let tpl = if template.trim().is_empty() {
        DEFAULT_WEBRTC_TEMPLATE
    } else {
        template.trim()
    };
    let resolved = tpl
        .replace("{uas_id}", &clean_uas)
        .replace("{callsign}", &clean_uas)
        .replace("<uas-id>", &clean_uas);
    let trimmed = resolved.trim_start_matches('/');
    if trimmed.is_empty() {
        format!("UAS-{clean_uas}")
    } else {
        trimmed.to_string()
    }
}

pub fn format_telemetry_json_bytes(
    snap: Option<&FmvTelemetry>,
    uas_id: Option<&str>,
    frame_index: u64,
    stream_time_sec: f64,
    webrtc_path_template: &str,
    stanag_udp_uri: &str,
) -> Vec<u8> {
    let val = format_telemetry_json(
        snap,
        uas_id,
        frame_index,
        stream_time_sec,
        webrtc_path_template,
        stanag_udp_uri,
    );
    serde_json::to_vec(&val).unwrap_or_default()
}

pub fn format_telemetry_json(
    snap: Option<&FmvTelemetry>,
    uas_id: Option<&str>,
    frame_index: u64,
    stream_time_sec: f64,
    webrtc_path_template: &str,
    stanag_udp_uri: &str,
) -> Value {
    let clean_uas = match uas_id {
        Some(u) if !u.trim().is_empty() => sanitize_uas_id(u),
        _ => resolve_uas_id(snap, "", ""),
    };
    let pts_90k = snap.map(|s| s.pts_90k.max(0)).unwrap_or(0);
    let pts_us = (pts_90k * 100) / 9;
    let now_us = now_epoch_us();
    let precision_us = snap
        .map(|s| if s.precision_timestamp_us > 0 { s.precision_timestamp_us } else { now_us })
        .unwrap_or(now_us);

    let mut root = Map::new();
    root.insert("schema".into(), json!(SCHEMA_GOAT_FMV_TELEMETRY_V1));
    root.insert("uas_id".into(), json!(clean_uas));
    root.insert("frame_index".into(), json!(frame_index));
    root.insert("precision_timestamp_us".into(), json!(precision_us));
    root.insert("pts_us".into(), json!(pts_us));
    root.insert("pts_90khz".into(), json!(pts_90k));
    root.insert("sim_time_s".into(), json!(round_dec(stream_time_sec, 3)));

    if let Some(s) = snap {
        if let Some(ref m) = s.mission_id.as_ref().filter(|x| !x.trim().is_empty()) {
            root.insert("mission_id".into(), json!(m));
        }
        if let Some(ref t) = s.tail_number.as_ref().filter(|x| !x.trim().is_empty()) {
            root.insert("tail_number".into(), json!(t));
        }
        if let Some(ref d) = s.designation.as_ref().filter(|x| !x.trim().is_empty()) {
            root.insert("designation".into(), json!(d));
        }
    }

    let lat = snap.map(|s| finite_or(s.sensor_lat, 0.0)).unwrap_or(0.0);
    let lon = snap.map(|s| finite_or(s.sensor_lon, 0.0)).unwrap_or(0.0);
    let alt_hae = snap
        .map(|s| {
            if s.alt_hae_m.is_finite() {
                s.alt_hae_m
            } else if s.alt_msl_m.is_finite() {
                s.alt_msl_m
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);
    let alt_msl = snap.map(|s| finite_or(s.alt_msl_m, alt_hae)).unwrap_or(alt_hae);
    let alt_agl = snap.map(|s| finite_or(s.alt_agl_m, 0.0)).unwrap_or(0.0);
    let heading = snap
        .map(|s| if s.heading_deg.is_finite() { normalize_azimuth(s.heading_deg) } else { 0.0 })
        .unwrap_or(0.0);
    let pitch = snap.map(|s| finite_or(s.pitch_deg, 0.0)).unwrap_or(0.0);
    let roll = snap.map(|s| finite_or(s.roll_deg, 0.0)).unwrap_or(0.0);
    let gs = snap.map(|s| finite_or(s.ground_speed_mps, 0.0)).unwrap_or(0.0);
    let tas = snap.map(|s| finite_or(s.true_airspeed_mps, gs)).unwrap_or(gs);
    let course = extract_optional_klv_f64(snap, "PlatformCourseAngle", heading);
    let vspeed = extract_optional_klv_f64(snap, "PlatformVerticalSpeed", 0.0);

    root.insert(
        "platform".into(),
        json!({
            "lat_deg": round_dec(lat, 6),
            "lon_deg": round_dec(lon, 6),
            "alt_hae_m": round_dec(alt_hae, 2),
            "alt_msl_m": round_dec(alt_msl, 2),
            "alt_agl_m": round_dec(alt_agl, 2),
            "heading_deg": round_dec(heading, 2),
            "course_deg": round_dec(normalize_azimuth(course), 2),
            "pitch_deg": round_dec(pitch, 2),
            "roll_deg": round_dec(roll, 2),
            "ground_speed_mps": round_dec(gs, 2),
            "true_airspeed_mps": round_dec(tas, 2),
            "vertical_speed_mps": round_dec(vspeed, 2),
        }),
    );

    let rel_az = snap.map(|s| finite_or(s.rel_az_deg, 0.0)).unwrap_or(0.0);
    let rel_el = snap.map(|s| finite_or(s.rel_el_deg, 0.0)).unwrap_or(0.0);
    let rel_roll = snap.map(|s| finite_or(s.rel_roll_deg, 0.0)).unwrap_or(0.0);
    let hfov = snap.map(|s| finite_or(s.hfov_deg, 0.0)).unwrap_or(0.0);
    let vfov = snap.map(|s| finite_or(s.vfov_deg, 0.0)).unwrap_or(0.0);
    let slant_range = snap.map(|s| finite_or(s.slant_range_m, 0.0)).unwrap_or(0.0);
    let target_width = snap.map(|s| finite_or(s.target_width_m, 0.0)).unwrap_or(0.0);
    let look_az_true = normalize_azimuth(heading + rel_az);
    let look_depression = -(pitch + rel_el);
    let gsd_m = if target_width > 0.0 {
        target_width / 1920.0
    } else if slant_range > 0.0 && hfov > 0.0 && hfov < 179.0 {
        (2.0 * slant_range * (hfov * 0.5).to_radians().tan()) / 1920.0
    } else {
        0.0
    };
    let has_center = snap.is_some_and(FmvTelemetry::has_valid_frame_center);

    let mut sensor = Map::new();
    sensor.insert("rel_azimuth_deg".into(), json!(round_dec(rel_az, 2)));
    sensor.insert("rel_elevation_deg".into(), json!(round_dec(rel_el, 2)));
    sensor.insert("rel_roll_deg".into(), json!(round_dec(rel_roll, 2)));
    sensor.insert("hfov_deg".into(), json!(round_dec(hfov, 2)));
    sensor.insert("vfov_deg".into(), json!(round_dec(vfov, 2)));
    sensor.insert("look_azimuth_true_deg".into(), json!(round_dec(look_az_true, 2)));
    sensor.insert("look_depression_deg".into(), json!(round_dec(look_depression, 2)));
    sensor.insert("slant_range_m".into(), json!(round_dec(slant_range, 2)));
    sensor.insert("horizontal_gsd_m".into(), json!(round_dec(gsd_m, 3)));
    sensor.insert("gimbal_tracking".into(), json!(has_center));
    sensor.insert("gimbal_locked".into(), json!(has_center));
    if let Some(sn) = snap
        .and_then(|s| s.sensor_name.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        sensor.insert("sensor_name".into(), json!(sn));
    }
    root.insert("sensor".into(), Value::Object(sensor));

    let center_lat = if has_center { snap.unwrap().center_lat } else { lat };
    let center_lon = if has_center { snap.unwrap().center_lon } else { lon };
    let center_msl = snap.map(|s| finite_or(s.center_elev_msl_m, 0.0)).unwrap_or(0.0);
    let geoid_offset = snap
        .map(|s| {
            if s.alt_hae_m.is_finite() && s.alt_msl_m.is_finite() {
                s.alt_hae_m - s.alt_msl_m
            } else {
                0.0
            }
        })
        .unwrap_or(0.0);
    let center_hae = center_msl + geoid_offset;

    let (corner_lats_val, corner_lons_val) = if let Some(s) = snap.filter(|s| s.has_valid_footprint_corners()) {
        let la: Vec<f64> = s.corner_lats.unwrap().iter().map(|&v| round_dec(v, 6)).collect();
        let lo: Vec<f64> = s.corner_lons.unwrap().iter().map(|&v| round_dec(v, 6)).collect();
        (json!(la), json!(lo))
    } else {
        (json!([]), json!([]))
    };
    let ray_cast = snap.is_some_and(|s| s.corners_computed_by_ray_cast);
    root.insert(
        "footprint".into(),
        json!({
            "center_lat_deg": round_dec(center_lat, 6),
            "center_lon_deg": round_dec(center_lon, 6),
            "center_elev_hae_m": round_dec(center_hae, 2),
            "center_elev_msl_m": round_dec(center_msl, 2),
            "corner_lats": corner_lats_val,
            "corner_lons": corner_lons_val,
            "horizon_clamped": look_depression < 0.5 && ray_cast,
            "elevation_source": if ray_cast { "TERRAIN_RAYCAST" } else { "MISB_ST0601_CORNERS" },
        }),
    );

    let mut streams = Map::new();
    streams.insert(
        "webrtc_path".into(),
        json!(resolve_webrtc_path(webrtc_path_template, &clean_uas)),
    );
    if !stanag_udp_uri.trim().is_empty() {
        streams.insert("stanag_udp_uri".into(), json!(stanag_udp_uri.trim()));
    }
    root.insert("streams".into(), Value::Object(streams));

    if let Some(s) = snap {
        let mut sec = Map::new();
        if let Some(ref c) = s.classification.as_ref().filter(|x| !x.trim().is_empty()) {
            sec.insert("classification".into(), json!(c));
        }
        if let Some(ref cc) = s.country_coding.as_ref().filter(|x| !x.trim().is_empty()) {
            sec.insert("country_coding".into(), json!(cc));
        }
        if let Some(ref cav) = s.caveats.as_ref().filter(|x| !x.trim().is_empty()) {
            sec.insert("caveats".into(), json!(cav));
        }
        if !sec.is_empty() {
            root.insert("security".into(), Value::Object(sec));
        }

        if !s.vmti_targets.is_empty() {
            let arr: Vec<Value> = s.vmti_targets.iter().map(|t| t.to_json_value()).collect();
            root.insert("vmti_targets".into(), Value::Array(arr));
        }
    }

    Value::Object(root)
}

pub fn format_feed_catalog_json_bytes(
    snap: Option<&FmvTelemetry>,
    anchor: &str,
    site: &str,
    uas_id: Option<&str>,
    webrtc_path_template: &str,
    stanag_udp_uri: &str,
) -> Vec<u8> {
    let clean_anchor = sanitize_anchor(anchor);
    let clean_site = sanitize_site(site);
    let clean_uas = match uas_id {
        Some(u) if !u.trim().is_empty() => sanitize_uas_id(u),
        _ => resolve_uas_id(snap, "", ""),
    };
    let webrtc_path = resolve_webrtc_path(webrtc_path_template, &clean_uas);

    let mut root = Map::new();
    root.insert("schema".into(), json!(SCHEMA_ATTEST_FEEDS_V1));
    root.insert("feed_id".into(), json!(format!("{clean_site}/{clean_uas}")));
    root.insert("site".into(), json!(clean_site));
    root.insert("uas_id".into(), json!(clean_uas));
    root.insert("kind".into(), json!("FMV_STANAG_4609"));
    root.insert("status".into(), json!("LIVE"));
    root.insert("updated_at".into(), json!(iso8601_now()));
    root.insert("webrtc_path".into(), json!(webrtc_path));
    root.insert("presence_key".into(), json!(presence_key(&clean_anchor, &clean_uas)));
    root.insert("state_key".into(), json!(cop_state_key(&clean_anchor, &clean_uas)));
    root.insert(
        "telemetry_key".into(),
        json!(volatile_telemetry_key(&clean_anchor, &clean_uas)),
    );
    root.insert("klv_key".into(), json!(volatile_klv_key(&clean_anchor, &clean_uas)));
    root.insert("ts_key".into(), json!(volatile_ts_key(&clean_anchor, &clean_uas)));

    if !stanag_udp_uri.trim().is_empty() {
        root.insert("stanag_udp_uri".into(), json!(stanag_udp_uri.trim()));
    }
    if let Some(s) = snap.filter(|s| s.has_valid_ownship_position()) {
        root.insert("lat_deg".into(), json!(round_dec(s.sensor_lat, 6)));
        root.insert("lon_deg".into(), json!(round_dec(s.sensor_lon, 6)));
    }

    serde_json::to_vec(&Value::Object(root)).unwrap_or_default()
}

fn finite_or(v: f64, fallback: f64) -> f64 {
    if v.is_finite() { v } else { fallback }
}

fn normalize_azimuth(deg: f64) -> f64 {
    if !deg.is_finite() {
        0.0
    } else {
        deg.rem_euclid(360.0)
    }
}

fn round_dec(val: f64, decimals: i32) -> f64 {
    if !val.is_finite() {
        return 0.0;
    }
    let scale = 10f64.powi(decimals);
    (val * scale).round() / scale
}

fn extract_optional_klv_f64(snap: Option<&FmvTelemetry>, key_fragment: &str, fallback: f64) -> f64 {
    let Some(s) = snap else {
        return fallback;
    };
    for (k, raw) in &s.klv_tags {
        if k.contains(key_fragment) {
            let mut num = String::new();
            for c in raw.chars() {
                if c.is_ascii_digit() || c == '-' || c == '+' || c == '.' {
                    num.push(c);
                } else if !num.is_empty() {
                    break;
                }
            }
            if let Ok(v) = num.parse::<f64>() {
                if v.is_finite() {
                    return v;
                }
            }
        }
    }
    fallback
}

fn now_epoch_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

fn iso8601_now() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}Z")
}
