//! Unified CLI and 3-panel desktop demo suite entry point for `goat-crust`.

mod cli_tx;
#[cfg(feature = "gui")]
mod ui;

use clap::{Parser, Subcommand};
use cli_tx::{default_if_exists, resolve_default_ts_path, run_headless_tx, CliTxArgs};
use goat_crust_sdk::stanag4609::generate_orbit_sample_ts;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "goat-crust",
    version,
    about = "Zero-OS-dependency Rust STANAG 4609 FMV over GOAT Zenoh 1.x mTLS suite"
)]
struct Cli {
    /// Graphics renderer override for GUI modes (`wgpu` or `glow`; auto-selects `glow` on Pi 4).
    #[arg(long, global = true)]
    renderer: Option<String>,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Launch Transmitter GUI or headless CLI transmitter (`--cli`).
    #[command(visible_aliases = ["transmitter", "sender", "--tx"])]
    Tx {
        /// Run in headless CLI mode without opening a desktop window.
        #[arg(long)]
        cli: bool,
        /// Path to STANAG 4609 `.ts` file.
        #[arg(long, default_value_t = resolve_default_ts_path())]
        file: String,
        /// Zenoh router endpoint (`tls/host:port`, `tcp/host:port`, `ws/host:port`).
        #[arg(long, default_value = "tls/127.0.0.1:7447")]
        endpoint: String,
        /// Root CA certificate path (`.pem` or `.p12`).
        #[arg(long, default_value_t = default_if_exists("certs/ca.pem"))]
        ca: String,
        /// Client mTLS certificate path (`.pem` or `.p12`).
        #[arg(long, default_value_t = default_if_exists("certs/sender.pem"))]
        cert: String,
        /// Client mTLS private key path (`.key` or `.pem`).
        #[arg(long, default_value_t = default_if_exists("certs/sender.key"))]
        key: String,
        /// Keystore password if using `.p12`/`.pfx`.
        #[arg(long, default_value = "changeit")]
        password: String,
        /// GOAT organizational anchor prefix.
        #[arg(long, default_value = "usareur-af/g6")]
        anchor: String,
        /// GOAT site identifier for feed catalog records.
        #[arg(long, default_value = "goat-crust")]
        site: String,
        /// Optional UAS ID override (otherwise resolved from MISB ST 0601 CallSign).
        #[arg(long, default_value = "")]
        uas_id: String,
        /// Trust any server TLS certificate (development / tactical VPN mode).
        #[arg(long)]
        trust_server_cert: bool,
        /// Enforce TLS server hostname verification.
        #[arg(long)]
        verify_hostname: bool,
        /// Loop `.ts` file continuously until stopped.
        #[arg(long)]
        r#loop: bool,
        /// Publish only self-contained ~1 Hz IDR keyframes on the TS video lane.
        #[arg(long)]
        idr_only: bool,
        /// Playback speed multiplier (`1.0` = real-time PTS, `0.0` = unthrottled burst).
        #[arg(long, default_value_t = 1.0)]
        speed: f64,
        /// Start an in-process embedded test router automatically (`--cli` helper).
        #[arg(long)]
        local_router: bool,
        /// Auto-start streaming immediately when opening Transmitter GUI.
        #[arg(long)]
        start: bool,
    },

    /// Launch 3-Panel Receiver GUI (Live Video + WGS-84 Tactical Map + MISB KLV Inspector).
    #[command(visible_aliases = ["receiver", "--rx"])]
    Rx {
        /// Initial Zenoh router endpoint.
        #[arg(long)]
        endpoint: Option<String>,
        /// Automatically connect and subscribe on startup.
        #[arg(long)]
        connect: bool,
    },

    /// Launch 1-Click Local mTLS Loopback Demo (Embedded Router + 3-Panel Receiver + Transmitter).
    #[command(visible_alias = "--loopback")]
    Loopback,

    /// Generate a synthetic STANAG 4609 `.ts` file (H.264 + MISB ST 0601 / ST 0102 / ST 0903 VMTI).
    #[command(name = "generate-sample", visible_alias = "--generate-sample")]
    GenerateSample {
        /// Output `.ts` file path.
        #[arg(default_value = "samples/reaper11-demo.ts")]
        output: PathBuf,
        /// Simulated UAS callsign.
        #[arg(long, default_value = "REAPER-11")]
        callsign: String,
        /// Clip duration in seconds.
        #[arg(long, default_value_t = 12)]
        duration: u32,
        /// Video & KLV frame rate (fps).
        #[arg(long, default_value_t = 15)]
        fps: u32,
    },
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();

    match cli.command {
        Some(Commands::GenerateSample {
            output,
            callsign,
            duration,
            fps,
        }) => {
            println!(
                "[GOAT-Crust] Generating synthetic STANAG 4609 .ts at {}...",
                output.display()
            );
            let created = generate_orbit_sample_ts(&output, Some(&callsign), duration, fps)?;
            println!("[GOAT-Crust] Created {}", created.canonicalize().unwrap_or(created).display());
            Ok(())
        }

        Some(Commands::Tx {
            cli: true,
            file,
            endpoint,
            ca,
            cert,
            key,
            password,
            anchor,
            site,
            uas_id,
            trust_server_cert,
            verify_hostname,
            r#loop,
            idr_only,
            speed,
            local_router,
            ..
        }) => run_headless_tx(CliTxArgs {
            file,
            endpoint,
            ca,
            cert,
            key,
            password,
            anchor,
            site,
            uas_id,
            trust_server_cert,
            verify_hostname,
            loop_file: r#loop,
            idr_only,
            speed,
            start_local_router: local_router,
        }),

        #[cfg(feature = "gui")]
        Some(Commands::Tx {
            cli: false,
            file,
            endpoint,
            start,
            ..
        }) => launch_tx_gui(cli.renderer.as_deref(), Some(endpoint), Some(PathBuf::from(file)), start),

        #[cfg(feature = "gui")]
        Some(Commands::Rx { endpoint, connect }) => {
            launch_rx_gui(cli.renderer.as_deref(), endpoint, connect)
        }

        #[cfg(feature = "gui")]
        Some(Commands::Loopback) => launch_suite_gui(cli.renderer.as_deref(), true),

        #[cfg(feature = "gui")]
        None => launch_suite_gui(cli.renderer.as_deref(), false),

        #[cfg(not(feature = "gui"))]
        _ => Err("This binary was compiled without the 'gui' feature; use 'tx --cli' or 'generate-sample'.".into()),
    }
}

#[cfg(feature = "gui")]
fn launch_suite_gui(
    renderer_override: Option<&str>,
    start_loopback: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use ui::launcher::SuiteLauncherApp;
    use ui::theme::{select_optimal_renderer, suite_window_icon};

    let mut vp = eframe::egui::ViewportBuilder::default()
        .with_title("GOAT-Crust Demo Suite")
        .with_inner_size([520.0, 360.0]);
    if let Some(ic) = suite_window_icon() {
        vp = vp.with_icon(ic);
    }
    let opts = eframe::NativeOptions {
        viewport: vp,
        renderer: select_optimal_renderer(renderer_override),
        ..Default::default()
    };
    eframe::run_native(
        "goat-crust-suite",
        opts,
        Box::new(move |cc| Ok(Box::new(SuiteLauncherApp::new(cc, start_loopback)))),
    )
    .map_err(|e| format!("GUI error: {e}").into())
}

#[cfg(feature = "gui")]
fn launch_tx_gui(
    renderer_override: Option<&str>,
    endpoint: Option<String>,
    ts_file: Option<PathBuf>,
    auto_start: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use ui::theme::{publisher_window_icon, select_optimal_renderer};
    use ui::tx_window::StandaloneTxApp;

    let mut vp = eframe::egui::ViewportBuilder::default()
        .with_title("GOAT-Crust Transmitter Demo (STANAG 4609 -> GOAT Zenoh mTLS)")
        .with_inner_size([880.0, 830.0]);
    if let Some(ic) = publisher_window_icon() {
        vp = vp.with_icon(ic);
    }
    let opts = eframe::NativeOptions {
        viewport: vp,
        renderer: select_optimal_renderer(renderer_override),
        ..Default::default()
    };
    eframe::run_native(
        "goat-crust-tx",
        opts,
        Box::new(move |cc| Ok(Box::new(StandaloneTxApp::new(cc, endpoint, ts_file, auto_start)))),
    )
    .map_err(|e| format!("GUI error: {e}").into())
}

#[cfg(feature = "gui")]
fn launch_rx_gui(
    renderer_override: Option<&str>,
    endpoint: Option<String>,
    auto_connect: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use ui::rx_window::StandaloneRxApp;
    use ui::theme::{select_optimal_renderer, subscriber_window_icon};

    let mut vp = eframe::egui::ViewportBuilder::default()
        .with_title("GOAT-Crust 3-Panel Receiver Demo (Video + Tactical Map + MISB Telemetry)")
        .with_inner_size([1480.0, 840.0]);
    if let Some(ic) = subscriber_window_icon() {
        vp = vp.with_icon(ic);
    }
    let opts = eframe::NativeOptions {
        viewport: vp,
        renderer: select_optimal_renderer(renderer_override),
        ..Default::default()
    };
    eframe::run_native(
        "goat-crust-rx",
        opts,
        Box::new(move |cc| Ok(Box::new(StandaloneRxApp::new(cc, endpoint, auto_connect)))),
    )
    .map_err(|e| format!("GUI error: {e}").into())
}
