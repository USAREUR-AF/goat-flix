//! Interactive 2D WGS-84 Tactical UAS Presentation & Sensor Footprint Map widget (`egui::Painter`)
//! with OGC WMS 1.1.1 (`EPSG:4326`) online base maps, offline GeoJSON (`data/maps/*.geojson`)
//! base maps & national borders, smooth mouse drag panning, cursor-anchored zoom, and `Center on Source`.

use crate::ui::map_layers::{
    build_wms_111_getmap_url, epsg4326_grid, epsg4326_tile_bbox, GeoDataset, MapBaseSource,
    MapTileEngine, TileKey,
};
use crate::ui::theme::{
    dark_text_edit, titled_section_frame, ACCENT_AMBER, ACCENT_CYAN, ACCENT_GREEN, BTN_BLUE_BG,
    FG_MUTED, FG_TEXT,
};
use eframe::egui::{
    self, Align2, Color32, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, Ui, Vec2,
};
use goat_crust_sdk::stanag4609::FmvTelemetry;

const METERS_PER_DEG_LAT: f64 = 111_132.92;
const MAP_OCEAN_BG: Color32 = Color32::from_rgb(10, 19, 30);

pub struct UasMapState {
    pub center_lat: f64,
    pub center_lon: f64,
    pub meters_per_pixel: f64,
    pub auto_follow: bool,
    pub pending_auto_fit: bool,
    pub show_borders: bool,
    pub base_source: MapBaseSource,
    pub custom_wms_url: String,
    pub custom_wms_layers: String,
    tile_engine: MapTileEngine,
    last_seen_geo_rev: u64,
}

impl Default for UasMapState {
    fn default() -> Self {
        Self {
            center_lat: 54.2500, // Baltic / Suwalki default initial view before stream arrives
            center_lon: 22.8500,
            meters_per_pixel: 1_800.0,
            auto_follow: true,
            pending_auto_fit: true,
            show_borders: true,
            base_source: MapBaseSource::WmsOsm,
            custom_wms_url: "https://ows.terrestris.de/osm/service".to_string(),
            custom_wms_layers: "OSM-WMS".to_string(),
            tile_engine: MapTileEngine::new(),
            last_seen_geo_rev: 0,
        }
    }
}

impl UasMapState {
    pub fn request_auto_fit(&mut self) {
        self.pending_auto_fit = true;
    }

    fn lat_lon_to_screen(&self, lat: f64, lon: f64, center_px: Pos2) -> Pos2 {
        let m_per_lon = (METERS_PER_DEG_LAT * self.center_lat.to_radians().cos()).max(1_000.0);
        let east_m = (lon - self.center_lon) * m_per_lon;
        let north_m = (lat - self.center_lat) * METERS_PER_DEG_LAT;
        Pos2::new(
            center_px.x + (east_m / self.meters_per_pixel) as f32,
            center_px.y - (north_m / self.meters_per_pixel) as f32,
        )
    }

    fn screen_to_lat_lon(&self, pt: Pos2, center_px: Pos2) -> (f64, f64) {
        let m_per_lon = (METERS_PER_DEG_LAT * self.center_lat.to_radians().cos()).max(1_000.0);
        let lon = self.center_lon + ((pt.x - center_px.x) as f64 * self.meters_per_pixel) / m_per_lon;
        let lat = self.center_lat
            - ((pt.y - center_px.y) as f64 * self.meters_per_pixel) / METERS_PER_DEG_LAT;
        (lat.clamp(-85.0, 85.0), wrap_lon(lon))
    }

    /// Centers the map and fits the zoom scale around all active source geometry
    /// (UAS ownship, stare center, 4 footprint corners, and VMTI targets).
    /// Returns `true` iff valid coordinates and viewport dimensions were available.
    pub fn center_on_source(&mut self, tel: &FmvTelemetry, rect: Rect) -> bool {
        if rect.width() < 64.0 || rect.height() < 64.0 {
            return false;
        }
        let mut pts: Vec<(f64, f64)> = Vec::with_capacity(8);
        if tel.has_valid_ownship_position() {
            pts.push((tel.sensor_lat, tel.sensor_lon));
        }
        if tel.has_valid_frame_center() {
            pts.push((tel.center_lat, tel.center_lon));
        }
        if tel.has_valid_footprint_corners() {
            if let (Some(la), Some(lo)) = (tel.corner_lats, tel.corner_lons) {
                for i in 0..4 {
                    if la[i].is_finite() && lo[i].is_finite() {
                        pts.push((la[i], lo[i]));
                    }
                }
            }
        }
        for vt in &tel.vmti_targets {
            if vt.lat.is_finite() && vt.lon.is_finite() {
                pts.push((vt.lat, vt.lon));
            }
        }
        if pts.is_empty() {
            return false;
        }

        let mut min_lat = 90.0f64;
        let mut max_lat = -90.0f64;
        let mut min_lon = 180.0f64;
        let mut max_lon = -180.0f64;
        for &(la, lo) in &pts {
            min_lat = min_lat.min(la);
            max_lat = max_lat.max(la);
            min_lon = min_lon.min(lo);
            max_lon = max_lon.max(lo);
        }
        self.center_lat = (0.5 * (min_lat + max_lat)).clamp(-85.0, 85.0);
        self.center_lon = wrap_lon(0.5 * (min_lon + max_lon));
        let span_n = ((max_lat - min_lat) * METERS_PER_DEG_LAT).max(350.0);
        let span_e =
            ((max_lon - min_lon) * METERS_PER_DEG_LAT * self.center_lat.to_radians().cos())
                .max(350.0);
        let usable_h = ((rect.height() as f64) * 0.58).max(100.0);
        let usable_w = ((rect.width() as f64) * 0.58).max(100.0);
        self.meters_per_pixel = (span_n / usable_h)
            .max(span_e / usable_w)
            .clamp(0.5, 25_000.0);
        true
    }

    pub fn draw(&mut self, ui: &mut Ui, tel: Option<&FmvTelemetry>, trail: &[(f64, f64)]) {
        self.tile_engine.bind_context_and_poll(ui.ctx());

        titled_section_frame(
            ui,
            "Panel 2: UAS Presentation & Sensor Footprint Map",
            MAP_OCEAN_BG,
            4,
            |ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                let mut center_clicked = false;

                // Top Map Controls Row (strictly single-row horizontal — never vertically centered in panel!)
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.colored_label(FG_TEXT, RichText::new("Base:").size(11.0));
                    egui::ComboBox::from_id_salt("rx_map_base_combo")
                        .width(168.0)
                        .selected_text(self.base_source.label())
                        .show_ui(ui, |ui| {
                            for src in MapBaseSource::ALL {
                                ui.selectable_value(&mut self.base_source, src, src.label());
                            }
                        });

                    ui.checkbox(&mut self.show_borders, "Borders");
                    ui.checkbox(&mut self.auto_follow, "Auto-Follow");

                    if ui
                        .add_sized(
                            [116.0, 22.0],
                            egui::Button::new(
                                RichText::new("Center on Source")
                                    .color(Color32::WHITE)
                                    .size(11.0)
                                    .strong(),
                            )
                            .fill(BTN_BLUE_BG)
                            .stroke(Stroke::new(1.0, ACCENT_CYAN)),
                        )
                        .on_hover_text(
                            "Center and zoom the map to fit the UAS and its ground sensor footprint",
                        )
                        .clicked()
                    {
                        center_clicked = true;
                    }
                });

                // Optional Row 2 for Custom OGC WMS Server URL + Layer
                if self.base_source == MapBaseSource::WmsCustom {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.colored_label(FG_MUTED, RichText::new("WMS URL:").size(11.0));
                        let w_url = (ui.available_width() - 190.0).max(90.0);
                        dark_text_edit(ui, &mut self.custom_wms_url, w_url);
                        ui.colored_label(FG_MUTED, RichText::new("Layers:").size(11.0));
                        let w_lyr = ui.available_width().max(60.0);
                        dark_text_edit(ui, &mut self.custom_wms_layers, w_lyr);
                    });
                }

                let avail = Vec2::new(
                    ui.available_width().max(80.0),
                    (ui.available_height() - 2.0).max(80.0),
                );
                let (response, painter) = ui.allocate_painter(avail, Sense::click_and_drag());
                let rect = response.rect;
                let center_px = rect.center();

                painter.rect_filled(rect, 0.0, MAP_OCEAN_BG);

                // Panning: left, middle, or right mouse drag pans smoothly and disables Auto-Follow
                let drag_delta = if response.dragged() {
                    response.drag_delta()
                } else if response.hovered()
                    && ui.input(|i| i.pointer.secondary_down() || i.pointer.middle_down())
                {
                    ui.input(|i| i.pointer.delta())
                } else {
                    Vec2::ZERO
                };
                if drag_delta.length_sq() > 0.0 {
                    let m_per_lon =
                        (METERS_PER_DEG_LAT * self.center_lat.to_radians().cos()).max(1_000.0);
                    self.center_lon = wrap_lon(
                        self.center_lon
                            - ((drag_delta.x as f64) * self.meters_per_pixel) / m_per_lon,
                    );
                    self.center_lat = (self.center_lat
                        + ((drag_delta.y as f64) * self.meters_per_pixel) / METERS_PER_DEG_LAT)
                        .clamp(-85.0, 85.0);
                    self.auto_follow = false;
                }

                // Cursor-anchored mouse wheel zoom
                if response.hovered() {
                    let scroll_y = ui.input(|i| i.smooth_scroll_delta.y);
                    if scroll_y.abs() > 0.1 {
                        let cursor_pos = ui
                            .input(|i| i.pointer.hover_pos())
                            .unwrap_or(center_px);
                        let (anchor_lat, anchor_lon) =
                            self.screen_to_lat_lon(cursor_pos, center_px);
                        let factor = if scroll_y < 0.0 { 1.18 } else { 1.0 / 1.18 };
                        self.meters_per_pixel =
                            (self.meters_per_pixel * factor).clamp(0.25, 25_000.0);

                        // Keep geographic point under cursor fixed after zoom change
                        let m_per_lon =
                            (METERS_PER_DEG_LAT * self.center_lat.to_radians().cos()).max(1_000.0);
                        self.center_lon = wrap_lon(
                            anchor_lon
                                - ((cursor_pos.x - center_px.x) as f64 * self.meters_per_pixel)
                                    / m_per_lon,
                        );
                        self.center_lat = (anchor_lat
                            + ((cursor_pos.y - center_px.y) as f64 * self.meters_per_pixel)
                                / METERS_PER_DEG_LAT)
                            .clamp(-85.0, 85.0);
                    }
                }

                // Center on Source button or initial auto-fit / auto-follow
                if center_clicked {
                    if let Some(t) = tel {
                        if !self.center_on_source(t, rect) {
                            self.pending_auto_fit = true;
                        }
                    } else {
                        self.pending_auto_fit = true;
                    }
                } else if let Some(t) = tel {
                    if self.pending_auto_fit {
                        if self.center_on_source(t, rect) {
                            self.pending_auto_fit = false;
                        }
                    } else if self.auto_follow
                        && t.has_valid_ownship_position()
                        && t.has_valid_frame_center()
                    {
                        self.center_lat = 0.5 * (t.sensor_lat + t.center_lat);
                        self.center_lon = 0.5 * (t.sensor_lon + t.center_lon);
                    } else if self.auto_follow && t.has_valid_ownship_position() {
                        self.center_lat = t.sensor_lat;
                        self.center_lon = t.sensor_lon;
                    }
                }

                let clip = painter.with_clip_rect(rect);

                // 1. Base Map Layer (Online OGC WMS 1.1.1 Tiles + Offline GeoJSON Fallback / Mode)
                let any_wms_drawn = self.draw_base_tiles(&clip, rect, center_px);

                // 2. Offline GeoJSON National Borders & Country Names
                let geo_arc = self.tile_engine.geo_dataset();
                let geo_summary = if let Ok(guard) = geo_arc.read() {
                    if guard.revision != self.last_seen_geo_rev {
                        self.last_seen_geo_rev = guard.revision;
                        self.tile_engine.clear_offline_raster_cache();
                    }
                    if self.show_borders
                        || self.base_source == MapBaseSource::OfflineGeoJson
                        || !any_wms_drawn
                    {
                        self.draw_geojson_borders_and_labels(&clip, rect, center_px, &guard);
                    }
                    guard.loaded_summary.clone()
                } else {
                    String::new()
                };

                // 3. Subtle Tactical Lat/Lon Graticule Grid
                self.draw_graticule(&clip, rect, center_px, any_wms_drawn);

                // 4. Tactical UAS + Sensor Footprint + VMTI Overlay
                if let Some(t) = tel {
                    self.draw_tactical_uas_overlay(&clip, center_px, t, trail);
                }

                // 5. Scale Bar, Coordinates & Map Source Status Footer
                self.draw_footer(&clip, rect, &geo_summary, any_wms_drawn);
            },
        );
    }

    fn choose_tile_zoom(&self) -> u32 {
        let desired_deg = (256.0 * self.meters_per_pixel) / METERS_PER_DEG_LAT;
        if desired_deg <= 0.0 {
            return 16;
        }
        (180.0 / desired_deg).log2().round().clamp(1.0, 17.0) as u32
    }

    fn draw_base_tiles(&mut self, painter: &egui::Painter, rect: Rect, center_px: Pos2) -> bool {
        let z = self.choose_tile_zoom();
        let (num_x, num_y, deg_step) = epsg4326_grid(z);

        let (top_lat, left_lon) = self.screen_to_lat_lon(rect.left_top(), center_px);
        let (bot_lat, right_lon) = self.screen_to_lat_lon(rect.right_bottom(), center_px);
        let min_lat = bot_lat.min(top_lat).clamp(-89.999, 89.999);
        let max_lat = bot_lat.max(top_lat).clamp(-89.999, 89.999);
        let min_lon = left_lon.min(right_lon).clamp(-179.999, 179.999);
        let max_lon = left_lon.max(right_lon).clamp(-179.999, 179.999);

        let x0 = (((min_lon + 180.0) / deg_step).floor() as i32).clamp(0, num_x - 1);
        let x1 = (((max_lon + 180.0) / deg_step).floor() as i32).clamp(0, num_x - 1);
        let y0 = (((min_lat + 90.0) / deg_step).floor() as i32).clamp(0, num_y - 1);
        let y1 = (((max_lat + 90.0) / deg_step).floor() as i32).clamp(0, num_y - 1);

        let geo_rev = self
            .tile_engine
            .geo_dataset()
            .read()
            .map(|g| g.revision)
            .unwrap_or(0);

        // Always allow offline GeoJSON tiles underneath when in Offline mode or while WMS hasn't loaded
        let use_wms = self.base_source.is_wms();
        let (wms_layer_id, wms_url, wms_layers, wms_fmt) = match self.base_source {
            MapBaseSource::OfflineGeoJson => (String::new(), String::new(), String::new(), ""),
            MapBaseSource::WmsCustom => {
                let u = self.custom_wms_url.trim().to_string();
                let l = self.custom_wms_layers.trim().to_string();
                (format!("custom:{u}|{l}"), u, l, "image/png")
            }
            preset => {
                let (u, l, f) = preset.preset_wms_params().unwrap();
                (format!("wms:{l}@{u}"), u.to_string(), l.to_string(), f)
            }
        };

        let mut drew_wms = false;
        let tint = if matches!(self.base_source, MapBaseSource::WmsOsm | MapBaseSource::WmsTopo | MapBaseSource::WmsEoxOsm) {
            // Slight tactical contrast dim so green/cyan/amber symbology pops cleanly on daylight maps
            Color32::from_rgb(218, 226, 236)
        } else {
            Color32::WHITE
        };

        for ty in y0..=y1 {
            for tx in x0..=x1 {
                let (t_min_lon, t_min_lat, t_max_lon, t_max_lat) = epsg4326_tile_bbox(z, tx, ty);
                let p_tl = self.lat_lon_to_screen(t_max_lat, t_min_lon, center_px);
                let p_br = self.lat_lon_to_screen(t_min_lat, t_max_lon, center_px);
                // Expand by 0.5px to prevent subpixel seams between adjacent tiles
                let tile_rect = Rect::from_min_max(
                    Pos2::new(p_tl.x.floor(), p_tl.y.floor()),
                    Pos2::new(p_br.x.ceil(), p_br.y.ceil()),
                );
                if !rect.intersects(tile_rect) {
                    continue;
                }

                if use_wms && !wms_url.is_empty() && !wms_layers.is_empty() {
                    let key = TileKey {
                        layer_id: wms_layer_id.clone(),
                        z,
                        x: tx,
                        y: ty,
                    };
                    let builder = |lo0: f64, la0: f64, lo1: f64, la1: f64| {
                        build_wms_111_getmap_url(&wms_url, &wms_layers, wms_fmt, lo0, la0, lo1, la1)
                    };
                    if let Some((tex_id, uv_rect)) =
                        self.tile_engine.get_or_request_tile(&key, Some(&builder))
                    {
                        painter.image(tex_id, tile_rect, uv_rect, tint);
                        drew_wms = true;
                        continue;
                    }
                }

                // Offline GeoJSON scanline-filled land/water tile (primary in Offline mode, automatic fallback when offline!)
                let off_z = z.min(12);
                let shift = z - off_z;
                let off_key = TileKey {
                    layer_id: format!("offline:r{geo_rev}"),
                    z: off_z,
                    x: tx >> shift,
                    y: ty >> shift,
                };
                let (o_min_lon, o_min_lat, o_max_lon, o_max_lat) =
                    epsg4326_tile_bbox(off_z, off_key.x, off_key.y);
                let o_tl = self.lat_lon_to_screen(o_max_lat, o_min_lon, center_px);
                let o_br = self.lat_lon_to_screen(o_min_lat, o_max_lon, center_px);
                let off_rect = Rect::from_min_max(
                    Pos2::new(o_tl.x.floor(), o_tl.y.floor()),
                    Pos2::new(o_br.x.ceil(), o_br.y.ceil()),
                );
                if let Some((tex_id, uv_rect)) =
                    self.tile_engine.get_or_request_tile(&off_key, None)
                {
                    painter.image(tex_id, off_rect, uv_rect, Color32::WHITE);
                }
            }
        }
        drew_wms
    }

    fn draw_geojson_borders_and_labels(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        center_px: Pos2,
        geo: &GeoDataset,
    ) {
        let features = geo.features_for_scale(self.meters_per_pixel);
        if features.is_empty() {
            return;
        }

        let (top_lat, left_lon) = self.screen_to_lat_lon(rect.left_top(), center_px);
        let (bot_lat, right_lon) = self.screen_to_lat_lon(rect.right_bottom(), center_px);
        let min_lat = bot_lat.min(top_lat) as f32;
        let max_lat = bot_lat.max(top_lat) as f32;
        let min_lon = left_lon.min(right_lon) as f32;
        let max_lon = left_lon.max(right_lon) as f32;

        let border_stroke = if self.base_source == MapBaseSource::OfflineGeoJson {
            Stroke::new(1.3, Color32::from_rgb(86, 118, 152))
        } else {
            Stroke::new(1.4, Color32::from_rgba_unmultiplied(56, 189, 248, 165))
        };

        let mut placed_labels: Vec<Rect> = Vec::with_capacity(32);

        for feat in features {
            if feat.max_lat < min_lat
                || feat.min_lat > max_lat
                || feat.max_lon < min_lon
                || feat.min_lon > max_lon
            {
                continue;
            }

            for ring in &feat.rings {
                let mut screen_pts: Vec<Pos2> = Vec::with_capacity(ring.len().min(512));
                let mut last_pt: Option<Pos2> = None;
                for &(lon, lat) in ring {
                    let p = self.lat_lon_to_screen(lat as f64, lon as f64, center_px);
                    if let Some(prev) = last_pt {
                        if (p.x - prev.x).abs() + (p.y - prev.y).abs() < 1.5 {
                            continue;
                        }
                    }
                    screen_pts.push(p);
                    last_pt = Some(p);
                }
                if screen_pts.len() >= 2 {
                    painter.add(Shape::line(screen_pts, border_stroke));
                }
            }

            // Country label if feature is reasonably sized on screen
            if !feat.name.is_empty() {
                let px_span =
                    ((feat.approx_span_deg as f64 * METERS_PER_DEG_LAT) / self.meters_per_pixel)
                        as f32;
                if px_span >= 55.0 {
                    let lp = self.lat_lon_to_screen(
                        feat.label_lat as f64,
                        feat.label_lon as f64,
                        center_px,
                    );
                    if rect.shrink(28.0).contains(lp) {
                        let lbl_box = Rect::from_center_size(lp, Vec2::new(76.0, 16.0));
                        if !placed_labels.iter().any(|r| r.intersects(lbl_box)) {
                            placed_labels.push(lbl_box);
                            draw_pill_text(
                                painter,
                                lp,
                                Align2::CENTER_CENTER,
                                &feat.name.to_ascii_uppercase(),
                                FontId::proportional(10.0),
                                Color32::from_rgb(203, 213, 225),
                                Color32::from_rgba_unmultiplied(10, 15, 23, 155),
                            );
                        }
                    }
                }
            }
        }
    }

    fn draw_graticule(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        center_px: Pos2,
        over_wms: bool,
    ) {
        let span_m = (rect.width() as f64) * self.meters_per_pixel;
        let step_deg = if span_m > 800_000.0 {
            5.0
        } else if span_m > 200_000.0 {
            1.0
        } else if span_m > 40_000.0 {
            0.1
        } else if span_m > 10_000.0 {
            0.02
        } else if span_m > 3_000.0 {
            0.01
        } else {
            0.005
        };

        let half_h_deg = ((rect.height() as f64) * self.meters_per_pixel) / METERS_PER_DEG_LAT;
        let min_lat = (self.center_lat - half_h_deg).max(-85.0);
        let max_lat = (self.center_lat + half_h_deg).min(85.0);

        let m_per_lon = (METERS_PER_DEG_LAT * self.center_lat.to_radians().cos()).max(1_000.0);
        let half_w_deg = ((rect.width() as f64) * self.meters_per_pixel) / m_per_lon;
        let min_lon = (self.center_lon - half_w_deg).max(-180.0);
        let max_lon = (self.center_lon + half_w_deg).min(180.0);

        let grid_stroke = if over_wms {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(15, 23, 42, 70))
        } else {
            Stroke::new(1.0, Color32::from_rgb(28, 42, 58))
        };
        let lbl_color = Color32::from_rgb(186, 200, 218);
        let lbl_bg = Color32::from_rgba_unmultiplied(10, 15, 22, 165);

        let mut lat = (min_lat / step_deg).floor() * step_deg;
        while lat <= max_lat {
            let p = self.lat_lon_to_screen(lat, self.center_lon, center_px);
            if p.y >= rect.top() + 14.0 && p.y <= rect.bottom() - 26.0 {
                painter.line_segment(
                    [Pos2::new(rect.left(), p.y), Pos2::new(rect.right(), p.y)],
                    grid_stroke,
                );
                let ns = if lat >= 0.0 { 'N' } else { 'S' };
                draw_pill_text(
                    painter,
                    Pos2::new(rect.left() + 6.0, p.y - 9.0),
                    Align2::LEFT_CENTER,
                    &format!("{:.3}{ns}", lat.abs()),
                    FontId::monospace(9.5),
                    lbl_color,
                    lbl_bg,
                );
            }
            lat += step_deg;
        }

        let mut lon = (min_lon / step_deg).floor() * step_deg;
        while lon <= max_lon {
            let p = self.lat_lon_to_screen(self.center_lat, lon, center_px);
            if p.x >= rect.left() + 20.0 && p.x <= rect.right() - 48.0 {
                painter.line_segment(
                    [
                        Pos2::new(p.x, rect.top()),
                        Pos2::new(p.x, rect.bottom() - 22.0),
                    ],
                    grid_stroke,
                );
                let ew = if lon >= 0.0 { 'E' } else { 'W' };
                draw_pill_text(
                    painter,
                    Pos2::new(p.x + 3.0, rect.bottom() - 32.0),
                    Align2::LEFT_CENTER,
                    &format!("{:.3}{ew}", lon.abs()),
                    FontId::monospace(9.5),
                    lbl_color,
                    lbl_bg,
                );
            }
            lon += step_deg;
        }
    }

    fn draw_tactical_uas_overlay(
        &self,
        clip: &egui::Painter,
        center_px: Pos2,
        t: &FmvTelemetry,
        trail: &[(f64, f64)],
    ) {
        let dark_halo = Color32::from_rgba_unmultiplied(8, 12, 18, 210);

        // 1. 4-Corner Ground Sensor Footprint Polygon
        if t.has_valid_footprint_corners() {
            let la = t.corner_lats.unwrap();
            let lo = t.corner_lons.unwrap();
            let mut pts: Vec<Pos2> = (0..4)
                .map(|i| self.lat_lon_to_screen(la[i], lo[i], center_px))
                .collect();
            clip.add(Shape::convex_polygon(
                pts.clone(),
                Color32::from_rgba_unmultiplied(56, 189, 248, 56),
                Stroke::NONE,
            ));
            pts.push(pts[0]);
            clip.add(Shape::line(pts.clone(), Stroke::new(4.0, dark_halo)));
            clip.add(Shape::line(
                pts,
                Stroke::new(2.2, Color32::from_rgba_unmultiplied(56, 189, 248, 245)),
            ));
        }

        // 2. Dashed Boresight Line & Stare Point Crosshair
        if t.has_valid_ownship_position() && t.has_valid_frame_center() {
            let p_uas = self.lat_lon_to_screen(t.sensor_lat, t.sensor_lon, center_px);
            let p_ctr = self.lat_lon_to_screen(t.center_lat, t.center_lon, center_px);
            draw_dashed_line(clip, p_uas, p_ctr, 6.0, 5.0, Stroke::new(3.4, dark_halo));
            draw_dashed_line(clip, p_uas, p_ctr, 6.0, 5.0, Stroke::new(1.8, ACCENT_AMBER));

            clip.circle_stroke(p_ctr, 5.0, Stroke::new(3.0, dark_halo));
            clip.line_segment(
                [
                    Pos2::new(p_ctr.x - 7.0, p_ctr.y),
                    Pos2::new(p_ctr.x + 7.0, p_ctr.y),
                ],
                Stroke::new(1.8, ACCENT_AMBER),
            );
            clip.line_segment(
                [
                    Pos2::new(p_ctr.x, p_ctr.y - 7.0),
                    Pos2::new(p_ctr.x, p_ctr.y + 7.0),
                ],
                Stroke::new(1.8, ACCENT_AMBER),
            );
            clip.circle_stroke(p_ctr, 4.5, Stroke::new(1.6, ACCENT_AMBER));
        }

        // 3. MISB ST 0903 VMTI Ground Targets
        for vt in &t.vmti_targets {
            let pt = self.lat_lon_to_screen(vt.lat, vt.lon, center_px);
            let diamond = vec![
                Pos2::new(pt.x, pt.y - 7.5),
                Pos2::new(pt.x + 7.5, pt.y),
                Pos2::new(pt.x, pt.y + 7.5),
                Pos2::new(pt.x - 7.5, pt.y),
            ];
            clip.add(Shape::convex_polygon(
                diamond,
                Color32::from_rgba_unmultiplied(249, 115, 22, 230),
                Stroke::new(1.4, Color32::WHITE),
            ));
            draw_pill_text(
                clip,
                Pos2::new(pt.x + 10.0, pt.y),
                Align2::LEFT_CENTER,
                &format!("VMTI-{}", vt.target_id),
                FontId::monospace(10.0),
                ACCENT_AMBER,
                dark_halo,
            );
        }

        // 4. UAS Flight Trail
        if trail.len() >= 2 {
            let pts: Vec<Pos2> = trail
                .iter()
                .map(|&(la, lo)| self.lat_lon_to_screen(la, lo, center_px))
                .collect();
            clip.add(Shape::line(
                pts.clone(),
                Stroke::new(3.6, Color32::from_rgba_unmultiplied(8, 12, 18, 165)),
            ));
            clip.add(Shape::line(
                pts,
                Stroke::new(2.0, Color32::from_rgba_unmultiplied(61, 204, 145, 215)),
            ));
        }

        // 5. Rotated UAS Aircraft Symbol + High-Contrast Datablock
        if t.has_valid_ownship_position() {
            let p_uas = self.lat_lon_to_screen(t.sensor_lat, t.sensor_lon, center_px);
            let hdg_rad = if t.heading_deg.is_finite() {
                t.heading_deg.to_radians() as f32
            } else {
                0.0
            };
            draw_uav_symbol(clip, p_uas, hdg_rad);

            let hdg_val = if t.heading_deg.is_finite() {
                t.heading_deg
            } else {
                0.0
            };
            draw_pill_text(
                clip,
                Pos2::new(p_uas.x + 16.0, p_uas.y - 7.0),
                Align2::LEFT_CENTER,
                t.display_callsign(),
                FontId::monospace(11.0),
                ACCENT_GREEN,
                dark_halo,
            );
            draw_pill_text(
                clip,
                Pos2::new(p_uas.x + 16.0, p_uas.y + 8.0),
                Align2::LEFT_CENTER,
                &format!("{:.0}m MSL  {hdg_val:.0} deg", t.effective_alt_m()),
                FontId::monospace(10.0),
                FG_TEXT,
                dark_halo,
            );
        }
    }

    fn draw_footer(
        &self,
        painter: &egui::Painter,
        rect: Rect,
        geo_summary: &str,
        any_wms_drawn: bool,
    ) {
        let foot = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 22.0), rect.max);
        painter.rect_filled(foot, 0.0, Color32::from_rgba_unmultiplied(12, 18, 26, 232));

        let raw_bar_m = 90.0 * self.meters_per_pixel;
        let nice_m = if raw_bar_m >= 500_000.0 {
            500_000.0
        } else if raw_bar_m >= 100_000.0 {
            100_000.0
        } else if raw_bar_m >= 20_000.0 {
            20_000.0
        } else if raw_bar_m >= 5_000.0 {
            5_000.0
        } else if raw_bar_m >= 1_000.0 {
            1_000.0
        } else if raw_bar_m >= 500.0 {
            500.0
        } else {
            100.0
        };
        let bar_px = ((nice_m / self.meters_per_pixel).round() as f32).clamp(24.0, 150.0);
        let bx = foot.left() + 10.0;
        let by = foot.center().y + 2.0;

        let s = Stroke::new(2.0, ACCENT_CYAN);
        painter.line_segment([Pos2::new(bx, by), Pos2::new(bx + bar_px, by)], s);
        painter.line_segment([Pos2::new(bx, by - 4.0), Pos2::new(bx, by + 2.0)], s);
        painter.line_segment(
            [
                Pos2::new(bx + bar_px, by - 4.0),
                Pos2::new(bx + bar_px, by + 2.0),
            ],
            s,
        );

        let scale_lbl = if nice_m >= 1_000.0 {
            format!("{:.0} km", nice_m / 1_000.0)
        } else {
            format!("{nice_m:.0} m")
        };
        painter.text(
            Pos2::new(bx + bar_px + 6.0, foot.center().y),
            Align2::LEFT_CENTER,
            scale_lbl,
            FontId::monospace(10.0),
            ACCENT_CYAN,
        );

        let mode_tag = if self.base_source == MapBaseSource::OfflineGeoJson {
            if geo_summary.is_empty() {
                "OFFLINE GEOJSON"
            } else {
                geo_summary
            }
        } else if any_wms_drawn {
            self.base_source.label()
        } else if self.tile_engine.last_wms_error.is_some() {
            "WMS OFFLINE -> GEOJSON FALLBACK"
        } else {
            "LOADING WMS..."
        };

        painter.text(
            Pos2::new(foot.right() - 8.0, foot.center().y),
            Align2::RIGHT_CENTER,
            format!(
                "{mode_tag}  |  CTR {:.4}, {:.4} (drag=pan, wheel=zoom)",
                self.center_lat, self.center_lon
            ),
            FontId::monospace(9.5),
            FG_MUTED,
        );
    }
}

fn wrap_lon(mut lon: f64) -> f64 {
    while lon > 180.0 {
        lon -= 360.0;
    }
    while lon < -180.0 {
        lon += 360.0;
    }
    lon
}

fn draw_pill_text(
    painter: &egui::Painter,
    anchor: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    fg: Color32,
    bg: Color32,
) {
    let galley = painter.layout_no_wrap(text.to_string(), font, fg);
    let rect = align.anchor_size(anchor, galley.size());
    let bg_rect = rect.expand2(Vec2::new(3.5, 1.5));
    painter.rect_filled(bg_rect, 2.5, bg);
    painter.galley(rect.min, galley, fg);
}

fn draw_dashed_line(
    painter: &egui::Painter,
    p0: Pos2,
    p1: Pos2,
    dash_len: f32,
    gap_len: f32,
    stroke: Stroke,
) {
    let delta = p1 - p0;
    let total = delta.length();
    if total < 1.0 {
        return;
    }
    let dir = delta / total;
    let mut t = 0.0f32;
    while t < total {
        let end = (t + dash_len).min(total);
        painter.line_segment([p0 + dir * t, p0 + dir * end], stroke);
        t += dash_len + gap_len;
    }
}

fn draw_uav_symbol(painter: &egui::Painter, center: Pos2, heading_rad: f32) {
    let (s, c) = heading_rad.sin_cos();
    let rot = |x: f32, y: f32| -> Pos2 {
        Pos2::new(center.x + x * c - y * s, center.y + x * s + y * c)
    };
    let fuselage = vec![
        rot(0.0, -14.0),
        rot(3.2, -2.0),
        rot(2.6, 11.5),
        rot(-2.6, 11.5),
        rot(-3.2, -2.0),
    ];
    let wings = vec![
        rot(-14.0, 2.8),
        rot(14.0, 2.8),
        rot(14.0, -0.2),
        rot(-14.0, -0.2),
    ];
    let tail = vec![
        rot(-6.5, 12.5),
        rot(6.5, 12.5),
        rot(5.2, 9.8),
        rot(-5.2, 9.8),
    ];
    let outline = Stroke::new(1.5, Color32::from_rgb(8, 12, 18));
    painter.add(Shape::convex_polygon(wings, ACCENT_GREEN, outline));
    painter.add(Shape::convex_polygon(tail, ACCENT_GREEN, outline));
    painter.add(Shape::convex_polygon(fuselage, ACCENT_GREEN, outline));
}
