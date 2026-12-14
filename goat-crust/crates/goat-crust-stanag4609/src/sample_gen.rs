//! Synthetic STANAG 4609 `.ts` stream generator (`REAPER-11` orbit clip with H.264 video
//! + Asynchronous MISB ST 0601 / ST 0102 / ST 0903 VMTI metadata) requiring zero external OS dependencies.

use crate::mux::Stanag4609TsMuxer;
use crate::projector::{project_from_sensor_pose, ConstantTerrainMsl};
use goat_crust_klv::{SecurityMetadata, UasDatalinkPacket, VTargetPackData, VmtiLocalSetData};
use std::f64::consts::PI;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Generates a synthetic STANAG 4609 `.ts` file (640x360 H.264 + MISB ST 0601/0102/0903 KLV)
/// depicting an orbiting platform tracking a moving vehicle target.
#[cfg(feature = "openh264")]
pub fn generate_orbit_sample_ts(
    output_ts: &Path,
    callsign: Option<&str>,
    duration_sec: u32,
    fps: u32,
) -> io::Result<PathBuf> {
    use crate::video::openh264_impl::OpenH264VideoEncoder;

    if let Some(parent) = output_ts.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }

    let width: usize = 640;
    let height: usize = 360;
    let rate = fps.clamp(5, 30);
    let total_frames = (duration_sec.max(2) * rate).max(rate * 2);
    let cs = callsign
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("REAPER-11");

    let orbit_center_lat = 49.6980_f64;
    let orbit_center_lon = 11.9390_f64;
    let orbit_radius_lat = 0.0160_f64;
    let orbit_radius_lon = 0.0245_f64;
    let alt_msl = 1_350.0_f64;
    let ground_elev_msl = 415.0_f64;

    let mut encoder = OpenH264VideoEncoder::new(width, height, rate, 1_500_000)
        .map_err(|e| io::Error::other(e.to_string()))?;
    let mut muxer = Stanag4609TsMuxer::new();
    let mut ts_out = Vec::with_capacity((total_frames as usize) * 8 * 1024);

    let base_epoch_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(1_700_000_000_000);
    let terrain = ConstantTerrainMsl(ground_elev_msl);

    for f in 0..total_frames {
        let t_sec = (f as f64) / (rate as f64);
        let theta = (2.0 * PI * (f as f64)) / (total_frames as f64);

        let sensor_lat = orbit_center_lat + orbit_radius_lat * theta.cos();
        let sensor_lon = orbit_center_lon + orbit_radius_lon * theta.sin();
        let d_lat = -orbit_radius_lat * theta.sin();
        let d_lon = orbit_radius_lon * theta.cos() * orbit_center_lat.to_radians().cos();
        let heading_deg = (d_lon.atan2(d_lat).to_degrees() + 360.0) % 360.0;

        let stare_lat = orbit_center_lat + 0.0010 * theta.sin();
        let stare_lon = orbit_center_lon + 0.0014 * theta.cos();

        let north_m = (stare_lat - sensor_lat) * 111_132.92;
        let east_m = (stare_lon - sensor_lon) * 111_132.92 * sensor_lat.to_radians().cos();
        let down_m = alt_msl - ground_elev_msl;
        let horiz_dist_m = north_m.hypot(east_m);
        let slant_range_m = horiz_dist_m.hypot(down_m);
        let look_true_az = (east_m.atan2(north_m).to_degrees() + 360.0) % 360.0;
        let rel_az_deg = (look_true_az - heading_deg + 360.0) % 360.0;
        let rel_el_deg = -(down_m.atan2(horiz_dist_m.max(1.0)).to_degrees());

        let hfov_deg = 18.0;
        let vfov_deg = 10.2;

        let proj = project_from_sensor_pose(
            sensor_lat,
            sensor_lon,
            alt_msl,
            heading_deg,
            0.0,
            -12.0,
            rel_az_deg,
            rel_el_deg,
            0.0,
            hfov_deg,
            vfov_deg,
            Some(&terrain),
        );

        let (c_lats, c_lons) = match proj {
            Some(p) => (p.corner_lats, p.corner_lons),
            None => (
                [
                    stare_lat + 0.0025,
                    stare_lat + 0.0025,
                    stare_lat - 0.0025,
                    stare_lat - 0.0025,
                ],
                [
                    stare_lon - 0.0035,
                    stare_lon + 0.0035,
                    stare_lon + 0.0035,
                    stare_lon - 0.0035,
                ],
            ),
        };

        let tgt_col = ((width as f64) * (0.50 + 0.22 * (theta * 2.0).cos()))
            .round()
            .clamp(40.0, (width - 40) as f64) as i32;
        let tgt_row = ((height as f64) * (0.50 + 0.20 * (theta * 2.0).sin()))
            .round()
            .clamp(40.0, (height - 40) as f64) as i32;

        let rgb = render_synthetic_eoir_rgb(
            width,
            height,
            f,
            t_sec,
            cs,
            alt_msl,
            heading_deg,
            slant_range_m,
            stare_lat,
            stare_lon,
            tgt_col,
            tgt_row,
        );

        let force_idr = (f % rate) == 0;
        if force_idr {
            muxer.write_pat_and_pmt(&mut ts_out);
        }

        let pts_90k = 90_000u64 + ((f as u64) * 90_000) / (rate as u64);
        let frame_epoch_us = (base_epoch_ms + (t_sec * 1000.0).round() as u64) * 1000;
        let pixel_num = (tgt_row as u64) * (width as u64) + (tgt_col as u64) + 1;

        let klv_pkt = UasDatalinkPacket {
            precision_timestamp_us: Some(frame_epoch_us),
            mission_id: Some("GOAT-CAST-DEMO".into()),
            tail_number: Some("AF-09-011".into()),
            designation: Some("MQ-9A".into()),
            callsign: Some(cs.to_string()),
            sensor_name: Some("MTS-B EO/IR".into()),
            image_coordinate_system: Some("WGS-84".into()),
            sensor_lat_deg: Some(sensor_lat),
            sensor_lon_deg: Some(sensor_lon),
            alt_msl_m: Some(alt_msl),
            alt_agl_m: Some(alt_msl - ground_elev_msl),
            heading_deg: Some(heading_deg),
            pitch_deg: Some(0.8),
            roll_deg: Some(-12.0),
            ground_speed_mps: Some(58.0),
            hfov_deg: Some(hfov_deg),
            vfov_deg: Some(vfov_deg),
            rel_az_deg: Some(rel_az_deg),
            rel_el_deg: Some(rel_el_deg),
            rel_roll_deg: Some(0.0),
            slant_range_m: Some(slant_range_m),
            center_lat_deg: Some(stare_lat),
            center_lon_deg: Some(stare_lon),
            center_elev_msl_m: Some(ground_elev_msl),
            full_corner_lats: c_lats.map(Some),
            full_corner_lons: c_lons.map(Some),
            security: Some(SecurityMetadata {
                classification: Some("UNCLASSIFIED".into()),
                cc_coding_method: Some(2),
                classifying_country: Some("//USA".into()),
                version: Some(12),
                ..Default::default()
            }),
            vmti: Some(VmtiLocalSetData {
                version_number: Some(5),
                frame_width: Some(width as u32),
                frame_height: Some(height as u32),
                targets: vec![VTargetPackData {
                    target_id: 101,
                    target_centroid_pixel_num: Some(pixel_num),
                    centroid_pix_row: Some(tgt_row as u32),
                    centroid_pix_col: Some(tgt_col as u32),
                    target_confidence_level: Some(92),
                    target_priority: Some(1),
                    ..Default::default()
                }],
                ..Default::default()
            }),
            ..Default::default()
        };

        let raw_klv = klv_pkt.encode_packet();
        // Write KLV immediately ahead of video AU so IDR preambles carry synchronized telemetry
        muxer.write_klv_pes(pts_90k, &raw_klv, &mut ts_out);

        let (is_idr, annex_b) = encoder
            .encode_rgb8(&rgb, force_idr)
            .map_err(|e| io::Error::other(e.to_string()))?;
        muxer.write_h264_access_unit(pts_90k, is_idr || force_idr, &annex_b, &mut ts_out);
    }

    fs::write(output_ts, &ts_out)?;
    Ok(output_ts.to_path_buf())
}

#[cfg(not(feature = "openh264"))]
pub fn generate_orbit_sample_ts(
    _output_ts: &Path,
    _callsign: Option<&str>,
    _duration_sec: u32,
    _fps: u32,
) -> io::Result<PathBuf> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Synthetic H.264 sample generation requires the default 'openh264' feature",
    ))
}

#[allow(clippy::too_many_arguments)]
fn render_synthetic_eoir_rgb(
    w: usize,
    h: usize,
    frame_idx: u32,
    t_sec: f64,
    callsign: &str,
    alt_m: f64,
    hdg_deg: f64,
    slant_m: f64,
    ctr_lat: f64,
    ctr_lon: f64,
    tgt_col: i32,
    tgt_row: i32,
) -> Vec<u8> {
    let mut canvas = RgbCanvas::new(w, h, [14, 24, 22]);

    // Scrolling terrain grid
    let pan_x = ((t_sec * 0.6).cos() * 45.0).round() as i32;
    let pan_y = ((t_sec * 0.6).sin() * 35.0).round() as i32;
    let mut x = -80i32;
    while x < (w as i32) + 80 {
        canvas.draw_line(x + pan_x, 0, x + pan_x - 30, h as i32, [28, 48, 42]);
        x += 48;
    }
    let mut y = -80i32;
    while y < (h as i32) + 80 {
        canvas.draw_line(0, y + pan_y, w as i32, y + pan_y + 20, [28, 48, 42]);
        y += 48;
    }

    // Simulated road corridor
    for off in -4..=4 {
        canvas.draw_line(
            40,
            (h as i32) - 40 + pan_y / 2 + off,
            (w as i32) - 40,
            50 + pan_y / 2 + off,
            [42, 62, 56],
        );
    }

    // Hot EO/IR vehicle signature + amber VMTI-101 track gate
    canvas.fill_rect(tgt_col - 9, tgt_row - 5, 18, 10, [245, 250, 245]);
    canvas.stroke_rect(tgt_col - 18, tgt_row - 14, 36, 28, [251, 191, 36]);
    canvas.draw_text(tgt_col - 26, tgt_row - 24, "VMTI-101", [251, 191, 36]);

    // Center gimbal reticle
    let cx = (w / 2) as i32;
    let cy = (h / 2) as i32;
    canvas.draw_line(cx - 38, cy, cx - 10, cy, [56, 189, 248]);
    canvas.draw_line(cx + 10, cy, cx + 38, cy, [56, 189, 248]);
    canvas.draw_line(cx, cy - 38, cx, cy - 10, [56, 189, 248]);
    canvas.draw_line(cx, cy + 10, cx, cy + 38, [56, 189, 248]);
    canvas.stroke_rect(cx - 4, cy - 4, 8, 8, [56, 189, 248]);

    // Top & bottom OSD bars
    canvas.darken_rect(0, 0, w as i32, 26);
    canvas.darken_rect(0, (h as i32) - 26, w as i32, 26);

    let top_hud = format!(
        "{callsign}  HDG {hdg_deg:05.1} DEG  ALT {alt_m:.0}M MSL  RNG {slant_m:.0}M"
    );
    canvas.draw_text(10, 8, &top_hud, [134, 239, 172]);

    let bot_hud = format!(
        "CTR {ctr_lat:.5}, {ctr_lon:.5}   FRM #{frame_idx:04}   T+{t_sec:.1}S"
    );
    canvas.draw_text(10, (h as i32) - 18, &bot_hud, [226, 232, 240]);

    canvas.buf
}

struct RgbCanvas {
    w: usize,
    h: usize,
    buf: Vec<u8>,
}

impl RgbCanvas {
    fn new(w: usize, h: usize, bg: [u8; 3]) -> Self {
        let mut buf = vec![0u8; w * h * 3];
        for px in buf.chunks_exact_mut(3) {
            px.copy_from_slice(&bg);
        }
        Self { w, h, buf }
    }

    #[inline]
    fn set_px(&mut self, x: i32, y: i32, c: [u8; 3]) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            let idx = ((y as usize) * self.w + (x as usize)) * 3;
            self.buf[idx..idx + 3].copy_from_slice(&c);
        }
    }

    fn fill_rect(&mut self, x0: i32, y0: i32, rw: i32, rh: i32, c: [u8; 3]) {
        for y in y0..(y0 + rh) {
            for x in x0..(x0 + rw) {
                self.set_px(x, y, c);
            }
        }
    }

    fn darken_rect(&mut self, x0: i32, y0: i32, rw: i32, rh: i32) {
        let xs = x0.max(0) as usize;
        let xe = (x0 + rw).clamp(0, self.w as i32) as usize;
        let ys = y0.max(0) as usize;
        let ye = (y0 + rh).clamp(0, self.h as i32) as usize;
        for y in ys..ye {
            for x in xs..xe {
                let idx = (y * self.w + x) * 3;
                self.buf[idx] /= 3;
                self.buf[idx + 1] /= 3;
                self.buf[idx + 2] /= 3;
            }
        }
    }

    fn stroke_rect(&mut self, x0: i32, y0: i32, rw: i32, rh: i32, c: [u8; 3]) {
        self.draw_line(x0, y0, x0 + rw, y0, c);
        self.draw_line(x0 + rw, y0, x0 + rw, y0 + rh, c);
        self.draw_line(x0 + rw, y0 + rh, x0, y0 + rh, c);
        self.draw_line(x0, y0 + rh, x0, y0, c);
    }

    fn draw_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, c: [u8; 3]) {
        let dx = (x1 - x0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let dy = -(y1 - y0).abs();
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.set_px(x0, y0, c);
            if x0 == x1 && y0 == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x0 += sx;
            }
            if e2 <= dx {
                err += dx;
                y0 += sy;
            }
        }
    }

    /// Clean procedural 6x9 vector HUD text renderer (zero font files or external dependencies).
    fn draw_text(&mut self, mut x: i32, y: i32, text: &str, c: [u8; 3]) {
        for ch in text.chars() {
            for &(x0, y0, x1, y1) in glyph_strokes(ch.to_ascii_uppercase()) {
                self.draw_line(x + x0, y + y0, x + x1, y + y1, c);
            }
            x += 7;
        }
    }
}

fn glyph_strokes(ch: char) -> &'static [(i32, i32, i32, i32)] {
    match ch {
        '0' => &[(0, 0, 5, 0), (5, 0, 5, 8), (5, 8, 0, 8), (0, 8, 0, 0), (0, 8, 5, 0)],
        '1' => &[(1, 1, 3, 0), (3, 0, 3, 8), (1, 8, 5, 8)],
        '2' => &[(0, 0, 5, 0), (5, 0, 5, 4), (5, 4, 0, 4), (0, 4, 0, 8), (0, 8, 5, 8)],
        '3' => &[(0, 0, 5, 0), (5, 0, 5, 8), (0, 4, 5, 4), (0, 8, 5, 8)],
        '4' => &[(0, 0, 0, 4), (0, 4, 5, 4), (5, 0, 5, 8)],
        '5' => &[(5, 0, 0, 0), (0, 0, 0, 4), (0, 4, 5, 4), (5, 4, 5, 8), (5, 8, 0, 8)],
        '6' => &[(5, 0, 0, 0), (0, 0, 0, 8), (0, 8, 5, 8), (5, 8, 5, 4), (5, 4, 0, 4)],
        '7' => &[(0, 0, 5, 0), (5, 0, 2, 8)],
        '8' => &[(0, 0, 5, 0), (5, 0, 5, 8), (5, 8, 0, 8), (0, 8, 0, 0), (0, 4, 5, 4)],
        '9' => &[(5, 4, 0, 4), (0, 4, 0, 0), (0, 0, 5, 0), (5, 0, 5, 8), (5, 8, 0, 8)],
        'A' => &[(0, 8, 0, 2), (0, 2, 2, 0), (2, 0, 5, 2), (5, 2, 5, 8), (0, 4, 5, 4)],
        'B' => &[(0, 0, 0, 8), (0, 0, 4, 0), (4, 0, 5, 2), (5, 2, 4, 4), (0, 4, 4, 4), (4, 4, 5, 6), (5, 6, 4, 8), (4, 8, 0, 8)],
        'C' => &[(5, 0, 0, 0), (0, 0, 0, 8), (0, 8, 5, 8)],
        'D' => &[(0, 0, 0, 8), (0, 0, 4, 0), (4, 0, 5, 2), (5, 2, 5, 6), (5, 6, 4, 8), (4, 8, 0, 8)],
        'E' => &[(5, 0, 0, 0), (0, 0, 0, 8), (0, 4, 4, 4), (0, 8, 5, 8)],
        'F' => &[(5, 0, 0, 0), (0, 0, 0, 8), (0, 4, 4, 4)],
        'G' => &[(5, 0, 0, 0), (0, 0, 0, 8), (0, 8, 5, 8), (5, 8, 5, 4), (3, 4, 5, 4)],
        'H' => &[(0, 0, 0, 8), (5, 0, 5, 8), (0, 4, 5, 4)],
        'I' => &[(1, 0, 4, 0), (3, 0, 3, 8), (1, 8, 4, 8)],
        'J' => &[(5, 0, 5, 8), (5, 8, 1, 8), (1, 8, 0, 6)],
        'K' => &[(0, 0, 0, 8), (5, 0, 0, 4), (0, 4, 5, 8)],
        'L' => &[(0, 0, 0, 8), (0, 8, 5, 8)],
        'M' => &[(0, 8, 0, 0), (0, 0, 3, 4), (3, 4, 5, 0), (5, 0, 5, 8)],
        'N' => &[(0, 8, 0, 0), (0, 0, 5, 8), (5, 8, 5, 0)],
        'O' => &[(0, 0, 5, 0), (5, 0, 5, 8), (5, 8, 0, 8), (0, 8, 0, 0)],
        'P' => &[(0, 8, 0, 0), (0, 0, 5, 0), (5, 0, 5, 4), (5, 4, 0, 4)],
        'Q' => &[(0, 0, 5, 0), (5, 0, 5, 8), (5, 8, 0, 8), (0, 8, 0, 0), (3, 5, 5, 8)],
        'R' => &[(0, 8, 0, 0), (0, 0, 5, 0), (5, 0, 5, 4), (5, 4, 0, 4), (2, 4, 5, 8)],
        'S' => &[(5, 0, 0, 0), (0, 0, 0, 4), (0, 4, 5, 4), (5, 4, 5, 8), (5, 8, 0, 8)],
        'T' => &[(0, 0, 5, 0), (3, 0, 3, 8)],
        'U' => &[(0, 0, 0, 8), (0, 8, 5, 8), (5, 8, 5, 0)],
        'V' => &[(0, 0, 3, 8), (3, 8, 5, 0)],
        'W' => &[(0, 0, 1, 8), (1, 8, 3, 4), (3, 4, 4, 8), (4, 8, 5, 0)],
        'X' => &[(0, 0, 5, 8), (5, 0, 0, 8)],
        'Y' => &[(0, 0, 3, 4), (5, 0, 3, 4), (3, 4, 3, 8)],
        'Z' => &[(0, 0, 5, 0), (5, 0, 0, 8), (0, 8, 5, 8)],
        '-' => &[(1, 4, 4, 4)],
        '+' => &[(1, 4, 5, 4), (3, 2, 3, 6)],
        '.' => &[(2, 7, 3, 8)],
        ',' => &[(3, 7, 2, 9)],
        ':' => &[(2, 2, 3, 2), (2, 6, 3, 6)],
        '#' => &[(1, 1, 1, 7), (4, 1, 4, 7), (0, 3, 5, 3), (0, 5, 5, 5)],
        '/' => &[(0, 8, 5, 0)],
        _ => &[],
    }
}
