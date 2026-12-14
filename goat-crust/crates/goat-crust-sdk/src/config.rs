//! Connection, Transmitter, and Receiver configuration builders for GOAT Zenoh 1.x mTLS sessions.

use crate::formatter::{
    sanitize_anchor, sanitize_site, DEFAULT_ANCHOR, DEFAULT_SITE, DEFAULT_WEBRTC_TEMPLATE,
};
use crate::pkcs12::{
    extract_ca_pem_from_p12, extract_client_identity_pem_from_p12, probe_server_cert_chain_pem,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde_json::json;
use std::io;
use std::path::Path;
use zenoh::qos::{CongestionControl, Priority};

pub const DEFAULT_ENDPOINT: &str = "tls/127.0.0.1:7447";
pub const DEFAULT_HANDSHAKE_TIMEOUT_MS: u64 = 15_000;
pub const DEFAULT_LEASE_MS: u64 = 30_000;
pub const DEFAULT_KEYSTORE_PASSWORD: &str = "changeit";

pub const DEFAULT_VIDEO_KEY_EXPR: &str = "volatile/usareur-af/g6/stream/fmv/ts/v1/*";
pub const DEFAULT_KLV_KEY_EXPR: &str = "volatile/usareur-af/g6/stream/fmv/klv/v1/*";
pub const DEFAULT_TELEMETRY_JSON_KEY_EXPR: &str =
    "volatile/usareur-af/g6/stream/fmv/telemetry/v1/*";

/// Transport and mTLS connection configuration shared by `GoatCastTransmitter` and `GoatCastReceiver`.
#[derive(Debug, Clone)]
pub struct ZenohEndpointConfig {
    pub endpoint: String,
    pub root_ca_cert_path: String,
    pub client_cert_path: String,
    pub client_key_path: String,
    pub keystore_password: String,
    pub verify_hostname: bool,
    pub trust_server_cert: bool,
    pub handshake_timeout_ms: u64,
    pub lease_ms: u64,
}

impl Default for ZenohEndpointConfig {
    fn default() -> Self {
        Self {
            endpoint: DEFAULT_ENDPOINT.to_string(),
            root_ca_cert_path: String::new(),
            client_cert_path: String::new(),
            client_key_path: String::new(),
            keystore_password: DEFAULT_KEYSTORE_PASSWORD.to_string(),
            verify_hostname: false,
            trust_server_cert: false,
            handshake_timeout_ms: DEFAULT_HANDSHAKE_TIMEOUT_MS,
            lease_ms: DEFAULT_LEASE_MS,
        }
    }
}

impl ZenohEndpointConfig {
    pub fn builder() -> ZenohEndpointConfigBuilder {
        ZenohEndpointConfigBuilder::default()
    }

    /// Normalizes `tls://host:port` or `tls/host:port` into `(scheme, host, port, zenoh_locator)`.
    pub fn parse_locator(&self) -> io::Result<(String, String, u16, String)> {
        let ep = self.endpoint.trim();
        let (scheme_raw, rest) = if let Some(idx) = ep.find("://") {
            (&ep[..idx], &ep[idx + 3..])
        } else if let Some(idx) = ep.find('/') {
            (&ep[..idx], &ep[idx + 1..])
        } else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Endpoint must be scheme/host:port or scheme://host:port: {ep}"),
            ));
        };

        let scheme = scheme_raw.to_ascii_lowercase();
        let (host_port, path_suffix) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        let colon = host_port.rfind(':').ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Endpoint must contain host:port: {ep}"),
            )
        })?;
        let host = host_port[..colon].trim();
        if host.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Host missing from endpoint: {ep}"),
            ));
        }
        let port: u16 = host_port[colon + 1..].parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Invalid port in endpoint: {ep}"),
            )
        })?;
        if port == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Port out of range in endpoint: {ep}"),
            ));
        }

        let zenoh_proto = match scheme.as_str() {
            "tcp" | "tls" | "ws" | "quic" => scheme.as_str(),
            // Zenoh uses `ws` with TLS params or `tls`
            "wss" => "ws",
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Unsupported endpoint scheme '{other}'; expected tls, tcp, ws, or wss"),
                ))
            }
        };
        let locator = format!("{zenoh_proto}/{host}:{port}{path_suffix}");
        Ok((scheme, host.to_string(), port, locator))
    }

    /// Builds a `zenoh::Config` in `"client"` mode with full mTLS (`PEM` or `.p12`) and timeout settings.
    #[allow(deprecated)]
    pub fn build_zenoh_client_config(&self) -> io::Result<zenoh::Config> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (scheme, host, port, locator) = self.parse_locator()?;
        let is_tls = scheme == "tls" || scheme == "wss" || scheme == "quic";

        let timeout_ms = self.handshake_timeout_ms.max(500);
        let lease_ms = self.lease_ms.max(2_000);

        let mut cfg_json = json!({
            "mode": "client",
            "connect": {
                "timeout_ms": timeout_ms,
                "endpoints": [locator],
                "exit_on_failure": false,
                "retry": {
                    "period_init_ms": 250,
                    "period_max_ms": 1000,
                    "period_increase_factor": 2
                }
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
                    "tx": {
                        "lease": lease_ms
                    }
                }
            }
        });

        if is_tls {
            let mut tls_map = serde_json::Map::new();
            let verify_name = if self.trust_server_cert {
                false
            } else {
                self.verify_hostname
            };
            tls_map.insert("verify_name_on_connect".into(), json!(verify_name));

            // 1. Server Root CA (or captured server chain when trust_server_cert == true and no CA is given)
            if !self.root_ca_cert_path.trim().is_empty() {
                let ca_path = require_readable(&self.root_ca_cert_path, "root_ca_cert_path")?;
                let pem_bytes = if is_pkcs12(&ca_path) {
                    extract_ca_pem_from_p12(&ca_path, &self.keystore_password)?.into_bytes()
                } else {
                    std::fs::read(&ca_path)?
                };
                tls_map.insert(
                    "root_ca_certificate_base64".into(),
                    json!(B64.encode(&pem_bytes)),
                );
            } else if self.trust_server_cert {
                let captured_pem = probe_server_cert_chain_pem(&host, port, timeout_ms)?;
                tls_map.insert(
                    "root_ca_certificate_base64".into(),
                    json!(B64.encode(captured_pem.as_bytes())),
                );
            }

            // 2. Client mTLS certificate & private key
            let has_cert = !self.client_cert_path.trim().is_empty();
            let has_key = !self.client_key_path.trim().is_empty();
            if has_cert && has_key {
                let cert_p = require_readable(&self.client_cert_path, "client_cert_path")?;
                let key_p = require_readable(&self.client_key_path, "client_key_path")?;
                let (c_bytes, k_bytes) = if is_pkcs12(&cert_p) && cert_p == key_p {
                    let (c_pem, k_pem) =
                        extract_client_identity_pem_from_p12(&cert_p, &self.keystore_password)?;
                    (c_pem.into_bytes(), k_pem.into_bytes())
                } else {
                    (std::fs::read(&cert_p)?, std::fs::read(&key_p)?)
                };
                tls_map.insert("enable_mtls".into(), json!(true));
                tls_map.insert(
                    "connect_certificate_base64".into(),
                    json!(B64.encode(&c_bytes)),
                );
                tls_map.insert(
                    "connect_private_key_base64".into(),
                    json!(B64.encode(&k_bytes)),
                );
            } else if has_cert || has_key {
                let single = if has_cert {
                    &self.client_cert_path
                } else {
                    &self.client_key_path
                };
                let p = require_readable(single, "client_pkcs12_path")?;
                if is_pkcs12(&p) {
                    let (c_pem, k_pem) =
                        extract_client_identity_pem_from_p12(&p, &self.keystore_password)?;
                    tls_map.insert("enable_mtls".into(), json!(true));
                    tls_map.insert(
                        "connect_certificate_base64".into(),
                        json!(B64.encode(c_pem.as_bytes())),
                    );
                    tls_map.insert(
                        "connect_private_key_base64".into(),
                        json!(B64.encode(k_pem.as_bytes())),
                    );
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!("PEM mTLS requires both client_cert_path and client_key_path; got only {single}"),
                    ));
                }
            } else {
                tls_map.insert("enable_mtls".into(), json!(false));
            }

            cfg_json["transport"]["link"]["tls"] = serde_json::Value::Object(tls_map);
        }

        let json_str = serde_json::to_string(&cfg_json)
            .map_err(|e| io::Error::other(format!("Zenoh config serialize failed: {e}")))?;
        zenoh::Config::from_json5(&json_str)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, format!("Invalid Zenoh config: {e}")))
    }
}

#[derive(Debug, Clone, Default)]
pub struct ZenohEndpointConfigBuilder {
    cfg: ZenohEndpointConfig,
}

impl ZenohEndpointConfigBuilder {
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        let s = endpoint.into();
        if !s.trim().is_empty() {
            self.cfg.endpoint = s.trim().to_string();
        }
        self
    }

    pub fn root_ca_cert_path(mut self, path: impl Into<String>) -> Self {
        self.cfg.root_ca_cert_path = path.into().trim().to_string();
        self
    }

    pub fn client_cert_path(mut self, path: impl Into<String>) -> Self {
        self.cfg.client_cert_path = path.into().trim().to_string();
        self
    }

    pub fn client_key_path(mut self, path: impl Into<String>) -> Self {
        self.cfg.client_key_path = path.into().trim().to_string();
        self
    }

    pub fn keystore_password(mut self, pwd: impl Into<String>) -> Self {
        self.cfg.keystore_password = pwd.into();
        self
    }

    pub fn verify_hostname(mut self, v: bool) -> Self {
        self.cfg.verify_hostname = v;
        self
    }

    pub fn trust_server_cert(mut self, v: bool) -> Self {
        self.cfg.trust_server_cert = v;
        self
    }

    pub fn handshake_timeout_ms(mut self, ms: u64) -> Self {
        if ms > 0 {
            self.cfg.handshake_timeout_ms = ms;
        }
        self
    }

    pub fn lease_ms(mut self, ms: u64) -> Self {
        if ms > 0 {
            self.cfg.lease_ms = ms;
        }
        self
    }

    pub fn build(self) -> ZenohEndpointConfig {
        self.cfg
    }
}

#[derive(Debug, Clone)]
pub struct GoatTransmitterConfig {
    pub zenoh: ZenohEndpointConfig,
    pub anchor: String,
    pub site: String,
    pub uas_id_override: String,
    pub qos_priority: Priority,
    pub congestion_control: CongestionControl,

    pub publish_presence: bool,
    pub publish_cop_state: bool,
    pub state_rate_hz: f64,
    pub publish_volatile_telemetry: bool,
    pub telemetry_rate_hz: f64,
    pub publish_volatile_raw_klv: bool,
    pub publish_volatile_raw_ts: bool,
    pub publish_volatile_ts_idr: bool,
    pub publish_feed_catalog: bool,

    pub webrtc_path_template: String,
    pub stanag_udp_uri: String,
    pub auto_reconnect: bool,
}

impl Default for GoatTransmitterConfig {
    fn default() -> Self {
        Self {
            zenoh: ZenohEndpointConfig::default(),
            anchor: DEFAULT_ANCHOR.to_string(),
            site: DEFAULT_SITE.to_string(),
            uas_id_override: String::new(),
            qos_priority: Priority::Data,
            congestion_control: CongestionControl::Drop,
            publish_presence: true,
            publish_cop_state: true,
            state_rate_hz: 5.0,
            publish_volatile_telemetry: true,
            telemetry_rate_hz: 30.0,
            publish_volatile_raw_klv: true,
            publish_volatile_raw_ts: true,
            publish_volatile_ts_idr: false,
            publish_feed_catalog: false,
            webrtc_path_template: DEFAULT_WEBRTC_TEMPLATE.to_string(),
            stanag_udp_uri: String::new(),
            auto_reconnect: true,
        }
    }
}

impl GoatTransmitterConfig {
    pub fn builder() -> GoatTransmitterConfigBuilder {
        GoatTransmitterConfigBuilder::default()
    }
}

#[derive(Debug, Clone, Default)]
pub struct GoatTransmitterConfigBuilder {
    cfg: GoatTransmitterConfig,
}

impl GoatTransmitterConfigBuilder {
    pub fn zenoh(mut self, zenoh: ZenohEndpointConfig) -> Self {
        self.cfg.zenoh = zenoh;
        self
    }
    pub fn anchor(mut self, anchor: impl Into<String>) -> Self {
        self.cfg.anchor = sanitize_anchor(&anchor.into());
        self
    }
    pub fn site(mut self, site: impl Into<String>) -> Self {
        self.cfg.site = sanitize_site(&site.into());
        self
    }
    pub fn uas_id_override(mut self, id: impl Into<String>) -> Self {
        self.cfg.uas_id_override = id.into().trim().to_string();
        self
    }
    pub fn qos_priority(mut self, p: Priority) -> Self {
        self.cfg.qos_priority = p;
        self
    }
    pub fn congestion_control(mut self, cc: CongestionControl) -> Self {
        self.cfg.congestion_control = cc;
        self
    }
    pub fn publish_presence(mut self, v: bool) -> Self {
        self.cfg.publish_presence = v;
        self
    }
    pub fn publish_cop_state(mut self, v: bool) -> Self {
        self.cfg.publish_cop_state = v;
        self
    }
    pub fn state_rate_hz(mut self, hz: f64) -> Self {
        if hz.is_finite() {
            self.cfg.state_rate_hz = hz.clamp(0.2, 30.0);
        }
        self
    }
    pub fn publish_volatile_telemetry(mut self, v: bool) -> Self {
        self.cfg.publish_volatile_telemetry = v;
        self
    }
    pub fn telemetry_rate_hz(mut self, hz: f64) -> Self {
        if hz.is_finite() {
            self.cfg.telemetry_rate_hz = hz.clamp(1.0, 120.0);
        }
        self
    }
    pub fn publish_volatile_raw_klv(mut self, v: bool) -> Self {
        self.cfg.publish_volatile_raw_klv = v;
        self
    }
    pub fn publish_volatile_raw_ts(mut self, v: bool) -> Self {
        self.cfg.publish_volatile_raw_ts = v;
        self
    }
    pub fn publish_volatile_ts_idr(mut self, v: bool) -> Self {
        self.cfg.publish_volatile_ts_idr = v;
        self
    }
    pub fn publish_feed_catalog(mut self, v: bool) -> Self {
        self.cfg.publish_feed_catalog = v;
        self
    }
    pub fn webrtc_path_template(mut self, tpl: impl Into<String>) -> Self {
        let s = tpl.into();
        if !s.trim().is_empty() {
            self.cfg.webrtc_path_template = s.trim().to_string();
        }
        self
    }
    pub fn stanag_udp_uri(mut self, uri: impl Into<String>) -> Self {
        self.cfg.stanag_udp_uri = uri.into().trim().to_string();
        self
    }
    pub fn auto_reconnect(mut self, v: bool) -> Self {
        self.cfg.auto_reconnect = v;
        self
    }
    pub fn build(self) -> GoatTransmitterConfig {
        self.cfg
    }
}

#[derive(Debug, Clone)]
pub struct GoatReceiverConfig {
    pub zenoh: ZenohEndpointConfig,
    pub video_key_expr: String,
    pub subscribe_companion_klv: bool,
    pub klv_key_expr: String,
    pub subscribe_telemetry_json: bool,
    pub telemetry_json_key_expr: String,
    pub terrain_ray_cast_fallback: bool,
    pub decode_video_frames: bool,
    pub auto_reconnect: bool,
}

impl Default for GoatReceiverConfig {
    fn default() -> Self {
        Self {
            zenoh: ZenohEndpointConfig::default(),
            video_key_expr: DEFAULT_VIDEO_KEY_EXPR.to_string(),
            subscribe_companion_klv: true,
            klv_key_expr: DEFAULT_KLV_KEY_EXPR.to_string(),
            subscribe_telemetry_json: false,
            telemetry_json_key_expr: DEFAULT_TELEMETRY_JSON_KEY_EXPR.to_string(),
            terrain_ray_cast_fallback: true,
            decode_video_frames: false,
            auto_reconnect: true,
        }
    }
}

impl GoatReceiverConfig {
    pub fn builder() -> GoatReceiverConfigBuilder {
        GoatReceiverConfigBuilder::default()
    }
}

#[derive(Debug, Clone, Default)]
pub struct GoatReceiverConfigBuilder {
    cfg: GoatReceiverConfig,
}

impl GoatReceiverConfigBuilder {
    pub fn zenoh(mut self, zenoh: ZenohEndpointConfig) -> Self {
        self.cfg.zenoh = zenoh;
        self
    }
    pub fn video_key_expr(mut self, expr: impl Into<String>) -> Self {
        let s = expr.into();
        if !s.trim().is_empty() {
            self.cfg.video_key_expr = s.trim().to_string();
        }
        self
    }
    pub fn subscribe_companion_klv(mut self, v: bool) -> Self {
        self.cfg.subscribe_companion_klv = v;
        self
    }
    pub fn klv_key_expr(mut self, expr: impl Into<String>) -> Self {
        let s = expr.into();
        if !s.trim().is_empty() {
            self.cfg.klv_key_expr = s.trim().to_string();
        }
        self
    }
    pub fn subscribe_telemetry_json(mut self, v: bool) -> Self {
        self.cfg.subscribe_telemetry_json = v;
        self
    }
    pub fn telemetry_json_key_expr(mut self, expr: impl Into<String>) -> Self {
        let s = expr.into();
        if !s.trim().is_empty() {
            self.cfg.telemetry_json_key_expr = s.trim().to_string();
        }
        self
    }
    pub fn terrain_ray_cast_fallback(mut self, v: bool) -> Self {
        self.cfg.terrain_ray_cast_fallback = v;
        self
    }
    pub fn decode_video_frames(mut self, v: bool) -> Self {
        self.cfg.decode_video_frames = v;
        self
    }
    pub fn auto_reconnect(mut self, v: bool) -> Self {
        self.cfg.auto_reconnect = v;
        self
    }
    pub fn build(self) -> GoatReceiverConfig {
        self.cfg
    }
}

fn require_readable(path_str: &str, arg_name: &str) -> io::Result<std::path::PathBuf> {
    let p = Path::new(path_str.trim()).to_path_buf();
    if !p.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{arg_name} not readable: {path_str}"),
        ));
    }
    Ok(p)
}

fn is_pkcs12(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("p12") || e.eq_ignore_ascii_case("pfx"))
}
