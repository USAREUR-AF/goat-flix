//! Online OGC WMS 1.1.1 (`EPSG:4326`) tiled base map fetcher and offline GeoJSON
//! (`data/maps/countries.geojson`, `europe.geo.json`, `world.geo.json`) vector/tile engine.

use crate::cli_tx::find_existing_asset_path;
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

pub const TILE_PX: usize = 256;
const MAX_CACHED_TEXTURES: usize = 340;
const FAILED_TILE_RETRY_SECS: u64 = 15;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum MapBaseSource {
    WmsOsm,
    WmsOsmGray,
    WmsTopo,
    WmsSentinel2,
    WmsEoxOsm,
    OfflineGeoJson,
    WmsCustom,
}

impl MapBaseSource {
    pub const ALL: [Self; 7] = [
        Self::WmsOsm,
        Self::WmsOsmGray,
        Self::WmsTopo,
        Self::WmsSentinel2,
        Self::WmsEoxOsm,
        Self::OfflineGeoJson,
        Self::WmsCustom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::WmsOsm => "WMS: OpenStreetMap",
            Self::WmsOsmGray => "WMS: OSM Tactical Gray",
            Self::WmsTopo => "WMS: Topographic",
            Self::WmsSentinel2 => "WMS: Sentinel-2 Satellite",
            Self::WmsEoxOsm => "WMS: EOX Street Map",
            Self::OfflineGeoJson => "Offline: GeoJSON Maps",
            Self::WmsCustom => "WMS: Custom Endpoint...",
        }
    }

    pub fn is_wms(self) -> bool {
        !matches!(self, Self::OfflineGeoJson)
    }

    pub fn preset_wms_params(self) -> Option<(&'static str, &'static str, &'static str)> {
        match self {
            Self::WmsOsm => Some(("https://ows.terrestris.de/osm/service", "OSM-WMS", "image/png")),
            Self::WmsOsmGray => Some((
                "https://ows.terrestris.de/osm-gray/service",
                "OSM-WMS",
                "image/png",
            )),
            Self::WmsTopo => Some(("https://ows.terrestris.de/osm/service", "TOPO-WMS", "image/png")),
            Self::WmsSentinel2 => Some((
                "https://tiles.maps.eox.at/wms",
                "s2cloudless-2020",
                "image/jpeg",
            )),
            Self::WmsEoxOsm => Some(("https://tiles.maps.eox.at/wms", "osm", "image/jpeg")),
            Self::OfflineGeoJson | Self::WmsCustom => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct TileKey {
    pub layer_id: String,
    pub z: u32,
    pub x: i32,
    pub y: i32,
}

/// Computes `EPSG:4326` `GlobalGeodetic` tile count `(num_x, num_y)` and degree span at zoom `z`.
/// At `z`, longitude `[-180, 180]` has `2^(z+1)` tiles and latitude `[-90, 90]` has `2^z` tiles.
pub fn epsg4326_grid(z: u32) -> (i32, i32, f64) {
    let clamped = z.clamp(0, 18);
    let num_y = 1i32 << clamped;
    let num_x = 2i32 << clamped;
    let deg = 180.0 / (num_y as f64);
    (num_x, num_y, deg)
}

/// Returns `(min_lon, min_lat, max_lon, max_lat)` for an `EPSG:4326` tile `(z, x, y)`.
pub fn epsg4326_tile_bbox(z: u32, x: i32, y: i32) -> (f64, f64, f64, f64) {
    let (_, _, deg) = epsg4326_grid(z);
    let min_lon = -180.0 + (x as f64) * deg;
    let max_lon = min_lon + deg;
    let min_lat = -90.0 + (y as f64) * deg;
    let max_lat = min_lat + deg;
    (min_lon, min_lat, max_lon, max_lat)
}

pub fn build_wms_111_getmap_url(
    base_url: &str,
    layers: &str,
    format: &str,
    min_lon: f64,
    min_lat: f64,
    max_lon: f64,
    max_lat: f64,
) -> String {
    let trimmed = base_url.trim();
    let sep = if trimmed.contains('?') {
        if trimmed.ends_with('?') || trimmed.ends_with('&') {
            ""
        } else {
            "&"
        }
    } else {
        "?"
    };
    format!(
        "{trimmed}{sep}SERVICE=WMS&VERSION=1.1.1&REQUEST=GetMap&LAYERS={}&STYLES=&SRS=EPSG:4326&BBOX={min_lon:.7},{min_lat:.7},{max_lon:.7},{max_lat:.7}&WIDTH={TILE_PX}&HEIGHT={TILE_PX}&FORMAT={format}",
        url_encode_param(layers.trim())
    )
}

fn url_encode_param(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b',' | b':' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

// =========================================================================
// Offline GeoJSON Vector & Tile Store (`world.geo.json`, `europe.geo.json`, `countries.geojson`)
// =========================================================================

#[derive(Clone)]
pub struct GeoFeature {
    pub name: String,
    pub min_lat: f32,
    pub max_lat: f32,
    pub min_lon: f32,
    pub max_lon: f32,
    pub label_lat: f32,
    pub label_lon: f32,
    pub approx_span_deg: f32,
    /// Rings for all polygons in this feature (`(lon, lat)` pairs; even-odd fill).
    pub rings: Vec<Vec<(f32, f32)>>,
}

#[derive(Default)]
pub struct GeoDataset {
    pub coarse_world: Vec<GeoFeature>,
    pub detailed: Vec<GeoFeature>,
    pub loaded_summary: String,
    pub revision: u64,
}

impl GeoDataset {
    pub fn features_for_scale(&self, meters_per_pixel: f64) -> &[GeoFeature] {
        if meters_per_pixel > 2_200.0 && !self.coarse_world.is_empty() {
            &self.coarse_world
        } else if !self.detailed.is_empty() {
            &self.detailed
        } else {
            &self.coarse_world
        }
    }
}

enum TileJob {
    Wms {
        key: TileKey,
        url: String,
    },
    OfflineRaster {
        key: TileKey,
    },
}

struct TileResult {
    key: TileKey,
    rgba: Result<Vec<u8>, String>,
}

pub struct MapTileEngine {
    geo: Arc<RwLock<GeoDataset>>,
    egui_ctx: Arc<Mutex<Option<egui::Context>>>,
    job_tx: SyncSender<TileJob>,
    res_rx: Receiver<TileResult>,
    in_flight: HashSet<TileKey>,
    failed_until: HashMap<TileKey, Instant>,
    textures: HashMap<TileKey, TextureHandle>,
    lru_order: VecDeque<TileKey>,
    pub last_wms_error: Option<String>,
    pub wms_tiles_loaded: u64,
}

impl MapTileEngine {
    pub fn new() -> Self {
        let geo = Arc::new(RwLock::new(GeoDataset {
            coarse_world: Vec::new(),
            detailed: Vec::new(),
            loaded_summary: "Loading offline GeoJSON...".to_string(),
            revision: 0,
        }));
        let egui_ctx: Arc<Mutex<Option<egui::Context>>> = Arc::new(Mutex::new(None));

        // Spawn background offline GeoJSON loader (`world.geo.json` -> `europe.geo.json` / `countries.geojson`)
        {
            let geo_bg = Arc::clone(&geo);
            let ctx_bg = Arc::clone(&egui_ctx);
            std::thread::Builder::new()
                .name("goat-crust-geojson-loader".into())
                .spawn(move || {
                    load_offline_geojson_files(&geo_bg, &ctx_bg);
                })
                .ok();
        }

        let (job_tx, job_rx) = mpsc::sync_channel::<TileJob>(192);
        let (res_tx, res_rx) = mpsc::channel::<TileResult>();
        let shared_rx = Arc::new(Mutex::new(job_rx));

        // 4 background tile workers (pure-Rust `ureq`/`rustls` for WMS + scanline rasterizer for Offline GeoJSON)
        for idx in 0..4 {
            let rx_cl = Arc::clone(&shared_rx);
            let tx_cl = res_tx.clone();
            let geo_cl = Arc::clone(&geo);
            let ctx_cl = Arc::clone(&egui_ctx);
            std::thread::Builder::new()
                .name(format!("goat-crust-map-tile-{idx}"))
                .spawn(move || {
                    let agent = ureq::AgentBuilder::new()
                        .timeout_connect(Duration::from_secs(5))
                        .timeout_read(Duration::from_secs(8))
                        .user_agent("GOAT-Crust-FMV-Viewer/0.1")
                        .build();
                    loop {
                        let job = {
                            let Ok(lock) = rx_cl.lock() else { break };
                            match lock.recv() {
                                Ok(j) => j,
                                Err(_) => break,
                            }
                        };
                        let res = match job {
                            TileJob::Wms { key, url } => {
                                let decoded = fetch_and_decode_wms_tile(&agent, &url);
                                TileResult { key, rgba: decoded }
                            }
                            TileJob::OfflineRaster { key } => {
                                let rgba = rasterize_offline_geojson_tile(&geo_cl, &key);
                                TileResult {
                                    key,
                                    rgba: Ok(rgba),
                                }
                            }
                        };
                        let _ = tx_cl.send(res);
                        if let Some(ref c) = *ctx_cl.lock().unwrap() {
                            c.request_repaint();
                        }
                    }
                })
                .ok();
        }

        Self {
            geo,
            egui_ctx,
            job_tx,
            res_rx,
            in_flight: HashSet::new(),
            failed_until: HashMap::new(),
            textures: HashMap::new(),
            lru_order: VecDeque::with_capacity(MAX_CACHED_TEXTURES + 8),
            last_wms_error: None,
            wms_tiles_loaded: 0,
        }
    }

    pub fn bind_context_and_poll(&mut self, ctx: &egui::Context) {
        {
            let mut slot = self.egui_ctx.lock().unwrap();
            if slot.is_none() {
                *slot = Some(ctx.clone());
            }
        }
        while let Ok(res) = self.res_rx.try_recv() {
            self.in_flight.remove(&res.key);
            match res.rgba {
                Ok(rgba) if rgba.len() == TILE_PX * TILE_PX * 4 => {
                    let is_wms = !res.key.layer_id.starts_with("offline:");
                    if is_wms {
                        self.wms_tiles_loaded += 1;
                        self.last_wms_error = None;
                    }
                    let cimg = ColorImage::from_rgba_unmultiplied([TILE_PX, TILE_PX], &rgba);
                    let tex_name = format!(
                        "map_tile_{}_{}_{}_{}",
                        res.key.layer_id, res.key.z, res.key.x, res.key.y
                    );
                    let handle = ctx.load_texture(tex_name, cimg, TextureOptions::LINEAR);
                    self.insert_lru(res.key, handle);
                }
                Ok(_) => {}
                Err(err) => {
                    self.failed_until.insert(
                        res.key,
                        Instant::now() + Duration::from_secs(FAILED_TILE_RETRY_SECS),
                    );
                    self.last_wms_error = Some(err);
                }
            }
        }
    }

    fn insert_lru(&mut self, key: TileKey, tex: TextureHandle) {
        if !self.textures.contains_key(&key) {
            while self.lru_order.len() >= MAX_CACHED_TEXTURES {
                if let Some(oldest) = self.lru_order.pop_front() {
                    self.textures.remove(&oldest);
                }
            }
            self.lru_order.push_back(key.clone());
        }
        self.textures.insert(key, tex);
    }

    pub fn clear_offline_raster_cache(&mut self) {
        self.textures
            .retain(|k, _| !k.layer_id.starts_with("offline:"));
        self.lru_order
            .retain(|k| !k.layer_id.starts_with("offline:"));
    }

    /// Requests a WMS or Offline tile if not cached, returning either the exact `TextureHandle`
    /// with full UV `(0,0)-(1,1)` or a cached ancestor tile with its UV sub-quadrant so zooming never flashes!
    pub fn get_or_request_tile(
        &mut self,
        key: &TileKey,
        wms_url_builder: Option<&dyn Fn(f64, f64, f64, f64) -> String>,
    ) -> Option<(egui::TextureId, egui::Rect)> {
        if let Some(tex) = self.textures.get(key) {
            return Some((
                tex.id(),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(1.0, 1.0)),
            ));
        }

        // Schedule fetch if not in-flight or cooling down from error
        let now = Instant::now();
        let cooling_down = self.failed_until.get(key).is_some_and(|&until| now < until);
        if !cooling_down && !self.in_flight.contains(key) {
            let job = if let Some(build_url) = wms_url_builder {
                let (min_lon, min_lat, max_lon, max_lat) = epsg4326_tile_bbox(key.z, key.x, key.y);
                TileJob::Wms {
                    key: key.clone(),
                    url: build_url(min_lon, min_lat, max_lon, max_lat),
                }
            } else {
                TileJob::OfflineRaster { key: key.clone() }
            };
            if self.job_tx.try_send(job).is_ok() {
                self.in_flight.insert(key.clone());
            }
        }

        // Look up cached parent tile (up to 3 levels above) and compute exact UV sub-rect
        for up in 1..=3u32 {
            if key.z < up {
                break;
            }
            let pz = key.z - up;
            let div = 1i32 << up;
            let px = key.x.div_euclid(div);
            let py = key.y.div_euclid(div);
            let pkey = TileKey {
                layer_id: key.layer_id.clone(),
                z: pz,
                x: px,
                y: py,
            };
            if let Some(ptex) = self.textures.get(&pkey) {
                let sub_x = key.x.rem_euclid(div) as f32;
                let sub_y = key.y.rem_euclid(div) as f32;
                let step = 1.0 / (div as f32);
                let u0 = sub_x * step;
                let u1 = u0 + step;
                // Note: `y` increases South->North (`-90`..`+90`), whereas image row `v=0` is North (`max_lat`)!
                let v1 = 1.0 - sub_y * step;
                let v0 = v1 - step;
                return Some((
                    ptex.id(),
                    egui::Rect::from_min_max(egui::Pos2::new(u0, v0), egui::Pos2::new(u1, v1)),
                ));
            }
        }
        None
    }

    pub fn geo_dataset(&self) -> Arc<RwLock<GeoDataset>> {
        Arc::clone(&self.geo)
    }
}

fn fetch_and_decode_wms_tile(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
    let resp = agent
        .get(url)
        .set("Accept", "image/png,image/jpeg,*/*")
        .call()
        .map_err(|e| format!("WMS offline/error: {e}"))?;

    let mut bytes = Vec::with_capacity(64 * 1024);
    use std::io::Read;
    resp.into_reader()
        .take(4 * 1024 * 1024)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("WMS read failed: {e}"))?;

    let dyn_img = image::load_from_memory(&bytes)
        .map_err(|e| format!("WMS response was not a valid PNG/JPEG image: {e}"))?;
    let resized = if dyn_img.width() != TILE_PX as u32 || dyn_img.height() != TILE_PX as u32 {
        dyn_img.resize_exact(
            TILE_PX as u32,
            TILE_PX as u32,
            image::imageops::FilterType::Triangle,
        )
    } else {
        dyn_img
    };
    Ok(resized.into_rgba8().into_raw())
}

fn load_offline_geojson_files(
    geo_slot: &Arc<RwLock<GeoDataset>>,
    egui_ctx: &Arc<Mutex<Option<egui::Context>>>,
) {
    let mut loaded_names = Vec::new();

    if let Some(world_path) = find_existing_asset_path("data/maps/world.geo.json") {
        if let Ok(features) = parse_geojson_file(&world_path) {
            if let Ok(mut w) = geo_slot.write() {
                w.coarse_world = features;
                w.loaded_summary = "Offline: world.geo.json".to_string();
                w.revision += 1;
            }
            loaded_names.push("world");
            if let Some(ref c) = *egui_ctx.lock().unwrap() {
                c.request_repaint();
            }
        }
    }

    // Prefer 10m global `countries.geojson`, falling back to `europe.geo.json`
    if let Some(countries_path) = find_existing_asset_path("data/maps/countries.geojson") {
        if let Ok(features) = parse_geojson_file(&countries_path) {
            loaded_names.push("countries(10m)");
            if let Ok(mut w) = geo_slot.write() {
                w.detailed = features;
                w.loaded_summary = format!("Offline GeoJSON ({})", loaded_names.join("+"));
                w.revision += 1;
            }
            if let Some(ref c) = *egui_ctx.lock().unwrap() {
                c.request_repaint();
            }
            return;
        }
    }

    if let Some(eu_path) = find_existing_asset_path("data/maps/europe.geo.json") {
        if let Ok(features) = parse_geojson_file(&eu_path) {
            loaded_names.push("europe");
            if let Ok(mut w) = geo_slot.write() {
                w.detailed = features;
                w.loaded_summary = format!("Offline GeoJSON ({})", loaded_names.join("+"));
                w.revision += 1;
            }
            if let Some(ref c) = *egui_ctx.lock().unwrap() {
                c.request_repaint();
            }
        }
    }
}

fn parse_geojson_file(path: &std::path::Path) -> Result<Vec<GeoFeature>, String> {
    let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let root: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let Some(features_arr) = root.get("features").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };

    let mut out = Vec::with_capacity(features_arr.len());
    for feat in features_arr {
        let props = feat.get("properties");
        let name = props
            .and_then(|p| {
                p.get("name")
                    .or_else(|| p.get("NAME_ENGL"))
                    .or_else(|| p.get("admin"))
                    .or_else(|| p.get("sovereignt"))
            })
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();

        let Some(geom) = feat.get("geometry") else {
            continue;
        };
        let Some(gtype) = geom.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(coords) = geom.get("coordinates") else {
            continue;
        };

        let mut rings: Vec<Vec<(f32, f32)>> = Vec::new();
        match gtype {
            "Polygon" => {
                if let Some(poly_rings) = coords.as_array() {
                    collect_polygon_rings(poly_rings, &mut rings);
                }
            }
            "MultiPolygon" => {
                if let Some(polys) = coords.as_array() {
                    for poly in polys {
                        if let Some(poly_rings) = poly.as_array() {
                            collect_polygon_rings(poly_rings, &mut rings);
                        }
                    }
                }
            }
            _ => {}
        }
        if rings.is_empty() {
            continue;
        }

        let mut min_lat = 90.0f32;
        let mut max_lat = -90.0f32;
        let mut min_lon = 180.0f32;
        let mut max_lon = -180.0f32;

        let mut best_ring_span = -1.0f32;
        let mut label_lat = 0.0f32;
        let mut label_lon = 0.0f32;

        for ring in &rings {
            let mut r_min_la = 90.0f32;
            let mut r_max_la = -90.0f32;
            let mut r_min_lo = 180.0f32;
            let mut r_max_lo = -180.0f32;
            for &(lo, la) in ring {
                min_lat = min_lat.min(la);
                max_lat = max_lat.max(la);
                min_lon = min_lon.min(lo);
                max_lon = max_lon.max(lo);
                r_min_la = r_min_la.min(la);
                r_max_la = r_max_la.max(la);
                r_min_lo = r_min_lo.min(lo);
                r_max_lo = r_max_lo.max(lo);
            }
            let r_span = (r_max_la - r_min_la) * (r_max_lo - r_min_lo);
            if r_span > best_ring_span {
                best_ring_span = r_span;
                label_lat = 0.5 * (r_min_la + r_max_la);
                label_lon = 0.5 * (r_min_lo + r_max_lo);
            }
        }

        let approx_span_deg = (max_lat - min_lat).hypot(max_lon - min_lon);
        out.push(GeoFeature {
            name,
            min_lat,
            max_lat,
            min_lon,
            max_lon,
            label_lat,
            label_lon,
            approx_span_deg,
            rings,
        });
    }
    Ok(out)
}

fn collect_polygon_rings(poly_rings: &[Value], out: &mut Vec<Vec<(f32, f32)>>) {
    for r_val in poly_rings {
        let Some(pts) = r_val.as_array() else {
            continue;
        };
        if pts.len() < 3 {
            continue;
        }
        let mut ring = Vec::with_capacity(pts.len());
        for pt in pts {
            if let Some(arr) = pt.as_array() {
                if arr.len() >= 2 {
                    if let (Some(lon), Some(lat)) = (arr[0].as_f64(), arr[1].as_f64()) {
                        ring.push((lon as f32, lat as f32));
                    }
                }
            }
        }
        if ring.len() >= 3 {
            out.push(ring);
        }
    }
}

/// Even-odd scanline rasterizer that renders concave country polygons, islands, and lake holes
/// from `OfflineGeoJson` onto a `256x256` `EPSG:4326` RGBA tile.
fn rasterize_offline_geojson_tile(geo: &Arc<RwLock<GeoDataset>>, key: &TileKey) -> Vec<u8> {
    let (min_lon, min_lat, max_lon, max_lat) = epsg4326_tile_bbox(key.z, key.x, key.y);
    let ocean = [10u8, 19u8, 30u8, 255u8];
    let land = [24u8, 37u8, 54u8, 255u8];

    let mut rgba = vec![0u8; TILE_PX * TILE_PX * 4];
    for px in rgba.chunks_exact_mut(4) {
        px.copy_from_slice(&ocean);
    }

    let Ok(guard) = geo.read() else {
        return rgba;
    };
    let features = if key.z <= 4 && !guard.coarse_world.is_empty() {
        &guard.coarse_world
    } else if !guard.detailed.is_empty() {
        &guard.detailed
    } else {
        &guard.coarse_world
    };
    if features.is_empty() {
        return rgba;
    }

    let min_la_f = min_lat as f32;
    let max_la_f = max_lat as f32;
    let min_lo_f = min_lon as f32;
    let max_lo_f = max_lon as f32;

    let candidate_feats: Vec<&GeoFeature> = features
        .iter()
        .filter(|f| {
            f.max_lat >= min_la_f
                && f.min_lat <= max_la_f
                && f.max_lon >= min_lo_f
                && f.min_lon <= max_lo_f
        })
        .collect();
    if candidate_feats.is_empty() {
        return rgba;
    }

    let d_lat = max_lat - min_lat;
    let d_lon = max_lon - min_lon;
    let mut x_hits: Vec<f32> = Vec::with_capacity(64);

    for row in 0..TILE_PX {
        let lat = (max_lat - ((row as f64 + 0.5) / (TILE_PX as f64)) * d_lat) as f32;
        for feat in &candidate_feats {
            if lat < feat.min_lat || lat > feat.max_lat {
                continue;
            }
            x_hits.clear();
            for ring in &feat.rings {
                let n = ring.len();
                let mut j = n - 1;
                for i in 0..n {
                    let (x0, y0) = ring[j];
                    let (x1, y1) = ring[i];
                    if (y0 > lat) != (y1 > lat) {
                        let lon_hit = x0 + (lat - y0) * (x1 - x0) / (y1 - y0);
                        x_hits.push(lon_hit);
                    }
                    j = i;
                }
            }
            if x_hits.len() < 2 {
                continue;
            }
            x_hits.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in x_hits.chunks_exact(2) {
                let c0 = (((pair[0] as f64 - min_lon) / d_lon) * (TILE_PX as f64)).floor() as isize;
                let c1 = (((pair[1] as f64 - min_lon) / d_lon) * (TILE_PX as f64)).ceil() as isize;
                let start = c0.max(0) as usize;
                let end = c1.clamp(0, TILE_PX as isize) as usize;
                for col in start..end {
                    let idx = (row * TILE_PX + col) * 4;
                    rgba[idx..idx + 4].copy_from_slice(&land);
                }
            }
        }
    }
    rgba
}
