//! Transmitter GUI pane (`goat-crust tx` and secondary window in Launcher / Loopback),
//! styled to match `GoatCastTransmitterDemo.java`.

use crate::cli_tx::{default_if_exists, find_existing_asset_path, resolve_default_ts_path};
use crate::ui::theme::{
    apply_tactical_dark_theme, current_hms_string, dark_text_edit, load_pub_32_texture,
    titled_section_frame, ACCENT_AMBER, ACCENT_CYAN, ACCENT_GREEN, BORDER_SLATE, BTN_DARK_BG,
    BTN_GREEN_BG, BTN_RED_BG, FG_MUTED, FG_TEXT, LOG_BG, LOG_FG, TX_BG_DARK, TX_PANEL_DARK,
};
use eframe::egui::{
    self, Align, Color32, Layout, Margin, RichText, ScrollArea, Stroke, TextureHandle, Ui, Vec2,
};
use goat_crust_sdk::stanag4609::{generate_orbit_sample_ts, FmvTelemetry};
use goat_crust_sdk::{
    EmbeddedZenohRouter, GoatCastTransmitter, GoatTransmitterConfig, ZenohEndpointConfig,
};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PacingOption {
    Realtime,
    Fast2x,
    Half05x,
}

impl PacingOption {
    fn label(self) -> &'static str {
        match self {
            Self::Realtime => "1.0x (Real-Time PTS)",
            Self::Fast2x => "2.0x Fast",
            Self::Half05x => "0.5x Half Speed",
        }
    }

    fn multiplier(self) -> f64 {
        match self {
            Self::Realtime => 1.0,
            Self::Fast2x => 2.0,
            Self::Half05x => 0.5,
        }
    }
}

pub struct TransmitterPane {
    pub ts_file: String,
    pub loop_file: bool,
    pacing: PacingOption,

    pub endpoint: String,
    pub root_ca: String,
    pub client_cert: String,
    pub client_key: String,
    pub verify_hostname: bool,
    pub trust_server_cert: bool,

    pub anchor: String,
    pub site: String,
    pub uas_override: String,

    pub pub_presence: bool,
    pub pub_cop_state: bool,
    pub pub_telemetry: bool,
    pub pub_raw_klv: bool,
    pub pub_raw_ts: bool,
    pub pub_ts_idr_only: bool,

    transmitter: Option<Arc<GoatCastTransmitter>>,
    stop_signal: Arc<AtomicBool>,
    streaming_active: Arc<AtomicBool>,
    has_ever_started: bool,
    generating_sample: Arc<AtomicBool>,
    local_router: Option<EmbeddedZenohRouter>,

    latest_uas_id: Arc<Mutex<String>>,
    latest_pos: Arc<Mutex<String>>,
    logs: Arc<Mutex<VecDeque<String>>>,
    pub_icon_tex: Option<TextureHandle>,
    pending_auto_start: bool,
}

impl TransmitterPane {
    pub fn new(
        initial_endpoint: Option<String>,
        initial_ts_file: Option<PathBuf>,
        auto_start: bool,
    ) -> Self {
        let logs = Arc::new(Mutex::new(VecDeque::with_capacity(300)));
        push_log(
            &logs,
            "Ready. Select a STANAG 4609 .ts file (or click 'Generate Sample .ts') and click Start.",
        );
        Self {
            ts_file: initial_ts_file
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_else(resolve_default_ts_path),
            loop_file: true,
            pacing: PacingOption::Realtime,
            endpoint: initial_endpoint.unwrap_or_else(|| "tls/127.0.0.1:7447".to_string()),
            root_ca: default_if_exists("certs/ca.pem"),
            client_cert: default_if_exists("certs/sender.pem"),
            client_key: default_if_exists("certs/sender.key"),
            verify_hostname: false,
            trust_server_cert: false,
            anchor: "usareur-af/g6".to_string(),
            site: "goat-crust".to_string(),
            uas_override: String::new(),
            pub_presence: true,
            pub_cop_state: true,
            pub_telemetry: true,
            pub_raw_klv: true,
            pub_raw_ts: true,
            pub_ts_idr_only: false,
            transmitter: None,
            stop_signal: Arc::new(AtomicBool::new(false)),
            streaming_active: Arc::new(AtomicBool::new(false)),
            has_ever_started: false,
            generating_sample: Arc::new(AtomicBool::new(false)),
            local_router: None,
            latest_uas_id: Arc::new(Mutex::new("--".to_string())),
            latest_pos: Arc::new(Mutex::new("--".to_string())),
            logs,
            pub_icon_tex: None,
            pending_auto_start: auto_start,
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_streaming();
        if let Some(mut r) = self.local_router.take() {
            r.close();
        }
    }

    pub fn start_streaming(&mut self) {
        if self.streaming_active.load(Ordering::Relaxed) {
            return;
        }
        let ts_path = PathBuf::from(self.ts_file.trim());
        self.has_ever_started = true;
        self.stop_signal.store(false, Ordering::Relaxed);
        self.streaming_active.store(true, Ordering::Relaxed);

        let zenoh_cfg = ZenohEndpointConfig::builder()
            .endpoint(self.endpoint.trim())
            .root_ca_cert_path(self.root_ca.trim())
            .client_cert_path(self.client_cert.trim())
            .client_key_path(self.client_key.trim())
            .verify_hostname(self.verify_hostname)
            .trust_server_cert(self.trust_server_cert)
            .build();

        let tx_cfg = GoatTransmitterConfig::builder()
            .zenoh(zenoh_cfg)
            .anchor(self.anchor.trim())
            .site(self.site.trim())
            .uas_id_override(self.uas_override.trim())
            .publish_presence(self.pub_presence)
            .publish_cop_state(self.pub_cop_state)
            .publish_volatile_telemetry(self.pub_telemetry)
            .publish_volatile_raw_klv(self.pub_raw_klv)
            .publish_volatile_raw_ts(self.pub_raw_ts)
            .publish_volatile_ts_idr(self.pub_ts_idr_only)
            .auto_reconnect(false)
            .build();

        let tx = Arc::new(GoatCastTransmitter::new(tx_cfg));
        {
            let logs = Arc::clone(&self.logs);
            tx.set_log_listener(move |m| push_log(&logs, m));
        }
        {
            let uid_slot = Arc::clone(&self.latest_uas_id);
            let pos_slot = Arc::clone(&self.latest_pos);
            tx.set_telemetry_published_listener(move |uid: &str, snap: &FmvTelemetry| {
                *uid_slot.lock().unwrap() = uid.to_string();
                if snap.has_valid_ownship_position() {
                    *pos_slot.lock().unwrap() =
                        format!("{:.4}, {:.4}", snap.sensor_lat, snap.sensor_lon);
                }
            });
        }

        self.transmitter = Some(Arc::clone(&tx));
        let stop_sig = Arc::clone(&self.stop_signal);
        let active_flag = Arc::clone(&self.streaming_active);
        let logs = Arc::clone(&self.logs);
        let speed = self.pacing.multiplier();
        let loop_forever = self.loop_file;

        std::thread::Builder::new()
            .name("goat-crust-gui-tx-worker".into())
            .spawn(move || {
                if !ts_path.is_file() {
                    push_log(
                        &logs,
                        &format!(
                            "Sample .ts not found at {}; auto-generating 12s orbit clip...",
                            ts_path.display()
                        ),
                    );
                    if let Err(e) = generate_orbit_sample_ts(&ts_path, Some("REAPER-11"), 12, 15) {
                        push_log(&logs, &format!("Sample generation failed: {e}"));
                        active_flag.store(false, Ordering::Relaxed);
                        return;
                    }
                }
                if let Err(e) = tx.start() {
                    push_log(&logs, &format!("Streaming stopped with error: {e}"));
                    active_flag.store(false, Ordering::Relaxed);
                    return;
                }
                let logs_prog = Arc::clone(&logs);
                if let Err(e) = tx.stream_file(
                    &ts_path,
                    None,
                    speed,
                    loop_forever,
                    || stop_sig.load(Ordering::Relaxed),
                    |p| push_log(&logs_prog, p),
                ) {
                    push_log(&logs, &format!("Streaming stopped with error: {e}"));
                }
                tx.stop();
                active_flag.store(false, Ordering::Relaxed);
            })
            .ok();
    }

    pub fn stop_streaming(&mut self) {
        self.stop_signal.store(true, Ordering::Relaxed);
        if let Some(tx) = self.transmitter.take() {
            std::thread::spawn(move || tx.stop());
        }
        self.streaming_active.store(false, Ordering::Relaxed);
    }

    fn toggle_local_router(&mut self) {
        if let Some(mut r) = self.local_router.take() {
            r.close();
            push_log(&self.logs, "Stopped embedded local mTLS test router.");
            return;
        }
        let ca = if self.root_ca.trim().is_empty() {
            find_existing_asset_path("certs/ca.pem").unwrap_or_else(|| PathBuf::from("certs/ca.pem"))
        } else {
            PathBuf::from(self.root_ca.trim())
        };
        let srv_cert = find_existing_asset_path("certs/router.pem")
            .unwrap_or_else(|| PathBuf::from("certs/router.pem"));
        let srv_key = find_existing_asset_path("certs/router.key")
            .unwrap_or_else(|| PathBuf::from("certs/router.key"));

        if self.root_ca.trim().is_empty() && ca.is_file() {
            self.root_ca = ca.to_string_lossy().to_string();
        }
        if self.client_cert.trim().is_empty() {
            if let Some(s_cert) = find_existing_asset_path("certs/sender.pem") {
                self.client_cert = s_cert.to_string_lossy().to_string();
            }
        }
        if self.client_key.trim().is_empty() {
            if let Some(s_key) = find_existing_asset_path("certs/sender.key") {
                self.client_key = s_key.to_string_lossy().to_string();
            }
        }

        match EmbeddedZenohRouter::start_mtls("127.0.0.1", 7447, &ca, &srv_cert, &srv_key)
            .or_else(|_| EmbeddedZenohRouter::start_mtls("127.0.0.1", 0, &ca, &srv_cert, &srv_key))
        {
            Ok(r) => {
                let port = r.port();
                self.endpoint = format!("tls/127.0.0.1:{port}");
                push_log(
                    &self.logs,
                    &format!("Started embedded mTLS Zenoh 1.x router on tls/127.0.0.1:{port}"),
                );
                self.local_router = Some(r);
            }
            Err(e) => push_log(&self.logs, &format!("Could not start local mTLS router: {e}")),
        }
    }

    fn generate_sample_async(&mut self) {
        if self.generating_sample.swap(true, Ordering::Relaxed) {
            return;
        }
        let target = PathBuf::from("samples/reaper11-demo.ts");
        push_log(
            &self.logs,
            &format!(
                "Generating 12-second STANAG 4609 H.264 + MISB ST 0601/0903 sample at {}...",
                target.display()
            ),
        );
        self.ts_file = target.to_string_lossy().to_string();
        let gen_flag = Arc::clone(&self.generating_sample);
        let logs = Arc::clone(&self.logs);
        std::thread::spawn(move || {
            match generate_orbit_sample_ts(&target, Some("REAPER-11"), 12, 15) {
                Ok(p) => push_log(
                    &logs,
                    &format!(
                        "Generated STANAG 4609 sample: {}",
                        p.canonicalize().unwrap_or(p).display()
                    ),
                ),
                Err(e) => push_log(&logs, &format!("Sample generation failed: {e}")),
            }
            gen_flag.store(false, Ordering::Relaxed);
        });
    }

    pub fn draw_contents(&mut self, ui: &mut Ui) {
        if self.pub_icon_tex.is_none() {
            self.pub_icon_tex = load_pub_32_texture(ui.ctx());
        }
        if self.pending_auto_start {
            self.pending_auto_start = false;
            self.start_streaming();
        }
        if self.streaming_active.load(Ordering::Relaxed)
            || self.generating_sample.load(Ordering::Relaxed)
        {
            ui.ctx().request_repaint_after(Duration::from_millis(160));
        }

        // Publisher Banner
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            if let Some(ref tex) = self.pub_icon_tex {
                ui.image((tex.id(), Vec2::splat(30.0)));
            }
            ui.colored_label(
                ACCENT_CYAN,
                RichText::new(
                    "GOAT-Crust Publisher / Transmitter (STANAG 4609 MPEG-TS -> Zenoh mTLS)",
                )
                .size(14.5)
                .strong(),
            );
        });
        ui.add_space(6.0);

        let form_lbl_w = 136.0f32;

        // 1. STANAG 4609 MPEG-TS Source
        titled_section_frame(ui, "1. STANAG 4609 MPEG-TS Source", TX_PANEL_DARK, 8, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            let row_w = ui.available_width();
            let browse_w = 84.0f32;
            let gen_w = 142.0f32;
            let ts_field_w = (row_w - form_lbl_w - browse_w - gen_w - 24.0).max(100.0);

            ui.horizontal(|ui| {
                fixed_label(ui, "TS File Path:", form_lbl_w);
                dark_text_edit(ui, &mut self.ts_file, ts_field_w);
                if dark_button(ui, "Browse...", browse_w, FG_TEXT, true).clicked() {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("MPEG-TS", &["ts", "mpg", "m2ts"])
                        .pick_file()
                    {
                        self.ts_file = p.to_string_lossy().to_string();
                    }
                }
                let busy = self.generating_sample.load(Ordering::Relaxed);
                if dark_button(ui, "Generate Sample .ts", gen_w, ACCENT_CYAN, !busy).clicked() {
                    self.generate_sample_async();
                }
            });

            ui.horizontal(|ui| {
                fixed_label(ui, "Playback:", form_lbl_w);
                ui.checkbox(&mut self.loop_file, "Loop File Continuously");
                ui.add_space(12.0);
                ui.colored_label(FG_TEXT, RichText::new("Pacing:").size(12.0));
                egui::ComboBox::from_id_salt("tx_pacing_combo")
                    .width(158.0)
                    .selected_text(self.pacing.label())
                    .show_ui(ui, |ui| {
                        for opt in [
                            PacingOption::Realtime,
                            PacingOption::Fast2x,
                            PacingOption::Half05x,
                        ] {
                            ui.selectable_value(&mut self.pacing, opt, opt.label());
                        }
                    });
            });
        });
        ui.add_space(8.0);

        // 2. GOAT Zenoh 1.x mTLS Connection
        titled_section_frame(
            ui,
            "2. GOAT Zenoh 1.x mTLS Connection",
            TX_PANEL_DARK,
            8,
            |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let row_w = ui.available_width();
                let btn_col_w = 234.0f32;
                let field_w = (row_w - form_lbl_w - btn_col_w - 16.0).max(100.0);

                ui.horizontal(|ui| {
                    fixed_label(ui, "Zenoh Endpoint:", form_lbl_w);
                    dark_text_edit(ui, &mut self.endpoint, field_w);
                    let router_label = match &self.local_router {
                        Some(r) => format!("Stop Local mTLS Router (:{})", r.port()),
                        None => "Start Local mTLS Test Router (:7447)".to_string(),
                    };
                    if dark_button(ui, &router_label, btn_col_w, ACCENT_GREEN, true).clicked() {
                        self.toggle_local_router();
                    }
                });

                cert_file_row(
                    ui,
                    "Root CA (.pem/.p12):",
                    form_lbl_w,
                    &mut self.root_ca,
                    field_w,
                    btn_col_w,
                );
                cert_file_row(
                    ui,
                    "Client Cert (.pem/.p12):",
                    form_lbl_w,
                    &mut self.client_cert,
                    field_w,
                    btn_col_w,
                );
                cert_file_row(
                    ui,
                    "Client Key (.key/.pem):",
                    form_lbl_w,
                    &mut self.client_key,
                    field_w,
                    btn_col_w,
                );

                ui.horizontal(|ui| {
                    fixed_label(ui, "TLS Verification:", form_lbl_w);
                    ui.checkbox(&mut self.verify_hostname, "Verify Server Hostname");
                    ui.add_space(12.0);
                    ui.checkbox(
                        &mut self.trust_server_cert,
                        "Trust Any Server Cert (Dev Only)",
                    );
                });
            },
        );
        ui.add_space(8.0);

        // 3. GOAT Hierarchical Key-Expression Lanes
        titled_section_frame(
            ui,
            "3. GOAT Hierarchical Key-Expression Lanes",
            TX_PANEL_DARK,
            8,
            |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                let row_w = ui.available_width();
                let left_w = 64.0f32;

                ui.horizontal(|ui| {
                    fixed_label(ui, "Routing:", left_w);
                    ui.colored_label(FG_TEXT, RichText::new("Anchor:").size(12.0));
                    dark_text_edit(ui, &mut self.anchor, 145.0);
                    ui.add_space(6.0);
                    ui.colored_label(FG_TEXT, RichText::new("Site:").size(12.0));
                    dark_text_edit(ui, &mut self.site, 105.0);
                    ui.add_space(6.0);
                    ui.colored_label(
                        FG_TEXT,
                        RichText::new("UAS ID Override (optional):").size(12.0),
                    );
                    let rem = ui.available_width().max(70.0);
                    dark_text_edit(ui, &mut self.uas_override, rem);
                });

                let grid_w = (row_w - left_w - 8.0).max(240.0);
                let lane_col_w = (grid_w / 3.0).floor();
                ui.horizontal(|ui| {
                    fixed_label(ui, "Lanes:", left_w);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [lane_col_w, 20.0],
                                egui::Checkbox::new(
                                    &mut self.pub_presence,
                                    "Presence (<anchor>/presence/<uas>)",
                                ),
                            );
                            ui.add_sized(
                                [lane_col_w, 20.0],
                                egui::Checkbox::new(
                                    &mut self.pub_cop_state,
                                    "COP State JSON (5 Hz)",
                                ),
                            );
                            ui.add_sized(
                                [lane_col_w, 20.0],
                                egui::Checkbox::new(
                                    &mut self.pub_telemetry,
                                    "Volatile Telemetry JSON (30 Hz)",
                                ),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [lane_col_w, 20.0],
                                egui::Checkbox::new(
                                    &mut self.pub_raw_klv,
                                    "Volatile Raw KLV (30 Hz)",
                                ),
                            );
                            let r_ts = ui.add_sized(
                                [lane_col_w, 20.0],
                                egui::Checkbox::new(
                                    &mut self.pub_raw_ts,
                                    "Full MPEG-TS Video (30 Hz)",
                                ),
                            );
                            if r_ts.changed() && self.pub_raw_ts {
                                self.pub_ts_idr_only = false;
                            }
                            let r_idr = ui.add_sized(
                                [lane_col_w, 20.0],
                                egui::Checkbox::new(
                                    &mut self.pub_ts_idr_only,
                                    "Self-Contained IDR Only (~1 Hz)",
                                ),
                            );
                            if r_idr.changed() && self.pub_ts_idr_only {
                                self.pub_raw_ts = false;
                            }
                        });
                    });
                });
            },
        );
        ui.add_space(8.0);

        // Start / Stop Action Button
        let active = self.streaming_active.load(Ordering::Relaxed);
        let (btn_text, btn_bg) = if active {
            ("Stop Transmitting", BTN_RED_BG)
        } else {
            ("Start Transmitting to GOAT Zenoh", BTN_GREEN_BG)
        };
        if ui
            .add_sized(
                [260.0, 36.0],
                egui::Button::new(
                    RichText::new(btn_text)
                        .color(Color32::WHITE)
                        .size(13.0)
                        .strong(),
                )
                .fill(btn_bg)
                .stroke(Stroke::new(1.0, Color32::from_rgb(71, 85, 105))),
            )
            .clicked()
        {
            if active {
                self.stop_streaming();
            } else {
                self.start_streaming();
            }
        }
        ui.add_space(8.0);

        // Live Publish Metrics (2x4 stacked cells matching GoatCastTransmitterDemo)
        let (status_txt, status_col, au_cnt, idr_cnt, klv_cnt, st_tel_cnt, bytes_str) =
            match &self.transmitter {
                Some(tx) if active => {
                    let conn = tx.is_connected();
                    (
                        if conn { "PUBLISHING" } else { "CONNECTING" },
                        if conn { ACCENT_GREEN } else { ACCENT_AMBER },
                        tx.ts_au_sent_count(),
                        tx.ts_idr_sent_count(),
                        tx.klv_sent_count(),
                        format!("{} / {}", tx.state_sent_count(), tx.telemetry_sent_count()),
                        format!("{:.1} KB", (tx.bytes_sent() as f64) / 1024.0),
                    )
                }
                _ => (
                    if self.has_ever_started { "STOPPED" } else { "IDLE" },
                    FG_MUTED,
                    0,
                    0,
                    0,
                    "0".to_string(),
                    "0 KB".to_string(),
                ),
            };

        let uas_id_str = if active {
            self.latest_uas_id.lock().unwrap().clone()
        } else {
            "--".to_string()
        };
        let pos_str = if active {
            self.latest_pos.lock().unwrap().clone()
        } else {
            "--".to_string()
        };

        titled_section_frame(ui, "Live Publish Metrics", TX_PANEL_DARK, 8, |ui| {
            let cell_w = ((ui.available_width() - 36.0) / 4.0).max(90.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                metric_cell(ui, cell_w, "Session Status", status_txt, status_col);
                metric_cell(ui, cell_w, "Resolved UAS ID", &uas_id_str, ACCENT_CYAN);
                metric_cell(ui, cell_w, "TS Video AUs Sent", &au_cnt.to_string(), FG_TEXT);
                metric_cell(
                    ui,
                    cell_w,
                    "IDR Keyframes Sent",
                    &idr_cnt.to_string(),
                    FG_TEXT,
                );
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                metric_cell(ui, cell_w, "Raw KLV Sent", &klv_cnt.to_string(), FG_TEXT);
                metric_cell(ui, cell_w, "State / Tel JSON", &st_tel_cnt, FG_TEXT);
                metric_cell(ui, cell_w, "Total Payload Sent", &bytes_str, FG_TEXT);
                metric_cell(ui, cell_w, "UAS Lat / Lon", &pos_str, FG_TEXT);
            });
        });
        ui.add_space(8.0);

        // Transmitter Log (fills remaining vertical height)
        let log_h = (ui.available_height() - 28.0).max(125.0);
        titled_section_frame(ui, "Transmitter Log", TX_PANEL_DARK, 6, |ui| {
            let inner_w = ui.available_width();
            egui::Frame::new()
                .fill(LOG_BG)
                .stroke(Stroke::new(1.0, BORDER_SLATE))
                .inner_margin(Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_min_width((inner_w - 16.0).max(60.0));
                    ui.set_min_height(log_h);
                    ScrollArea::vertical()
                        .id_salt("tx_log_scroll")
                        .max_height(log_h)
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            let guard = self.logs.lock().unwrap();
                            for line in guard.iter() {
                                ui.colored_label(
                                    LOG_FG,
                                    RichText::new(line).monospace().size(11.5),
                                );
                            }
                        });
                });
        });
    }
}

pub struct StandaloneTxApp {
    pane: TransmitterPane,
}

impl StandaloneTxApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        initial_endpoint: Option<String>,
        initial_ts: Option<PathBuf>,
        auto_start: bool,
    ) -> Self {
        apply_tactical_dark_theme(&cc.egui_ctx);
        Self {
            pane: TransmitterPane::new(initial_endpoint, initial_ts, auto_start),
        }
    }
}

impl eframe::App for StandaloneTxApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(TX_BG_DARK)
                    .inner_margin(Margin::symmetric(12, 10)),
            )
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("standalone_tx_outer_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        self.pane.draw_contents(ui);
                    });
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.pane.shutdown();
    }
}

fn fixed_label(ui: &mut Ui, text: &str, width: f32) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 22.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.colored_label(FG_TEXT, RichText::new(text).size(12.0));
        },
    );
}

fn dark_button(
    ui: &mut Ui,
    text: &str,
    width: f32,
    fg: Color32,
    enabled: bool,
) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        ui.add_sized(
            [width, 22.0],
            egui::Button::new(RichText::new(text).color(fg).size(11.5))
                .fill(BTN_DARK_BG)
                .stroke(Stroke::new(1.0, BORDER_SLATE)),
        )
    })
    .inner
}

fn cert_file_row(
    ui: &mut Ui,
    label: &str,
    lbl_w: f32,
    value: &mut String,
    field_w: f32,
    btn_w: f32,
) {
    ui.horizontal(|ui| {
        fixed_label(ui, label, lbl_w);
        dark_text_edit(ui, value, field_w);
        if dark_button(ui, "Browse...", btn_w, FG_TEXT, true).clicked() {
            if let Some(p) = rfd::FileDialog::new().pick_file() {
                *value = p.to_string_lossy().to_string();
            }
        }
    });
}

fn metric_cell(ui: &mut Ui, width: f32, title: &str, value: &str, color: Color32) {
    ui.allocate_ui_with_layout(
        Vec2::new(width, 34.0),
        Layout::top_down(Align::Min),
        |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.colored_label(FG_MUTED, RichText::new(title).size(10.5));
            ui.colored_label(color, RichText::new(value).monospace().strong().size(13.0));
        },
    );
}

fn push_log(logs: &Arc<Mutex<VecDeque<String>>>, msg: &str) {
    let stamped = format!("[{}] {msg}", current_hms_string());
    let mut g = logs.lock().unwrap();
    if g.len() >= 250 {
        g.pop_front();
    }
    g.push_back(stamped);
}
