//! In-process Zenoh 1.x router (`mode: "router"`) supporting mutual-TLS (`tls/`) and plain `tcp/`
//! for local 1-click loopback demos and automated integration tests.

use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde_json::json;
use std::io;
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use zenoh::sample::SampleKind;
use zenoh::{Session, Wait};

pub struct EmbeddedZenohRouter {
    session: Option<Session>,
    scheme: String,
    port: u16,
    stopped: Arc<AtomicBool>,
    declared_tokens: Arc<Mutex<Vec<String>>>,
    undeclared_tokens: Arc<Mutex<Vec<String>>>,
}

impl EmbeddedZenohRouter {
    /// Starts an in-process mutual-TLS (`enable_mtls: true`) Zenoh 1.x router on `bind_host:port`
    /// (`port == 0` picks a free ephemeral OS port).
    pub fn start_mtls(
        bind_host: &str,
        port: u16,
        ca_pem: &Path,
        router_cert_pem: &Path,
        router_key_pem: &Path,
    ) -> io::Result<Self> {
        for (label, p) in [
            ("ca_pem", ca_pem),
            ("router_cert_pem", router_cert_pem),
            ("router_key_pem", router_key_pem),
        ] {
            if !p.is_file() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Router {label} not found: {}", p.display()),
                ));
            }
        }
        let ca_b64 = B64.encode(std::fs::read(ca_pem)?);
        let cert_b64 = B64.encode(std::fs::read(router_cert_pem)?);
        let key_b64 = B64.encode(std::fs::read(router_key_pem)?);

        Self::open_with_port_retry("tls", bind_host, port, |bound_port, dual_v6| {
            let mut listen_eps = vec![format!("tls/{bind_host}:{bound_port}")];
            if dual_v6 {
                listen_eps.push(format!("tls/[::1]:{bound_port}"));
            }
            json!({
                "mode": "router",
                "listen": {
                    "endpoints": listen_eps
                },
                "connect": {
                    "endpoints": []
                },
                "scouting": {
                    "multicast": { "enabled": false },
                    "gossip": { "enabled": false }
                },
                "transport": {
                    "unicast": {
                        "qos": { "enabled": true }
                    },
                    "link": {
                        "tls": {
                            "root_ca_certificate_base64": ca_b64,
                            "listen_certificate_base64": cert_b64,
                            "listen_private_key_base64": key_b64,
                            "enable_mtls": true,
                            "verify_name_on_connect": false
                        }
                    }
                }
            })
        })
    }

    /// Starts an in-process plain TCP Zenoh 1.x router on `bind_host:port`.
    pub fn start_tcp(bind_host: &str, port: u16) -> io::Result<Self> {
        Self::open_with_port_retry("tcp", bind_host, port, |bound_port, dual_v6| {
            let mut listen_eps = vec![format!("tcp/{bind_host}:{bound_port}")];
            if dual_v6 {
                listen_eps.push(format!("tcp/[::1]:{bound_port}"));
            }
            json!({
                "mode": "router",
                "listen": {
                    "endpoints": listen_eps
                },
                "connect": {
                    "endpoints": []
                },
                "scouting": {
                    "multicast": { "enabled": false },
                    "gossip": { "enabled": false }
                }
            })
        })
    }

    #[allow(deprecated)]
    fn open_with_port_retry<F>(
        scheme: &str,
        bind_host: &str,
        requested_port: u16,
        mut make_cfg: F,
    ) -> io::Result<Self>
    where
        F: FnMut(u16, bool) -> serde_json::Value,
    {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let attempts = if requested_port == 0 { 5 } else { 1 };
        let mut last_err = None;

        for _ in 0..attempts {
            let actual_port = if requested_port == 0 {
                allocate_ephemeral_port(bind_host)?
            } else {
                requested_port
            };
            let dual_v6 = (bind_host == "127.0.0.1" || bind_host.eq_ignore_ascii_case("localhost"))
                && TcpListener::bind(("::1", actual_port)).is_ok();
            let cfg_val = make_cfg(actual_port, dual_v6);
            let json_str = serde_json::to_string(&cfg_val)
                .map_err(|e| io::Error::other(format!("Router config serialize failed: {e}")))?;
            let cfg = zenoh::Config::from_json5(&json_str).map_err(|e| {
                io::Error::new(io::ErrorKind::InvalidInput, format!("Router config error: {e}"))
            })?;

            match zenoh::open(cfg).wait() {
                Ok(session) => {
                    return Ok(Self::from_open_session(session, scheme, actual_port));
                }
                Err(e) => {
                    last_err = Some(io::Error::other(format!(
                        "Failed to start embedded Zenoh router on {scheme}/{bind_host}:{actual_port}: {e}"
                    )));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::other("Failed to start embedded Zenoh router")))
    }

    fn from_open_session(session: Session, scheme: &str, bound_port: u16) -> Self {
        let stopped = Arc::new(AtomicBool::new(false));
        let declared_tokens = Arc::new(Mutex::new(Vec::new()));
        let undeclared_tokens = Arc::new(Mutex::new(Vec::new()));

        if let Ok(live_sub) = session.liveliness().declare_subscriber("**").wait() {
            let stop_flag = Arc::clone(&stopped);
            let decl = Arc::clone(&declared_tokens);
            let undecl = Arc::clone(&undeclared_tokens);
            std::thread::Builder::new()
                .name("goat-crust-router-liveliness".into())
                .spawn(move || {
                    while !stop_flag.load(Ordering::Relaxed) {
                        match live_sub.recv_timeout(std::time::Duration::from_millis(100)) {
                            Ok(Some(sample)) => {
                                let key = sample.key_expr().as_str().to_string();
                                match sample.kind() {
                                    SampleKind::Put => decl.lock().unwrap().push(key),
                                    SampleKind::Delete => undecl.lock().unwrap().push(key),
                                }
                            }
                            Ok(None) => {}
                            Err(_) => break,
                        }
                    }
                })
                .ok();
        }

        Self {
            session: Some(session),
            scheme: scheme.to_string(),
            port: bound_port,
            stopped,
            declared_tokens,
            undeclared_tokens,
        }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn connect_endpoint(&self, host: &str) -> String {
        format!("{}/{host}:{}", self.scheme, self.port)
    }

    pub fn declared_tokens(&self) -> Vec<String> {
        self.declared_tokens.lock().unwrap().clone()
    }

    pub fn undeclared_tokens(&self) -> Vec<String> {
        self.undeclared_tokens.lock().unwrap().clone()
    }

    pub fn close(&mut self) {
        self.stopped.store(true, Ordering::Relaxed);
        if let Some(s) = self.session.take() {
            let _ = s.close().wait();
        }
    }
}

impl Drop for EmbeddedZenohRouter {
    fn drop(&mut self) {
        self.close();
    }
}

fn allocate_ephemeral_port(bind_host: &str) -> io::Result<u16> {
    let listener = TcpListener::bind((bind_host, 0))?;
    let port = listener.local_addr()?.port();
    drop(listener);
    Ok(port)
}
