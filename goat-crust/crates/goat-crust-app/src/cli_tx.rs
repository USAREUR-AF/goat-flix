//! Headless CLI STANAG 4609 -> GOAT Zenoh 1.x mTLS transmitter (`goat-crust tx --cli`).

use goat_crust_sdk::stanag4609::generate_orbit_sample_ts;
use goat_crust_sdk::{
    EmbeddedZenohRouter, GoatCastTransmitter, GoatTransmitterConfig, ZenohEndpointConfig,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct CliTxArgs {
    pub file: String,
    pub endpoint: String,
    pub ca: String,
    pub cert: String,
    pub key: String,
    pub password: String,
    pub anchor: String,
    pub site: String,
    pub uas_id: String,
    pub trust_server_cert: bool,
    pub verify_hostname: bool,
    pub loop_file: bool,
    pub idr_only: bool,
    pub speed: f64,
    pub start_local_router: bool,
}

/// Locates a bundled relative path (`certs/...`, `data/...`) either in the current working
/// directory or up to 4 parent directories above `goat-crust.exe` (e.g., when launched directly
/// from `target/release/`).
pub fn find_existing_asset_path(rel: &str) -> Option<PathBuf> {
    let direct = Path::new(rel);
    if direct.is_file() {
        return Some(direct.to_path_buf());
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir_opt = exe.parent();
        for _ in 0..4 {
            let Some(dir) = dir_opt else { break };
            let candidate = dir.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
            dir_opt = dir.parent();
        }
    }
    None
}

pub fn resolve_default_ts_path() -> String {
    if let Some(found) = find_existing_asset_path("data/baltic_recon_demo_short.ts") {
        return found.to_string_lossy().to_string();
    }
    if let Some(found) = find_existing_asset_path("samples/reaper11-demo.ts") {
        return found.to_string_lossy().to_string();
    }
    "samples/reaper11-demo.ts".to_string()
}

pub fn default_if_exists(rel: &str) -> String {
    find_existing_asset_path(rel)
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default()
}

pub fn run_headless_tx(args: CliTxArgs) -> Result<(), Box<dyn std::error::Error>> {
    let ts_path = PathBuf::from(&args.file);
    if !ts_path.is_file() {
        println!(
            "[GOAT-Crust TX CLI] Sample .ts not found at {}; generating 10s REAPER-11 sample...",
            ts_path.display()
        );
        generate_orbit_sample_ts(&ts_path, Some("REAPER-11"), 10, 15)?;
    }

    let mut _local_router: Option<EmbeddedZenohRouter> = None;
    let mut connect_endpoint = args.endpoint.clone();
    if args.start_local_router {
        let ca_p = if args.ca.is_empty() {
            find_existing_asset_path("certs/ca.pem").unwrap_or_else(|| PathBuf::from("certs/ca.pem"))
        } else {
            PathBuf::from(&args.ca)
        };
        let r_cert = find_existing_asset_path("certs/router.pem")
            .unwrap_or_else(|| PathBuf::from("certs/router.pem"));
        let r_key = find_existing_asset_path("certs/router.key")
            .unwrap_or_else(|| PathBuf::from("certs/router.key"));
        let router = if ca_p.is_file() && r_cert.is_file() && r_key.is_file() {
            EmbeddedZenohRouter::start_mtls("127.0.0.1", 0, &ca_p, &r_cert, &r_key)?
        } else {
            EmbeddedZenohRouter::start_tcp("127.0.0.1", 0)?
        };
        connect_endpoint = router.connect_endpoint("127.0.0.1");
        println!("[GOAT-Crust TX CLI] Started embedded router at {connect_endpoint}");
        _local_router = Some(router);
    }

    let zenoh_cfg = ZenohEndpointConfig::builder()
        .endpoint(&connect_endpoint)
        .root_ca_cert_path(&args.ca)
        .client_cert_path(&args.cert)
        .client_key_path(&args.key)
        .keystore_password(&args.password)
        .verify_hostname(args.verify_hostname)
        .trust_server_cert(args.trust_server_cert)
        .build();

    let tx_cfg = GoatTransmitterConfig::builder()
        .zenoh(zenoh_cfg)
        .anchor(&args.anchor)
        .site(&args.site)
        .uas_id_override(&args.uas_id)
        .publish_presence(true)
        .publish_cop_state(true)
        .publish_volatile_telemetry(true)
        .publish_volatile_raw_klv(true)
        .publish_volatile_raw_ts(!args.idr_only)
        .publish_volatile_ts_idr(args.idr_only)
        .auto_reconnect(false)
        .build();

    let stop = Arc::new(AtomicBool::new(false));
    {
        let stop_sig = Arc::clone(&stop);
        let _ = ctrlc::set_handler(move || {
            stop_sig.store(true, Ordering::Relaxed);
        });
    }

    let tx = GoatCastTransmitter::new(tx_cfg);
    tx.set_log_listener(|msg| println!("[GOAT-Crust TX] {msg}"));
    tx.start()?;

    tx.stream_file(
        &ts_path,
        None,
        args.speed,
        args.loop_file,
        || stop.load(Ordering::Relaxed),
        |msg| println!("[GOAT-Crust TX] {msg}"),
    )?;

    println!(
        "[GOAT-Crust TX] Completed: sent={} (TS AUs={}, IDR={}, KLV={}, State={}, Telemetry={}, Bytes={})",
        tx.sent_count(),
        tx.ts_au_sent_count(),
        tx.ts_idr_sent_count(),
        tx.klv_sent_count(),
        tx.state_sent_count(),
        tx.telemetry_sent_count(),
        tx.bytes_sent()
    );
    tx.stop();
    Ok(())
}
