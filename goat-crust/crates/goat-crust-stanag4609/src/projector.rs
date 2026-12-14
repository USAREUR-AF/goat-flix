//! 3D pinhole camera ground ray-caster and 4-corner projective homography mapper for STANAG 4609 streams.

const METERS_PER_DEG_LAT: f64 = 111_132.92;
const MAX_RAY_RANGE_M: f64 = 45_000.0;

/// Pluggable terrain elevation callback (`Send + Sync`) returning terrain height in meters MSL.
pub trait TerrainElevationProvider: Send + Sync {
    fn elevation_meters_msl(&self, lat_deg: f64, lon_deg: f64) -> f64;

    fn is_sea_level_default(&self) -> bool {
        false
    }
}

/// Default WGS-84 sea-level (`0.0 m MSL`) terrain elevation provider.
#[derive(Debug, Clone, Copy, Default)]
pub struct SeaLevelTerrain;

impl TerrainElevationProvider for SeaLevelTerrain {
    #[inline]
    fn elevation_meters_msl(&self, _lat_deg: f64, _lon_deg: f64) -> f64 {
        0.0
    }

    #[inline]
    fn is_sea_level_default(&self) -> bool {
        true
    }
}

/// Constant-elevation terrain provider (e.g. local training area plateau).
#[derive(Debug, Clone, Copy)]
pub struct ConstantTerrainMsl(pub f64);

impl TerrainElevationProvider for ConstantTerrainMsl {
    #[inline]
    fn elevation_meters_msl(&self, _lat_deg: f64, _lon_deg: f64) -> f64 {
        self.0
    }
}

impl<F> TerrainElevationProvider for F
where
    F: Fn(f64, f64) -> f64 + Send + Sync,
{
    #[inline]
    fn elevation_meters_msl(&self, lat_deg: f64, lon_deg: f64) -> f64 {
        (self)(lat_deg, lon_deg)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProjectedFootprint {
    pub center_lat: f64,
    pub center_lon: f64,
    pub center_elev_msl_m: f64,
    pub slant_range_m: f64,
    pub corner_lats: [f64; 4],
    pub corner_lons: [f64; 4],
}

#[allow(clippy::too_many_arguments)]
pub fn project_from_sensor_pose(
    sensor_lat: f64,
    sensor_lon: f64,
    sensor_alt_msl_m: f64,
    heading_deg: f64,
    pitch_deg: f64,
    roll_deg: f64,
    rel_az_deg: f64,
    rel_el_deg: f64,
    rel_roll_deg: f64,
    hfov_deg: f64,
    vfov_deg: f64,
    terrain_provider: Option<&dyn TerrainElevationProvider>,
) -> Option<ProjectedFootprint> {
    if !sensor_lat.is_finite() || !sensor_lon.is_finite() {
        return None;
    }
    let mut alt_msl = if sensor_alt_msl_m.is_finite() {
        sensor_alt_msl_m
    } else {
        500.0
    };
    let hdg = if heading_deg.is_finite() { heading_deg } else { 0.0 };
    let pitch = if pitch_deg.is_finite() { pitch_deg } else { 0.0 };
    let roll = if roll_deg.is_finite() { roll_deg } else { 0.0 };
    let r_az = if rel_az_deg.is_finite() { rel_az_deg } else { 0.0 };
    let r_el = if rel_el_deg.is_finite() { rel_el_deg } else { -30.0 };
    let r_rl = if rel_roll_deg.is_finite() { rel_roll_deg } else { 0.0 };
    let hfov = if hfov_deg.is_finite() && hfov_deg > 0.05 && hfov_deg < 175.0 {
        hfov_deg
    } else {
        20.0
    };
    let vfov = if vfov_deg.is_finite() && vfov_deg > 0.05 && vfov_deg < 175.0 {
        vfov_deg
    } else {
        hfov * 9.0 / 16.0
    };

    let base_ground_msl = sample_terrain_msl(terrain_provider, sensor_lat, sensor_lon, 0.0);
    if alt_msl <= base_ground_msl + 2.0 {
        alt_msl = base_ground_msl + 120.0;
    }

    let r_ned_body = euler_yaw_pitch_roll_to_ned(hdg, pitch, roll);
    let r_body_cam = euler_yaw_pitch_roll_to_ned(r_az, r_el, r_rl);
    let r_ned_cam = mat_mul3(&r_ned_body, &r_body_cam);

    let bore_ned = mat_vec3(&r_ned_cam, [1.0, 0.0, 0.0]);
    let center_hit = cast_ned_ray_to_terrain(
        sensor_lat,
        sensor_lon,
        alt_msl,
        bore_ned,
        base_ground_msl,
        terrain_provider,
    )?;

    let tan_h = (hfov * 0.5).to_radians().tan();
    let tan_v = (vfov * 0.5).to_radians().tan();
    let cam_corners = [
        normalize3([1.0, -tan_h, -tan_v]),
        normalize3([1.0, tan_h, -tan_v]),
        normalize3([1.0, tan_h, tan_v]),
        normalize3([1.0, -tan_h, tan_v]),
    ];

    let mut c_lats = [0.0; 4];
    let mut c_lons = [0.0; 4];
    for i in 0..4 {
        let mut ray_ned = mat_vec3(&r_ned_cam, cam_corners[i]);
        if ray_ned[2] < 0.02 {
            ray_ned = normalize3([ray_ned[0], ray_ned[1], 0.02]);
        }
        let hit = cast_ned_ray_to_terrain(
            sensor_lat,
            sensor_lon,
            alt_msl,
            ray_ned,
            center_hit[2],
            terrain_provider,
        )?;
        c_lats[i] = hit[0];
        c_lons[i] = hit[1];
    }

    Some(ProjectedFootprint {
        center_lat: center_hit[0],
        center_lon: center_hit[1],
        center_elev_msl_m: center_hit[2],
        slant_range_m: center_hit[3],
        corner_lats: c_lats,
        corner_lons: c_lons,
    })
}

/// Maps normalized image pixel coordinates `(u, v)` in `[0, 1]` onto `[lat, lon]` across the 4-corner footprint.
pub fn project_normalized_image_uv_to_lat_lon(
    u: f64,
    v: f64,
    corner_lats: &[f64; 4],
    corner_lons: &[f64; 4],
) -> [f64; 2] {
    let uc = u.clamp(0.0, 1.0);
    let vc = v.clamp(0.0, 1.0);
    let w0 = (1.0 - uc) * (1.0 - vc);
    let w1 = uc * (1.0 - vc);
    let w2 = uc * vc;
    let w3 = (1.0 - uc) * vc;
    let lat = w0 * corner_lats[0] + w1 * corner_lats[1] + w2 * corner_lats[2] + w3 * corner_lats[3];
    let ref_lon = corner_lons[0];
    let lon = ref_lon
        + w1 * wrap_lon_delta(corner_lons[1] - ref_lon)
        + w2 * wrap_lon_delta(corner_lons[2] - ref_lon)
        + w3 * wrap_lon_delta(corner_lons[3] - ref_lon);
    [lat, wrap_lon_180(lon)]
}

fn cast_ned_ray_to_terrain(
    lat0: f64,
    lon0: f64,
    alt_msl0: f64,
    dir_ned: [f64; 3],
    fallback_ground_msl: f64,
    terrain_provider: Option<&dyn TerrainElevationProvider>,
) -> Option<[f64; 4]> {
    let dn = dir_ned[0];
    let de = dir_ned[1];
    let dd = dir_ned[2];
    if dd <= 0.005 {
        return None;
    }
    let meters_per_deg_lon = (METERS_PER_DEG_LAT * lat0.to_radians().cos()).max(1_000.0);
    let agl = (alt_msl0 - fallback_ground_msl).max(5.0);
    let mut slant = (agl / dd).min(MAX_RAY_RANGE_M);

    if let Some(tp) = terrain_provider {
        if !tp.is_sea_level_default() && slant < MAX_RAY_RANGE_M {
            for _ in 0..2 {
                let est_lat = lat0 + (dn * slant) / METERS_PER_DEG_LAT;
                let est_lon = lon0 + (de * slant) / meters_per_deg_lon;
                let terr_msl = sample_terrain_msl(Some(tp), est_lat, est_lon, fallback_ground_msl);
                let next_slant = (alt_msl0 - terr_msl) / dd;
                if next_slant > 1.0 && next_slant <= MAX_RAY_RANGE_M {
                    slant = next_slant;
                }
            }
        }
    }

    let hit_lat = (lat0 + (dn * slant) / METERS_PER_DEG_LAT).clamp(-89.9999, 89.9999);
    let hit_lon = wrap_lon_180(lon0 + (de * slant) / meters_per_deg_lon);
    let hit_elev = sample_terrain_msl(terrain_provider, hit_lat, hit_lon, fallback_ground_msl);
    Some([hit_lat, hit_lon, hit_elev, slant])
}

fn sample_terrain_msl(
    svc: Option<&dyn TerrainElevationProvider>,
    lat: f64,
    lon: f64,
    fallback: f64,
) -> f64 {
    match svc {
        Some(p) => {
            let elev = p.elevation_meters_msl(lat, lon);
            if elev.is_finite() { elev } else { fallback }
        }
        None => fallback,
    }
}

fn euler_yaw_pitch_roll_to_ned(yaw_deg: f64, pitch_deg: f64, roll_deg: f64) -> [[f64; 3]; 3] {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let (sr, cr) = roll_deg.to_radians().sin_cos();
    [
        [cy * cp, cy * sp * sr - sy * cr, cy * sp * cr + sy * sr],
        [sy * cp, sy * sp * sr + cy * cr, sy * sp * cr - cy * sr],
        [-sp, cp * sr, cp * cr],
    ]
}

fn mat_mul3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

fn mat_vec3(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn normalize3(v: [f64; 3]) -> [f64; 3] {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if n < 1e-12 {
        [1.0, 0.0, 0.0]
    } else {
        [v[0] / n, v[1] / n, v[2] / n]
    }
}

fn wrap_lon_delta(mut d: f64) -> f64 {
    while d > 180.0 {
        d -= 360.0;
    }
    while d < -180.0 {
        d += 360.0;
    }
    d
}

fn wrap_lon_180(lon: f64) -> f64 {
    let x = ((lon + 180.0) % 360.0 + 360.0) % 360.0 - 180.0;
    if x == -180.0 { 180.0 } else { x }
}
