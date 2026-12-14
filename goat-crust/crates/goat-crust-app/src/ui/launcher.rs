//! Suite Launcher (`goat-crust`) and 1-Click Local mTLS Loopback orchestrator (`goat-crust loopback`),
//! styled to match `GoatCastLauncher.java`.

use crate::cli_tx::{find_existing_asset_path, resolve_default_ts_path};
use crate::ui::rx_window::ReceiverPane;
use crate::ui::theme::{
    apply_tactical_dark_theme, load_pub_32_texture, load_sub_32_texture, load_suite_logo_texture,
    publisher_window_icon, subscriber_window_icon, ACCENT_CYAN, ACCENT_RED, BTN_BLUE_BG,
    BTN_BORDER, BTN_GREEN_BG, FG_MUTED, TX_BG_DARK,
};
use crate::ui::tx_window::TransmitterPane;
use eframe::egui::{
    self, Color32, Margin, RichText, ScrollArea, Stroke, TextureHandle, Vec2, ViewportBuilder,
    ViewportCommand, ViewportId,
};
use goat_crust_sdk::stanag4609::generate_orbit_sample_ts;
use goat_crust_sdk::EmbeddedZenohRouter;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub struct SuiteLauncherApp {
    suite_logo: Option<TextureHandle>,
    pub_icon: Option<TextureHandle>,
    sub_icon: Option<TextureHandle>,

    show_tx_viewport: bool,
    tx_pane: Option<TransmitterPane>,

    show_rx_viewport: bool,
    rx_pane: Option<ReceiverPane>,

    loopback_router: Option<EmbeddedZenohRouter>,
    pending_loopback_tx_start: Option<(Instant, String, PathBuf)>,
    status_error: Option<String>,
}

impl SuiteLauncherApp {
    pub fn new(cc: &eframe::CreationContext<'_>, start_loopback_immediately: bool) -> Self {
        apply_tactical_dark_theme(&cc.egui_ctx);
        let mut app = Self {
            suite_logo: load_suite_logo_texture(&cc.egui_ctx),
            pub_icon: load_pub_32_texture(&cc.egui_ctx),
            sub_icon: load_sub_32_texture(&cc.egui_ctx),
            show_tx_viewport: false,
            tx_pane: None,
            show_rx_viewport: false,
            rx_pane: None,
            loopback_router: None,
            pending_loopback_tx_start: None,
            status_error: None,
        };
        if start_loopback_immediately {
            app.launch_one_click_loopback();
        }
        app
    }

    fn launch_one_click_loopback(&mut self) {
        self.status_error = None;
        let default_ts = PathBuf::from(resolve_default_ts_path());
        if !default_ts.is_file() {
            if let Err(e) = generate_orbit_sample_ts(&default_ts, Some("REAPER-11"), 12, 15) {
                self.status_error = Some(format!("Failed to generate sample .ts: {e}"));
                return;
            }
        }

        if let Some(mut old) = self.loopback_router.take() {
            old.close();
        }

        let ca = find_existing_asset_path("certs/ca.pem")
            .unwrap_or_else(|| PathBuf::from("certs/ca.pem"));
        let r_cert = find_existing_asset_path("certs/router.pem")
            .unwrap_or_else(|| PathBuf::from("certs/router.pem"));
        let r_key = find_existing_asset_path("certs/router.key")
            .unwrap_or_else(|| PathBuf::from("certs/router.key"));

        let router_res = if ca.is_file() && r_cert.is_file() && r_key.is_file() {
            EmbeddedZenohRouter::start_mtls("127.0.0.1", 0, &ca, &r_cert, &r_key)
        } else {
            EmbeddedZenohRouter::start_tcp("127.0.0.1", 0)
        };

        match router_res {
            Ok(router) => {
                let endpoint = router.connect_endpoint("127.0.0.1");
                self.loopback_router = Some(router);

                if let Some(mut old_rx) = self.rx_pane.take() {
                    old_rx.shutdown();
                }
                self.rx_pane = Some(ReceiverPane::new(Some(endpoint.clone()), true));
                self.show_rx_viewport = true;

                if let Some(mut old_tx) = self.tx_pane.take() {
                    old_tx.shutdown();
                }
                // Give Receiver 400ms to subscribe before Transmitter starts Frame-0 IDR
                self.pending_loopback_tx_start = Some((
                    Instant::now() + Duration::from_millis(400),
                    endpoint,
                    default_ts,
                ));
            }
            Err(e) => {
                self.status_error = Some(format!("Loopback router failed: {e}"));
            }
        }
    }
}

impl eframe::App for SuiteLauncherApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some((when, ref ep, ref ts)) = self.pending_loopback_tx_start {
            if Instant::now() >= when {
                let ep_cloned = ep.clone();
                let ts_cloned = ts.clone();
                self.pending_loopback_tx_start = None;
                self.tx_pane = Some(TransmitterPane::new(Some(ep_cloned), Some(ts_cloned), true));
                self.show_tx_viewport = true;
            } else {
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
        }

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(TX_BG_DARK)
                    .inner_margin(Margin::symmetric(22, 18)),
            )
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    if let Some(ref logo) = self.suite_logo {
                        ui.image((logo.id(), Vec2::splat(48.0)));
                        ui.add_space(8.0);
                    }
                    ui.colored_label(
                        ACCENT_CYAN,
                        RichText::new("GOAT-Crust (Zero-Dep Rust STANAG 4609 over Zenoh mTLS)")
                            .size(15.0)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    ui.colored_label(
                        FG_MUTED,
                        RichText::new("Select a developer reference demo to launch:").size(12.5),
                    );
                    ui.add_space(18.0);

                    // Button 1: Transmitter
                    if launcher_button(
                        ui,
                        "1. Open Transmitter Demo (.ts -> GOAT Zenoh mTLS)",
                        BTN_BLUE_BG,
                        self.pub_icon.as_ref(),
                    ) {
                        if self.tx_pane.is_none() {
                            self.tx_pane = Some(TransmitterPane::new(None, None, false));
                        }
                        self.show_tx_viewport = true;
                    }
                    ui.add_space(10.0);

                    // Button 2: 3-Panel Receiver
                    if launcher_button(
                        ui,
                        "2. Open 3-Panel Receiver Demo (Video + Map + Telemetry)",
                        BTN_BLUE_BG,
                        self.sub_icon.as_ref(),
                    ) {
                        if self.rx_pane.is_none() {
                            self.rx_pane = Some(ReceiverPane::new(None, false));
                        }
                        self.show_rx_viewport = true;
                    }
                    ui.add_space(10.0);

                    // Button 3: 1-Click Local mTLS Loopback
                    if launcher_button(
                        ui,
                        "3. 1-Click Local mTLS Loopback Demo (Router + RX + TX)",
                        BTN_GREEN_BG,
                        None,
                    ) {
                        self.launch_one_click_loopback();
                    }

                    if let Some(ref err) = self.status_error {
                        ui.add_space(10.0);
                        ui.colored_label(ACCENT_RED, err);
                    }
                });
            });

        // Child OS Viewport: Transmitter Window
        if self.show_tx_viewport {
            let mut tx_vp = ViewportBuilder::default()
                .with_title("GOAT-Crust Transmitter Demo (STANAG 4609 -> GOAT Zenoh mTLS)")
                .with_inner_size([880.0, 830.0]);
            if let Some(ic) = publisher_window_icon() {
                tx_vp = tx_vp.with_icon(ic);
            }
            let mut close_tx = false;
            if let Some(ref mut pane) = self.tx_pane {
                ui.ctx().show_viewport_immediate(
                    ViewportId::from_hash_of("goat_crust_tx_viewport"),
                    tx_vp,
                    |vp_ui, _class| {
                        if vp_ui.ctx().input(|i| i.viewport().close_requested()) {
                            close_tx = true;
                        }
                        egui::CentralPanel::default()
                            .frame(
                                egui::Frame::new()
                                    .fill(TX_BG_DARK)
                                    .inner_margin(Margin::symmetric(12, 10)),
                            )
                            .show(vp_ui, |vp_ui| {
                                ScrollArea::vertical()
                                    .id_salt("vp_tx_outer_scroll")
                                    .auto_shrink([false, false])
                                    .show(vp_ui, |vp_ui| {
                                        pane.draw_contents(vp_ui);
                                    });
                            });
                    },
                );
            }
            if close_tx {
                self.show_tx_viewport = false;
                if let Some(mut pane) = self.tx_pane.take() {
                    pane.shutdown();
                }
                ui.ctx().send_viewport_cmd_to(
                    ViewportId::from_hash_of("goat_crust_tx_viewport"),
                    ViewportCommand::Close,
                );
            }
        }

        // Child OS Viewport: 3-Panel Receiver Window
        if self.show_rx_viewport {
            let mut rx_vp = ViewportBuilder::default()
                .with_title(
                    "GOAT-Crust 3-Panel Receiver Demo (Video + Tactical Map + MISB Telemetry)",
                )
                .with_inner_size([1480.0, 840.0]);
            if let Some(ic) = subscriber_window_icon() {
                rx_vp = rx_vp.with_icon(ic);
            }
            let mut close_rx = false;
            if let Some(ref mut pane) = self.rx_pane {
                ui.ctx().show_viewport_immediate(
                    ViewportId::from_hash_of("goat_crust_rx_viewport"),
                    rx_vp,
                    |vp_ui, _class| {
                        if vp_ui.ctx().input(|i| i.viewport().close_requested()) {
                            close_rx = true;
                        }
                        pane.draw_full_ui(vp_ui);
                    },
                );
            }
            if close_rx {
                self.show_rx_viewport = false;
                if let Some(mut pane) = self.rx_pane.take() {
                    pane.shutdown();
                }
                ui.ctx().send_viewport_cmd_to(
                    ViewportId::from_hash_of("goat_crust_rx_viewport"),
                    ViewportCommand::Close,
                );
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(mut tx) = self.tx_pane.take() {
            tx.shutdown();
        }
        if let Some(mut rx) = self.rx_pane.take() {
            rx.shutdown();
        }
        if let Some(mut r) = self.loopback_router.take() {
            r.close();
        }
    }
}

fn launcher_button(
    ui: &mut egui::Ui,
    text: &str,
    bg: Color32,
    icon: Option<&TextureHandle>,
) -> bool {
    let label = RichText::new(text).color(Color32::WHITE).strong().size(12.5);
    let stroke = Stroke::new(1.0, BTN_BORDER);
    let btn = match icon {
        Some(tex) => egui::Button::image_and_text((tex.id(), Vec2::splat(22.0)), label)
            .fill(bg)
            .stroke(stroke),
        None => egui::Button::new(label).fill(bg).stroke(stroke),
    };
    ui.add_sized([450.0, 44.0], btn).clicked()
}
