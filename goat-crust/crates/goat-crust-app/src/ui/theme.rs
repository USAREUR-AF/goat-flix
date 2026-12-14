//! Dark-slate tactical theme matching Java `GOAT-Cast`, embedded multi-DPI PNG icons,
//! Swing-style `TitledBorder` section frames, and Raspberry Pi 4 `glow` renderer auto-selection.

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontId, IconData, Margin, Pos2, Rect, Shape, Stroke,
    TextureHandle, TextureOptions, Ui, Visuals,
};
use std::sync::{Arc, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

// Exact palette from GoatCastTransmitterDemo.java / GoatCastReceiverDemo.java / GoatCastLauncher.java
pub const BG_DARK: Color32 = Color32::from_rgb(11, 16, 23);
pub const TX_BG_DARK: Color32 = Color32::from_rgb(15, 23, 34);
pub const PANEL_DARK: Color32 = Color32::from_rgb(20, 27, 36);
pub const TX_PANEL_DARK: Color32 = Color32::from_rgb(22, 32, 46);
pub const CARD_DARK: Color32 = Color32::from_rgb(14, 20, 28);
pub const FIELD_BG: Color32 = Color32::from_rgb(12, 18, 28);
pub const FIELD_BORDER: Color32 = Color32::from_rgb(56, 72, 94);
pub const LOG_BG: Color32 = Color32::from_rgb(10, 15, 22);
pub const LOG_FG: Color32 = Color32::from_rgb(186, 230, 253);
pub const BORDER_SLATE: Color32 = Color32::from_rgb(51, 65, 85);
pub const BTN_DARK_BG: Color32 = Color32::from_rgb(30, 41, 59);
pub const BTN_BORDER: Color32 = Color32::from_rgb(71, 85, 105);
pub const FG_TEXT: Color32 = Color32::from_rgb(226, 232, 240);
pub const FG_MUTED: Color32 = Color32::from_rgb(148, 163, 184);
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248);
pub const ACCENT_GREEN: Color32 = Color32::from_rgb(61, 204, 145);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(251, 191, 36);
pub const ACCENT_RED: Color32 = Color32::from_rgb(248, 113, 113);
pub const BTN_GREEN_BG: Color32 = Color32::from_rgb(22, 101, 52);
pub const BTN_BLUE_BG: Color32 = Color32::from_rgb(30, 58, 138);
pub const BTN_RED_BG: Color32 = Color32::from_rgb(153, 27, 27);

// Statically embedded icons so binaries require zero external files on disk.
const ICON_SUITE_PNG: &[u8] = include_bytes!("../../../../img/icon.png");
const ICON_PUB_32_PNG: &[u8] = include_bytes!("../../../../img/icon_pub_32px.png");
const ICON_PUB_200_PNG: &[u8] = include_bytes!("../../../../img/icon_pub_200px.png");
const ICON_SUB_32_PNG: &[u8] = include_bytes!("../../../../img/icon_sub_32px.png");
const ICON_SUB_200_PNG: &[u8] = include_bytes!("../../../../img/icon_sub_200px.png");

static SUITE_ICON_CACHE: OnceLock<Option<Arc<IconData>>> = OnceLock::new();
static PUB_ICON_CACHE: OnceLock<Option<Arc<IconData>>> = OnceLock::new();
static SUB_ICON_CACHE: OnceLock<Option<Arc<IconData>>> = OnceLock::new();

/// Locks `egui` permanently to our tactical dark theme across both `Theme::Dark` and `Theme::Light`
/// slots so OS light-mode notifications on Windows 11 / macOS never revert backgrounds or inputs to white.
pub fn apply_tactical_dark_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG_DARK;
    visuals.window_fill = PANEL_DARK;
    visuals.extreme_bg_color = FIELD_BG;
    visuals.faint_bg_color = CARD_DARK;
    visuals.text_edit_bg_color = Some(FIELD_BG);
    visuals.override_text_color = Some(FG_TEXT);
    visuals.window_stroke = Stroke::new(1.0, BORDER_SLATE);
    visuals.selection.bg_fill = Color32::from_rgb(30, 64, 115);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_CYAN);

    let r2 = CornerRadius::same(2);
    visuals.widgets.noninteractive.bg_fill = PANEL_DARK;
    visuals.widgets.noninteractive.weak_bg_fill = PANEL_DARK;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER_SLATE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, FG_TEXT);
    visuals.widgets.noninteractive.corner_radius = r2;

    visuals.widgets.inactive.bg_fill = BTN_DARK_BG;
    visuals.widgets.inactive.weak_bg_fill = BTN_DARK_BG;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, FIELD_BORDER);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, FG_TEXT);
    visuals.widgets.inactive.corner_radius = r2;

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 52, 74);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(38, 52, 74);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT_CYAN);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = r2;

    visuals.widgets.active.bg_fill = Color32::from_rgb(30, 58, 138);
    visuals.widgets.active.weak_bg_fill = Color32::from_rgb(30, 58, 138);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_CYAN);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, Color32::WHITE);
    visuals.widgets.active.corner_radius = r2;

    visuals.widgets.open.bg_fill = BTN_DARK_BG;
    visuals.widgets.open.weak_bg_fill = BTN_DARK_BG;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0, ACCENT_CYAN);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0, FG_TEXT);
    visuals.widgets.open.corner_radius = r2;

    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals.clone());
    ctx.set_visuals_of(egui::Theme::Light, visuals);
}

/// Renders a full-width Swing-style `TitledBorder` container (`1px` `#334155` border interrupted
/// at top-left by a bold `#38bdf8` cyan title) in a single deterministic pass with zero width feedback.
pub fn titled_section_frame<R>(
    ui: &mut Ui,
    title: &str,
    bg_fill: Color32,
    inner_pad: i8,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    let full_w = ui.available_width().max(80.0);
    let outer_top_left = ui.cursor().min;
    let title_mid_offset = 7.0f32;
    let top_inset = (inner_pad as i16 + 11).clamp(12, 60) as i8;

    let bg_slot = ui.painter().add(Shape::Noop);
    let border_slot = ui.painter().add(Shape::Noop);

    let margin = Margin {
        left: inner_pad,
        right: inner_pad,
        top: top_inset,
        bottom: inner_pad,
    };
    let content_w = (full_w - (inner_pad as f32) * 2.0).max(40.0);

    let inner = egui::Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.set_min_width(content_w);
        ui.set_max_width(content_w);
        add_contents(ui)
    });

    let bottom_y = inner.response.rect.bottom();
    let border_rect = Rect::from_min_max(
        Pos2::new(outer_top_left.x, outer_top_left.y + title_mid_offset),
        Pos2::new(outer_top_left.x + full_w, bottom_y),
    );

    ui.painter()
        .set(bg_slot, Shape::rect_filled(border_rect, 0.0, bg_fill));

    let galley = ui.painter().layout_no_wrap(
        title.to_string(),
        FontId::proportional(12.0),
        ACCENT_CYAN,
    );
    let title_pos = Pos2::new(
        border_rect.left() + 9.0,
        border_rect.top() - galley.size().y * 0.52,
    );
    let gap_l = (title_pos.x - 4.0).max(border_rect.left());
    let gap_r = (title_pos.x + galley.size().x + 4.0).min(border_rect.right());
    let s = Stroke::new(1.0, BORDER_SLATE);

    let mut shapes = Vec::with_capacity(6);
    if gap_l > border_rect.left() {
        shapes.push(Shape::line_segment(
            [
                Pos2::new(border_rect.left(), border_rect.top()),
                Pos2::new(gap_l, border_rect.top()),
            ],
            s,
        ));
    }
    if gap_r < border_rect.right() {
        shapes.push(Shape::line_segment(
            [
                Pos2::new(gap_r, border_rect.top()),
                Pos2::new(border_rect.right(), border_rect.top()),
            ],
            s,
        ));
    }
    shapes.push(Shape::line_segment(
        [
            Pos2::new(border_rect.left(), border_rect.top()),
            Pos2::new(border_rect.left(), border_rect.bottom()),
        ],
        s,
    ));
    shapes.push(Shape::line_segment(
        [
            Pos2::new(border_rect.right(), border_rect.top()),
            Pos2::new(border_rect.right(), border_rect.bottom()),
        ],
        s,
    ));
    shapes.push(Shape::line_segment(
        [
            Pos2::new(border_rect.left(), border_rect.bottom()),
            Pos2::new(border_rect.right(), border_rect.bottom()),
        ],
        s,
    ));
    shapes.push(Shape::galley(title_pos, galley, ACCENT_CYAN));
    ui.painter().set(border_slot, Shape::Vec(shapes));

    inner.inner
}

/// Renders a dark single-line text input matching `GoatCastTransmitterDemo.darkField`.
pub fn dark_text_edit(ui: &mut Ui, value: &mut String, width: f32) -> egui::Response {
    ui.add_sized(
        [width.max(36.0), 22.0],
        egui::TextEdit::singleline(value)
            .font(FontId::monospace(11.5))
            .text_color(FG_TEXT)
            .background_color(FIELD_BG)
            .margin(Margin::symmetric(6, 3)),
    )
}

pub fn suite_window_icon() -> Option<Arc<IconData>> {
    SUITE_ICON_CACHE
        .get_or_init(|| {
            eframe::icon_data::from_png_bytes(ICON_SUITE_PNG)
                .ok()
                .map(Arc::new)
        })
        .clone()
}

pub fn publisher_window_icon() -> Option<Arc<IconData>> {
    PUB_ICON_CACHE
        .get_or_init(|| {
            eframe::icon_data::from_png_bytes(ICON_PUB_200_PNG)
                .ok()
                .map(Arc::new)
        })
        .clone()
}

pub fn subscriber_window_icon() -> Option<Arc<IconData>> {
    SUB_ICON_CACHE
        .get_or_init(|| {
            eframe::icon_data::from_png_bytes(ICON_SUB_200_PNG)
                .ok()
                .map(Arc::new)
        })
        .clone()
}

pub fn load_embedded_texture(
    ctx: &egui::Context,
    name: &str,
    png_bytes: &[u8],
) -> Option<TextureHandle> {
    let img = image::load_from_memory(png_bytes).ok()?.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_img = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture(name, color_img, TextureOptions::LINEAR))
}

pub fn load_suite_logo_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    load_embedded_texture(ctx, "suite_logo", ICON_SUITE_PNG)
}

pub fn load_pub_32_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    load_embedded_texture(ctx, "pub_icon_32", ICON_PUB_32_PNG)
}

pub fn load_sub_32_texture(ctx: &egui::Context) -> Option<TextureHandle> {
    load_embedded_texture(ctx, "sub_icon_32", ICON_SUB_32_PNG)
}

/// Auto-selects the optimal graphics renderer across our 4 target platforms:
/// - Defaults to `Glow` (OpenGL ES 3.1) on Raspberry Pi 4 (`aarch64-unknown-linux-gnu` VideoCore VI)
/// - Defaults to `Wgpu` (DirectX 12 / Metal / Vulkan) on Windows x64, Apple Silicon macOS, Linux x64, and Pi 5
pub fn select_optimal_renderer(override_arg: Option<&str>) -> eframe::Renderer {
    if let Some(arg) = override_arg {
        if arg.eq_ignore_ascii_case("glow") || arg.eq_ignore_ascii_case("opengl") {
            return eframe::Renderer::Glow;
        }
        if arg.eq_ignore_ascii_case("wgpu") {
            return eframe::Renderer::Wgpu;
        }
    }
    if let Ok(env_r) = std::env::var("GOAT_CRUST_RENDERER") {
        if env_r.eq_ignore_ascii_case("glow") {
            return eframe::Renderer::Glow;
        }
        if env_r.eq_ignore_ascii_case("wgpu") {
            return eframe::Renderer::Wgpu;
        }
    }

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        if let Ok(model) = std::fs::read_to_string("/proc/device-tree/model") {
            if model.contains("Raspberry Pi 4") || model.contains("Compute Module 4") {
                return eframe::Renderer::Glow;
            }
        }
    }

    eframe::Renderer::Wgpu
}

pub fn format_utc_hms_millis(epoch_ms: i64) -> String {
    let total_ms = epoch_ms.max(0) as u64;
    let ms = total_ms % 1000;
    let total_sec = total_ms / 1000;
    let sec = total_sec % 60;
    let min = (total_sec / 60) % 60;
    let hr = (total_sec / 3600) % 24;
    format!("{hr:02}:{min:02}:{sec:02}.{ms:03}Z")
}

pub fn current_hms_string() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let s = secs % 60;
    let m = (secs / 60) % 60;
    let h = (secs / 3600) % 24;
    format!("{h:02}:{m:02}:{s:02}")
}
