//! 3-Panel Receiver GUI (`goat-crust rx` and primary view in Loopback / Launcher),
//! styled to match `GoatCastReceiverDemo.java` with zero layout oscillation or flicker:
//! 1. Panel 1 (Left): Live decoded STANAG 4609 H.264/HEVC Video Stream + ST 0102 HUD banner
//! 2. Panel 2 (Center): Interactive 2D WGS-84 UAS Presentation & Sensor Footprint Map
//! 3. Panel 3 (Right): Structured Stream Telemetry + MISB ST 0601/0102/0903 KLV Tag Table

use crate::cli_tx::default_if_exists;
use crate::ui::map_widget::UasMapState;
use crate::ui::theme::{
    apply_tactical_dark_theme, dark_text_edit, format_utc_hms_millis, load_sub_32_texture,
    titled_section_frame, ACCENT_AMBER, ACCENT_CYAN, ACCENT_GREEN, ACCENT_RED, BG_DARK,
    BORDER_SLATE, BTN_DARK_BG, BTN_GREEN_BG, BTN_RED_BG, CARD_DARK, FG_MUTED, FG_TEXT, PANEL_DARK,
};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, FontId, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};
use goat_crust_sdk::stanag4609::{FmvTelemetry, RgbaFrame};
use goat_crust_sdk::{
    GoatCastListener, GoatCastReceiver, GoatReceiverConfig, ZenohEndpointConfig,
    DEFAULT_KLV_KEY_EXPR, DEFAULT_VIDEO_KEY_EXPR,
};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct PerUasViewState {
    latest_frame: Option<RgbaFrame>,
    frame_dirty: bool,
    latest_telemetry: Option<FmvTelemetry>,
    frame_count: u64,
    measured_fps: f64,
    fps_window_start: Instant,
    fps_window_frames: u64,
    last_activity: Instant,
    trail: VecDeque<(f64, f64)>,
}

impl PerUasViewState {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            latest_frame: None,
            frame_dirty: false,
            latest_telemetry: None,
            frame_count: 0,
            measured_fps: 0.0,
            fps_window_start: now,
            fps_window_frames: 0,
            last_activity: now,
            trail: VecDeque::with_capacity(400),
        }
    }

    fn record_position(&mut self, lat: f64, lon: f64) {
        if !lat.is_finite() || !lon.is_finite() {
            return;
        }
        if let Some(&(last_lat, last_lon)) = self.trail.back() {
            if (lat - last_lat).hypot(lon - last_lon) < 0.00004 {
                return;
            }
        }
        if self.trail.len() >= 400 {
            self.trail.pop_front();
        }
        self.trail.push_back((lat, lon));
    }
}

struct SharedRxUiState {
    conn_status: String,
    connected: bool,
    error_banner: Option<String>,
    uas_order: Vec<String>,
    selected_uas: Option<String>,
    uas_map: HashMap<String, PerUasViewState>,
    auto_fit_requested: bool,
    egui_ctx: Option<egui::Context>,
}

impl SharedRxUiState {
    fn ensure_uas_and_maybe_switch(&mut self, uas_id: &str) -> &mut PerUasViewState {
        let now = Instant::now();
        if !self.uas_map.contains_key(uas_id) {
            self.uas_order.push(uas_id.to_string());
            self.uas_map.insert(uas_id.to_string(), PerUasViewState::new());
        }

        // Auto-select this UAS if nothing is selected OR if the previously selected UAS has been
        // inactive for >2 seconds (e.g., user switched files in Transmitter).
        let should_switch = match &self.selected_uas {
            None => true,
            Some(cur) if cur != uas_id => self
                .uas_map
                .get(cur)
                .is_none_or(|st| now.duration_since(st.last_activity) > Duration::from_secs(2)),
            _ => false,
        };
        if should_switch {
            self.selected_uas = Some(uas_id.to_string());
            self.auto_fit_requested = true;
        }

        let entry = self.uas_map.get_mut(uas_id).unwrap();
        entry.last_activity = now;
        entry
    }
}

struct RxBridgeListener {
    state: Arc<Mutex<SharedRxUiState>>,
}

impl GoatCastListener for RxBridgeListener {
    fn on_connection_state_changed(&self, connected: bool, detail: &str) {
        let mut st = self.state.lock().unwrap();
        st.connected = connected;
        st.conn_status = if connected {
            "CONNECTED".to_string()
        } else {
            "DISCONNECTED".to_string()
        };
        if !connected && detail != "Stopped" {
            st.error_banner = Some(detail.to_string());
        } else if connected {
            st.error_banner = None;
        }
        if let Some(ref ctx) = st.egui_ctx {
            ctx.request_repaint();
        }
    }

    fn on_telemetry(&self, uas_id: &str, telemetry: &FmvTelemetry) {
        let mut st = self.state.lock().unwrap();
        let entry = st.ensure_uas_and_maybe_switch(uas_id);
        if telemetry.has_valid_ownship_position() {
            entry.record_position(telemetry.sensor_lat, telemetry.sensor_lon);
        }
        entry.latest_telemetry = Some(telemetry.clone());
        if let Some(ref ctx) = st.egui_ctx {
            ctx.request_repaint();
        }
    }

    fn on_video_frame(
        &self,
        uas_id: &str,
        frame: &RgbaFrame,
        _pts_90k: i64,
        latest_telemetry: Option<&FmvTelemetry>,
    ) {
        let mut st = self.state.lock().unwrap();
        let entry = st.ensure_uas_and_maybe_switch(uas_id);
        entry.latest_frame = Some(frame.clone());
        entry.frame_dirty = true;
        entry.frame_count += 1;
        entry.fps_window_frames += 1;
        let elapsed = entry.fps_window_start.elapsed().as_secs_f64();
        if elapsed >= 1.0 {
            entry.measured_fps = (entry.fps_window_frames as f64) / elapsed;
            entry.fps_window_frames = 0;
            entry.fps_window_start = Instant::now();
        }
        if let Some(tel) = latest_telemetry {
            entry.latest_telemetry = Some(tel.clone());
        }
        if let Some(ref ctx) = st.egui_ctx {
            ctx.request_repaint();
        }
    }
}

pub struct ReceiverPane {
    pub endpoint: String,
    pub video_key: String,
    pub sub_companion_klv: bool,
    pub klv_key: String,
    pub root_ca: String,
    pub client_cert: String,
    pub client_key: String,
    pub verify_host: bool,
    pub trust_cert: bool,

    receiver: Option<Arc<GoatCastReceiver>>,
    shared_ui: Arc<Mutex<SharedRxUiState>>,
    map_state: UasMapState,
    displayed_uas: Option<String>,
    video_tex: Option<TextureHandle>,
    video_dims: (u32, u32),
    sub_icon_tex: Option<TextureHandle>,
    pending_auto_connect: bool,
}

impl ReceiverPane {
    pub fn new(initial_endpoint: Option<String>, auto_connect: bool) -> Self {
        Self {
            endpoint: initial_endpoint.unwrap_or_else(|| "tls/127.0.0.1:7447".to_string()),
            video_key: DEFAULT_VIDEO_KEY_EXPR.to_string(),
            sub_companion_klv: true,
            klv_key: DEFAULT_KLV_KEY_EXPR.to_string(),
            root_ca: default_if_exists("certs/ca.pem"),
            client_cert: default_if_exists("certs/receiver.pem"),
            client_key: default_if_exists("certs/receiver.key"),
            verify_host: false,
            trust_cert: false,
            receiver: None,
            shared_ui: Arc::new(Mutex::new(SharedRxUiState {
                conn_status: "DISCONNECTED".to_string(),
                connected: false,
                error_banner: None,
                uas_order: Vec::new(),
                selected_uas: None,
                uas_map: HashMap::new(),
                auto_fit_requested: true,
                egui_ctx: None,
            })),
            map_state: UasMapState::default(),
            displayed_uas: None,
            video_tex: None,
            video_dims: (0, 0),
            sub_icon_tex: None,
            pending_auto_connect: auto_connect,
        }
    }

    pub fn shutdown(&mut self) {
        self.disconnect();
    }

    pub fn connect(&mut self) {
        if self.receiver.is_some() {
            return;
        }
        {
            let mut st = self.shared_ui.lock().unwrap();
            st.conn_status = "CONNECTING...".to_string();
            st.error_banner = None;
        }

        let zenoh_cfg = ZenohEndpointConfig::builder()
            .endpoint(self.endpoint.trim())
            .root_ca_cert_path(self.root_ca.trim())
            .client_cert_path(self.client_cert.trim())
            .client_key_path(self.client_key.trim())
            .verify_hostname(self.verify_host)
            .trust_server_cert(self.trust_cert)
            .build();

        let rx_cfg = GoatReceiverConfig::builder()
            .zenoh(zenoh_cfg)
            .video_key_expr(self.video_key.trim())
            .subscribe_companion_klv(self.sub_companion_klv)
            .klv_key_expr(self.klv_key.trim())
            .subscribe_telemetry_json(true)
            .terrain_ray_cast_fallback(true)
            .decode_video_frames(true)
            .auto_reconnect(false)
            .build();

        let rx = Arc::new(GoatCastReceiver::new(rx_cfg));
        rx.add_listener(Arc::new(RxBridgeListener {
            state: Arc::clone(&self.shared_ui),
        }));
        self.receiver = Some(Arc::clone(&rx));

        let st_ref = Arc::clone(&self.shared_ui);
        std::thread::Builder::new()
            .name("goat-crust-rx-starter".into())
            .spawn(move || {
                if let Err(e) = rx.start() {
                    let mut st = st_ref.lock().unwrap();
                    st.connected = false;
                    st.conn_status = "ERROR".to_string();
                    st.error_banner = Some(e.to_string());
                    if let Some(ref ctx) = st.egui_ctx {
                        ctx.request_repaint();
                    }
                }
            })
            .ok();
    }

    pub fn disconnect(&mut self) {
        if let Some(rx) = self.receiver.take() {
            std::thread::spawn(move || rx.stop());
        }
        let mut st = self.shared_ui.lock().unwrap();
        st.connected = false;
        st.conn_status = "DISCONNECTED".to_string();
    }

    pub fn draw_full_ui(&mut self, ui: &mut Ui) {
        if self.sub_icon_tex.is_none() {
            self.sub_icon_tex = load_sub_32_texture(ui.ctx());
        }
        {
            let mut st = self.shared_ui.lock().unwrap();
            if st.egui_ctx.is_none() {
                st.egui_ctx = Some(ui.ctx().clone());
            }
        }
        if self.pending_auto_connect {
            self.pending_auto_connect = false;
            self.connect();
        }
        if self.receiver.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        // Top Connection Bar (non-wrapping deterministic height — zero vertical bounce)
        egui::Panel::top("rx_top_conn_bar")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(Margin {
                        left: 10,
                        right: 10,
                        top: 8,
                        bottom: 4,
                    }),
            )
            .show(ui, |ui| {
                self.draw_top_bar(ui);
            });

        // Snapshot current active UAS data + upload video frame if dirty or switched
        let (selected_uas, snapshot_tel, snapshot_trail, fps, frame_count, rx_stats) =
            self.prepare_frame_state(ui.ctx());

        // Right Panel 3: Telemetry & KLV Table
        egui::Panel::right("rx_right_telemetry_panel")
            .resizable(true)
            .show_separator_line(false)
            .default_size(420.0)
            .min_size(320.0)
            .max_size(680.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(Margin {
                        left: 4,
                        right: 10,
                        top: 4,
                        bottom: 8,
                    }),
            )
            .show(ui, |ui| {
                Self::draw_telemetry_panel(
                    ui,
                    selected_uas.as_deref(),
                    snapshot_tel.as_ref(),
                    &rx_stats,
                );
            });

        // Left Panel 1: Live Video Stream
        egui::Panel::left("rx_left_video_panel")
            .resizable(true)
            .show_separator_line(false)
            .default_size(500.0)
            .min_size(320.0)
            .max_size(900.0)
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(Margin {
                        left: 10,
                        right: 4,
                        top: 4,
                        bottom: 8,
                    }),
            )
            .show(ui, |ui| {
                self.draw_video_panel(
                    ui,
                    selected_uas.as_deref(),
                    snapshot_tel.as_ref(),
                    fps,
                    frame_count,
                );
            });

        // Center Panel 2: Interactive 2D UAS Tactical Map
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(BG_DARK)
                    .inner_margin(Margin {
                        left: 4,
                        right: 4,
                        top: 4,
                        bottom: 8,
                    }),
            )
            .show(ui, |ui| {
                self.map_state
                    .draw(ui, snapshot_tel.as_ref(), &snapshot_trail);
            });
    }

    fn draw_top_bar(&mut self, ui: &mut Ui) {
        let (conn_status, connected, err_banner, uas_list, mut sel_uas) = {
            let st = self.shared_ui.lock().unwrap();
            (
                st.conn_status.clone(),
                st.connected,
                st.error_banner.clone(),
                st.uas_order.clone(),
                st.selected_uas.clone(),
            )
        };

        titled_section_frame(ui, "GOAT Zenoh 1.x mTLS Subscription", PANEL_DARK, 6, |ui| {
            ui.spacing_mut().item_spacing.y = 5.0;
            let row_w = ui.available_width();

            // Row 0: Icon + Endpoint + Video Key + Companion KLV + Connect + Status Badge
            let fixed_r0 = 695.0f32;
            let flex_r0 = (row_w - fixed_r0).max(220.0);
            let ep_w = (flex_r0 * 0.24).clamp(105.0, 200.0);
            let vk_w = (flex_r0 * 0.39).max(105.0);
            let kk_w = (flex_r0 - ep_w - vk_w).max(95.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(ref tex) = self.sub_icon_tex {
                    ui.image((tex.id(), Vec2::splat(24.0)));
                }
                ui.colored_label(FG_TEXT, RichText::new("Endpoint:").size(11.5));
                dark_text_edit(ui, &mut self.endpoint, ep_w);
                ui.colored_label(FG_TEXT, RichText::new("Video Key:").size(11.5));
                dark_text_edit(ui, &mut self.video_key, vk_w);
                ui.checkbox(&mut self.sub_companion_klv, "Companion KLV:");
                dark_text_edit(ui, &mut self.klv_key, kk_w);

                let is_active = self.receiver.is_some();
                let (btn_lbl, btn_bg) = if is_active {
                    ("Disconnect", BTN_RED_BG)
                } else {
                    ("Connect & Subscribe", BTN_GREEN_BG)
                };
                if ui
                    .add_sized(
                        [142.0, 24.0],
                        egui::Button::new(
                            RichText::new(btn_lbl)
                                .color(Color32::WHITE)
                                .size(11.5)
                                .strong(),
                        )
                        .fill(btn_bg)
                        .stroke(Stroke::new(1.0, Color32::from_rgb(71, 85, 105))),
                    )
                    .clicked()
                {
                    if is_active {
                        self.disconnect();
                    } else {
                        self.connect();
                    }
                }

                let badge_col = if connected {
                    ACCENT_GREEN
                } else if conn_status == "CONNECTING..." {
                    ACCENT_AMBER
                } else if conn_status == "ERROR" {
                    ACCENT_RED
                } else {
                    FG_MUTED
                };
                ui.colored_label(
                    badge_col,
                    RichText::new(&conn_status).monospace().strong().size(11.5),
                );
            });

            // Row 1: CA + Cert + Key + Verify Host + Trust Server Cert + Active UAS
            let fixed_r1 = 675.0f32;
            let flex_r1 = (row_w - fixed_r1).max(200.0);
            let ca_w = (flex_r1 * 0.30).max(68.0);
            let cert_w = (flex_r1 * 0.35).max(68.0);
            let key_w = (flex_r1 - ca_w - cert_w).max(68.0);

            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.colored_label(FG_TEXT, RichText::new("CA:").size(11.5));
                dark_text_edit(ui, &mut self.root_ca, ca_w);
                if mini_browse_btn(ui).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        self.root_ca = p.to_string_lossy().to_string();
                    }
                }

                ui.colored_label(FG_TEXT, RichText::new("Cert:").size(11.5));
                dark_text_edit(ui, &mut self.client_cert, cert_w);
                if mini_browse_btn(ui).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        self.client_cert = p.to_string_lossy().to_string();
                    }
                }

                ui.colored_label(FG_TEXT, RichText::new("Key:").size(11.5));
                dark_text_edit(ui, &mut self.client_key, key_w);
                if mini_browse_btn(ui).clicked() {
                    if let Some(p) = rfd::FileDialog::new().pick_file() {
                        self.client_key = p.to_string_lossy().to_string();
                    }
                }

                ui.checkbox(&mut self.verify_host, "Verify Host");
                ui.checkbox(&mut self.trust_cert, "Trust Server Cert");

                ui.colored_label(FG_TEXT, RichText::new("Active UAS:").size(11.5));
                let current_txt = sel_uas.clone().unwrap_or_else(|| "--".to_string());
                let prev_sel = sel_uas.clone();
                egui::ComboBox::from_id_salt("rx_uas_selector")
                    .selected_text(current_txt)
                    .width(135.0)
                    .show_ui(ui, |ui| {
                        for id in &uas_list {
                            ui.selectable_value(&mut sel_uas, Some(id.clone()), id);
                        }
                    });
                if sel_uas != prev_sel {
                    let mut st = self.shared_ui.lock().unwrap();
                    st.selected_uas = sel_uas;
                    self.map_state.request_auto_fit();
                }
            });

            if let Some(err) = err_banner {
                ui.colored_label(ACCENT_RED, RichText::new(err).size(11.0));
            }
        });
    }

    fn prepare_frame_state(
        &mut self,
        ctx: &egui::Context,
    ) -> (
        Option<String>,
        Option<FmvTelemetry>,
        Vec<(f64, f64)>,
        f64,
        u64,
        String,
    ) {
        let rx_stats = match &self.receiver {
            Some(rx) => format!(
                "Samples={}  TS={}  KLV={}  {:.0}KB",
                rx.zenoh_samples_received(),
                rx.ts_packets_received(),
                rx.klv_frames_decoded(),
                (rx.bytes_received() as f64) / 1024.0
            ),
            None => "Disconnected".to_string(),
        };

        let mut st = self.shared_ui.lock().unwrap();
        if st.auto_fit_requested {
            st.auto_fit_requested = false;
            self.map_state.request_auto_fit();
        }
        let sel = st.selected_uas.clone();
        let switched_uas = sel != self.displayed_uas;
        if switched_uas {
            self.displayed_uas = sel.clone();
            self.video_tex = None;
            self.video_dims = (0, 0);
        }

        let Some(ref uas_id) = sel else {
            return (None, None, Vec::new(), 0.0, 0, rx_stats);
        };
        let Some(entry) = st.uas_map.get_mut(uas_id) else {
            return (sel, None, Vec::new(), 0.0, 0, rx_stats);
        };

        if entry.frame_dirty || switched_uas {
            entry.frame_dirty = false;
            if let Some(ref f) = entry.latest_frame {
                let cimg = ColorImage::from_rgba_unmultiplied(
                    [f.width as usize, f.height as usize],
                    &f.rgba,
                );
                self.video_dims = (f.width, f.height);
                match &mut self.video_tex {
                    Some(tex) => tex.set(cimg, TextureOptions::LINEAR),
                    None => {
                        self.video_tex = Some(ctx.load_texture(
                            "live_stanag_video",
                            cimg,
                            TextureOptions::LINEAR,
                        ));
                    }
                }
            }
        }

        let tel = entry.latest_telemetry.clone();
        let trail: Vec<(f64, f64)> = entry.trail.iter().copied().collect();
        let fps = entry.measured_fps;
        let fcnt = entry.frame_count;
        (sel, tel, trail, fps, fcnt, rx_stats)
    }

    fn draw_video_panel(
        &self,
        ui: &mut Ui,
        selected_uas: Option<&str>,
        tel: Option<&FmvTelemetry>,
        fps: f64,
        frame_count: u64,
    ) {
        let stage_bg = Color32::from_rgb(6, 9, 14);
        titled_section_frame(
            ui,
            "Panel 1: Live STANAG 4609 Video Stream",
            stage_bg,
            4,
            |ui| {
                let canvas_size = Vec2::new(
                    ui.available_width().max(80.0),
                    (ui.available_height() - 4.0).max(80.0),
                );
                let (canvas_rect, _) = ui.allocate_exact_size(canvas_size, Sense::hover());
                let painter = ui.painter().with_clip_rect(canvas_rect);
                painter.rect_filled(canvas_rect, 0.0, stage_bg);

                // 1. Top 28px HUD Bar
                let hud_rect = Rect::from_min_max(
                    canvas_rect.min,
                    Pos2::new(canvas_rect.right(), canvas_rect.top() + 28.0),
                );
                painter.rect_filled(hud_rect, 0.0, PANEL_DARK);

                let cs = tel
                    .map(|t| t.display_callsign())
                    .or(selected_uas)
                    .unwrap_or("Waiting for stream...");
                painter.text(
                    Pos2::new(hud_rect.left() + 10.0, hud_rect.center().y),
                    Align2::LEFT_CENTER,
                    format!("UAS: {cs}"),
                    FontId::proportional(12.5),
                    ACCENT_CYAN,
                );

                let cls = tel
                    .and_then(|t| t.classification.as_deref())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("UNCLASSIFIED")
                    .to_ascii_uppercase();
                let cls_bg = if cls.contains("SECRET") {
                    BTN_RED_BG
                } else {
                    BTN_GREEN_BG
                };
                let cls_galley = painter.layout_no_wrap(
                    cls,
                    FontId::proportional(10.5),
                    Color32::WHITE,
                );
                let badge_w = cls_galley.size().x + 14.0;
                let badge_rect = Rect::from_min_size(
                    Pos2::new(hud_rect.right() - badge_w - 8.0, hud_rect.top() + 5.0),
                    Vec2::new(badge_w, 18.0),
                );
                painter.rect_filled(badge_rect, 3.0, cls_bg);
                painter.galley(
                    Pos2::new(
                        badge_rect.center().x - cls_galley.size().x * 0.5,
                        badge_rect.center().y - cls_galley.size().y * 0.5,
                    ),
                    cls_galley,
                    Color32::WHITE,
                );

                // 2. Bottom 24px Video Metrics Strip
                let bot_rect = Rect::from_min_max(
                    Pos2::new(canvas_rect.left(), canvas_rect.bottom() - 24.0),
                    canvas_rect.max,
                );
                painter.rect_filled(bot_rect, 0.0, Color32::from_rgb(15, 21, 29));
                let res = if self.video_dims.0 > 0 {
                    format!("{}x{}", self.video_dims.0, self.video_dims.1)
                } else {
                    "--".to_string()
                };
                painter.text(
                    Pos2::new(bot_rect.left() + 10.0, bot_rect.center().y),
                    Align2::LEFT_CENTER,
                    format!("RES {res}  |  FPS {fps:.1}  |  FRAMES {frame_count}"),
                    FontId::monospace(11.0),
                    FG_MUTED,
                );

                // 3. Center Aspect-Fitted Video Stage
                let stage_rect = Rect::from_min_max(
                    Pos2::new(canvas_rect.left(), hud_rect.bottom()),
                    Pos2::new(canvas_rect.right(), bot_rect.top()),
                );
                if let Some(ref tex) = self.video_tex {
                    if self.video_dims.0 > 0 && self.video_dims.1 > 0 && stage_rect.height() > 8.0 {
                        let sx = stage_rect.width() / (self.video_dims.0 as f32);
                        let sy = stage_rect.height() / (self.video_dims.1 as f32);
                        let scale = sx.min(sy);
                        let dw = (self.video_dims.0 as f32) * scale;
                        let dh = (self.video_dims.1 as f32) * scale;
                        let img_rect =
                            Rect::from_center_size(stage_rect.center(), Vec2::new(dw, dh));
                        painter.image(
                            tex.id(),
                            img_rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                } else {
                    let msg = if self.receiver.is_none() {
                        "Click 'Connect & Subscribe' to receive STANAG 4609 video over Zenoh."
                    } else {
                        "Subscribed. Waiting for first H.264 / H.265 IDR keyframe..."
                    };
                    painter.text(
                        stage_rect.center(),
                        Align2::CENTER_CENTER,
                        msg,
                        FontId::proportional(12.5),
                        FG_MUTED,
                    );
                }
            },
        );
    }

    fn draw_telemetry_panel(
        ui: &mut Ui,
        selected_uas: Option<&str>,
        tel: Option<&FmvTelemetry>,
        rx_stats: &str,
    ) {
        titled_section_frame(
            ui,
            "Panel 3: Stream Telemetry & MISB KLV Data",
            PANEL_DARK,
            6,
            |ui| {
                let panel_w = ui.available_width().max(120.0);

                // 1. Structured 11-row Summary Card (`rgb(14, 20, 28)`)
                egui::Frame::new()
                    .fill(CARD_DARK)
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        let row_w = (panel_w - 16.0).max(100.0);
                        ui.set_min_width(row_w);
                        ui.set_max_width(row_w);
                        ui.spacing_mut().item_spacing.y = 3.0;

                        if let Some(t) = tel {
                            let cs_desig = match &t.designation {
                                Some(d) => format!("{} ({d})", t.display_callsign()),
                                None => t.display_callsign().to_string(),
                            };
                            let msn_sens = format!(
                                "{}{}",
                                t.mission_id.as_deref().unwrap_or("--"),
                                t.sensor_name
                                    .as_deref()
                                    .map(|s| format!(" / {s}"))
                                    .unwrap_or_default()
                            );
                            let pos_str = if t.has_valid_ownship_position() {
                                format!(
                                    "{:.5}, {:.5} @ {:.0}m",
                                    t.sensor_lat,
                                    t.sensor_lon,
                                    t.effective_alt_m()
                                )
                            } else {
                                "--".to_string()
                            };
                            let att_str = format!(
                                "{:.1} deg / {:.1} / {:.1} / {:.0}m/s",
                                nz(t.heading_deg),
                                nz(t.pitch_deg),
                                nz(t.roll_deg),
                                nz(t.ground_speed_mps)
                            );
                            let gim_str = format!(
                                "Az {:.1}  El {:.1}  Rl {:.1} deg",
                                nz(t.rel_az_deg),
                                nz(t.rel_el_deg),
                                nz(t.rel_roll_deg)
                            );
                            let fov_str = format!(
                                "{:.1}x{:.1} deg  |  {:.0} m",
                                nz(t.hfov_deg),
                                nz(t.vfov_deg),
                                nz(t.slant_range_m)
                            );
                            let stare_str = if t.has_valid_frame_center() {
                                format!(
                                    "{:.5}, {:.5} ({:.0}m)",
                                    t.center_lat,
                                    t.center_lon,
                                    nz(t.center_elev_msl_m)
                                )
                            } else {
                                "--".to_string()
                            };
                            let fp_src = if t.has_valid_footprint_corners() {
                                if t.corners_computed_by_ray_cast {
                                    "4 Corners (3D Ray-Cast)"
                                } else {
                                    "4 Corners (ST 0601 Tags)"
                                }
                            } else {
                                "None"
                            };
                            let vmti_str = if t.vmti_targets.is_empty() {
                                "0 targets".to_string()
                            } else {
                                format!("{} active", t.vmti_targets.len())
                            };

                            kv_row(ui, row_w, "UAS / Designation:", &cs_desig);
                            kv_row(ui, row_w, "Mission / Sensor:", &msn_sens);
                            kv_row(
                                ui,
                                row_w,
                                "Precision UTC:",
                                &format_utc_hms_millis(t.utc_epoch_ms),
                            );
                            kv_row(ui, row_w, "Platform Lat/Lon/Alt:", &pos_str);
                            kv_row(ui, row_w, "Hdg / Pitch / Roll / Spd:", &att_str);
                            kv_row(ui, row_w, "Gimbal Az / El / Roll:", &gim_str);
                            kv_row(ui, row_w, "FOV / Slant Range:", &fov_str);
                            kv_row(ui, row_w, "Stare Center:", &stare_str);
                            kv_row(ui, row_w, "Footprint Geometry:", fp_src);
                            kv_row(ui, row_w, "ST 0903 VMTI Targets:", &vmti_str);
                        } else {
                            kv_row(ui, row_w, "UAS / Designation:", selected_uas.unwrap_or("--"));
                            kv_row(ui, row_w, "Mission / Sensor:", "--");
                            kv_row(ui, row_w, "Precision UTC:", "--");
                            kv_row(ui, row_w, "Platform Lat/Lon/Alt:", "--");
                            kv_row(ui, row_w, "Hdg / Pitch / Roll / Spd:", "--");
                            kv_row(ui, row_w, "Gimbal Az / El / Roll:", "--");
                            kv_row(ui, row_w, "FOV / Slant Range:", "--");
                            kv_row(ui, row_w, "Stare Center:", "--");
                            kv_row(ui, row_w, "Footprint Geometry:", "--");
                            kv_row(ui, row_w, "ST 0903 VMTI Targets:", "--");
                        }
                        kv_row(ui, row_w, "Zenoh RX Counters:", rx_stats);
                    });

                ui.add_space(6.0);

                // 2. Deterministic Fixed-Width MISB KLV JTable-style Grid (zero width feedback!)
                let table_h = (ui.available_height() - 4.0).max(100.0);
                let table_border = Color32::from_rgb(45, 58, 76);
                let grid_col = Color32::from_rgb(30, 41, 59);
                let hdr_bg = Color32::from_rgb(24, 34, 48);
                let row_even_bg = BG_DARK;
                let row_odd_bg = Color32::from_rgb(15, 22, 32);

                let (outer_rect, _) =
                    ui.allocate_exact_size(Vec2::new(panel_w, table_h), Sense::hover());
                let mut table_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(outer_rect)
                        .layout(Layout::top_down(Align::Min)),
                );
                table_ui.set_clip_rect(outer_rect);
                table_ui.painter().rect_filled(outer_rect, 0.0, row_even_bg);

                // Sticky 22px Header
                let hdr_h = 22.0f32;
                let col0_w = (panel_w * 0.56).round();
                let (hdr_rect, _) =
                    table_ui.allocate_exact_size(Vec2::new(panel_w, hdr_h), Sense::hover());
                let hp = table_ui.painter();
                hp.rect_filled(hdr_rect, 0.0, hdr_bg);
                hp.line_segment(
                    [
                        Pos2::new(hdr_rect.left() + col0_w, hdr_rect.top()),
                        Pos2::new(hdr_rect.left() + col0_w, hdr_rect.bottom()),
                    ],
                    Stroke::new(1.0, grid_col),
                );
                hp.line_segment(
                    [
                        Pos2::new(hdr_rect.left(), hdr_rect.bottom()),
                        Pos2::new(hdr_rect.right(), hdr_rect.bottom()),
                    ],
                    Stroke::new(1.0, table_border),
                );
                hp.text(
                    Pos2::new(hdr_rect.left() + 6.0, hdr_rect.center().y),
                    Align2::LEFT_CENTER,
                    "MISB KLV Tag",
                    FontId::proportional(11.5),
                    ACCENT_CYAN,
                );
                hp.text(
                    Pos2::new(hdr_rect.left() + col0_w + 6.0, hdr_rect.center().y),
                    Align2::LEFT_CENTER,
                    "Decoded Value",
                    FontId::proportional(11.5),
                    ACCENT_CYAN,
                );

                // Scrollable 20px Rows
                let body_h = (table_h - hdr_h - 2.0).max(40.0);
                ScrollArea::vertical()
                    .id_salt("rx_klv_table_scroll")
                    .max_height(body_h)
                    .auto_shrink([false, false])
                    .show(&mut table_ui, |ui| {
                        let row_w = ui.available_width().max(80.0);
                        let c0 = (row_w * 0.56).round();
                        let row_h = 20.0f32;
                        if let Some(t) = tel {
                            for (idx, (k, v)) in t.klv_tags.iter().enumerate() {
                                let (r_rect, _) = ui
                                    .allocate_exact_size(Vec2::new(row_w, row_h), Sense::hover());
                                if ui.is_rect_visible(r_rect) {
                                    let p = ui.painter();
                                    let bg = if idx % 2 == 0 {
                                        row_even_bg
                                    } else {
                                        row_odd_bg
                                    };
                                    p.rect_filled(r_rect, 0.0, bg);
                                    p.line_segment(
                                        [
                                            Pos2::new(r_rect.left() + c0, r_rect.top()),
                                            Pos2::new(r_rect.left() + c0, r_rect.bottom()),
                                        ],
                                        Stroke::new(1.0, grid_col),
                                    );
                                    p.line_segment(
                                        [
                                            Pos2::new(r_rect.left(), r_rect.bottom()),
                                            Pos2::new(r_rect.right(), r_rect.bottom()),
                                        ],
                                        Stroke::new(1.0, grid_col),
                                    );

                                    let cell0 = Rect::from_min_max(
                                        r_rect.min,
                                        Pos2::new(r_rect.left() + c0 - 4.0, r_rect.bottom()),
                                    );
                                    p.with_clip_rect(cell0).text(
                                        Pos2::new(r_rect.left() + 6.0, r_rect.center().y),
                                        Align2::LEFT_CENTER,
                                        k,
                                        FontId::monospace(11.0),
                                        FG_TEXT,
                                    );

                                    let cell1 = Rect::from_min_max(
                                        Pos2::new(r_rect.left() + c0 + 2.0, r_rect.top()),
                                        Pos2::new(r_rect.right() - 4.0, r_rect.bottom()),
                                    );
                                    p.with_clip_rect(cell1).text(
                                        Pos2::new(r_rect.left() + c0 + 6.0, r_rect.center().y),
                                        Align2::LEFT_CENTER,
                                        v,
                                        FontId::monospace(11.0),
                                        FG_TEXT,
                                    );
                                }
                            }
                        }
                    });

                ui.painter().rect_stroke(
                    outer_rect,
                    0.0,
                    Stroke::new(1.0, table_border),
                    StrokeKind::Inside,
                );
            },
        );
    }
}

pub struct StandaloneRxApp {
    pane: ReceiverPane,
}

impl StandaloneRxApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_endpoint: Option<String>,
        auto_connect: bool,
    ) -> Self {
        apply_tactical_dark_theme(&cc.egui_ctx);
        Self {
            pane: ReceiverPane::new(initial_endpoint, auto_connect),
        }
    }
}

impl eframe::App for StandaloneRxApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pane.draw_full_ui(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.pane.shutdown();
    }
}

fn mini_browse_btn(ui: &mut Ui) -> egui::Response {
    ui.add_sized(
        [24.0, 22.0],
        egui::Button::new(RichText::new("...").color(FG_TEXT).size(11.0))
            .fill(BTN_DARK_BG)
            .stroke(Stroke::new(1.0, BORDER_SLATE)),
    )
}

fn kv_row(ui: &mut Ui, row_w: f32, key: &str, value: &str) {
    let key_w = 142.0f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(row_w, 16.0), Sense::hover());
    let p = ui.painter();
    p.text(
        Pos2::new(rect.left(), rect.center().y),
        Align2::LEFT_CENTER,
        key,
        FontId::proportional(11.0),
        FG_MUTED,
    );
    let val_clip = Rect::from_min_max(Pos2::new(rect.left() + key_w, rect.top()), rect.max);
    p.with_clip_rect(val_clip).text(
        Pos2::new(rect.left() + key_w, rect.center().y),
        Align2::LEFT_CENTER,
        value,
        FontId::monospace(11.0),
        FG_TEXT,
    );
}

fn nz(v: f64) -> f64 {
    if v.is_finite() { v } else { 0.0 }
}
