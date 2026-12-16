use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};

/// Operating mode of the `rc-net` networking core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NetMode {
    /// Automatic DPI bypass: DoH + CloudFront/CDN IP pool + multi-strategy TLS SNI desync auto-probe.
    #[default]
    AutoAntiBlock,
    /// Direct connection without DNS override or TLS fragmentation.
    Direct,
    /// Route all SoundCloud traffic through a user-provided SOCKS5 / HTTP proxy.
    UpstreamProxy,
}

/// User-space TLS ClientHello desync / fragmentation strategy (zero drivers, no admin privileges).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum DesyncStrategy {
    /// Automatically race all strategies per host group and cache the fastest working winner.
    #[default]
    Auto,
    /// RFC-compliant TLS Record Fragmentation: splits ClientHello into 2 valid TLS records through SNI midpoint + 14ms gap.
    TlsRecordSplit,
    /// Multi-record TLS fragmentation: 1-byte + 5-byte + SNI-midpoint + tail valid TLS records + 8ms gaps.
    TlsRecordMicro,
    /// Multi-record TLS fragmentation right across SNI boundaries & quarters with minimal jittered pauses.
    TlsSniMultiRecord,
    /// Single TLS record split across TCP segments at (2, sni_mid) with 20ms flush gap.
    SplitSni,
    /// Classic 1-byte TCP split + SNI split with 25ms flush gap.
    Split1Byte,
    /// Targeted SNI micro-fragmentation (TLS record split + small chunks across SNI range).
    MicroChunks(usize),
    /// Disabled (plain TLS).
    Disabled,
}

impl DesyncStrategy {
    pub fn title(self) -> &'static str {
        match self {
            Self::Auto => "Auto (Smart Probe)",
            Self::TlsRecordSplit => "TLS Record Split (SNI)",
            Self::TlsRecordMicro => "TLS Multi-Record (1+5+SNI)",
            Self::TlsSniMultiRecord => "TLS SNI Boundary Multi-Split",
            Self::SplitSni => "TCP Split SNI + Delay",
            Self::Split1Byte => "TCP 1-Byte Split + Delay",
            Self::MicroChunks(_) => "SNI Micro-Chunks",
            Self::Disabled => "Direct (No Desync)",
        }
    }

    /// Concrete strategies tested in order/parallel during Auto-Probe.
    pub fn all_probe_candidates() -> &'static [DesyncStrategy] {
        &[
            DesyncStrategy::TlsSniMultiRecord,
            DesyncStrategy::TlsRecordSplit,
            DesyncStrategy::TlsRecordMicro,
            DesyncStrategy::SplitSni,
            DesyncStrategy::Split1Byte,
            DesyncStrategy::Disabled,
        ]
    }
}

fn default_true() -> bool {
    true
}

/// Configuration for the `rc-net` networking core.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetConfig {
    #[serde(default)]
    pub mode: NetMode,
    #[serde(default)]
    pub desync: DesyncStrategy,
    #[serde(default = "default_true")]
    pub use_doh: bool,
    #[serde(default = "default_true")]
    pub use_cf_edge_pool: bool,
    /// Optional fallback proxy (`socks5://127.0.0.1:1080` or `http://host:port`).
    #[serde(default)]
    pub upstream_proxy: Option<String>,
    /// Optional lightweight metadata API relay (e.g. Cloudflare Worker).
    #[serde(default)]
    pub api_relay_base: Option<String>,
    /// Keep local SOCKS5/HTTP bridge running on 127.0.0.1 for external browser auth.
    #[serde(default)]
    pub keep_local_bridge_running: bool,
    #[serde(default = "default_bridge_port")]
    pub local_bridge_port: u16,
    /// Network timeout in seconds.
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    /// Automatically re-validate CDN IPs and DPI bypass strategies every 10 minutes.
    #[serde(default = "default_true")]
    pub auto_refresh_routes: bool,
    /// Data Saver mode (64–128 kbps): prefer compact Opus 64kbps streams for mobile hotspots.
    #[serde(default)]
    pub data_saver_mode: bool,
}

fn default_bridge_port() -> u16 {
    17890
}

fn default_timeout_secs() -> u64 {
    16
}

impl Default for NetConfig {
    fn default() -> Self {
        Self {
            mode: NetMode::AutoAntiBlock,
            desync: DesyncStrategy::Auto,
            use_doh: true,
            use_cf_edge_pool: true,
            upstream_proxy: None,
            api_relay_base: None,
            keep_local_bridge_running: false,
            local_bridge_port: 17890,
            timeout_secs: 16,
            auto_refresh_routes: true,
            data_saver_mode: false,
        }
    }
}

/// Live telemetry exposed to Settings and Status UI.
#[derive(Debug, Default)]
pub struct NetTelemetry {
    pub active_edge_ip: RwLock<Option<String>>,
    pub active_strategy: RwLock<String>,
    pub doh_provider: RwLock<String>,
    pub status_label: RwLock<String>,
    pub last_error: RwLock<Option<String>>,
    pub edge_latency_ms: AtomicU64,
    pub desync_active: AtomicBool,
    pub connected_ok: AtomicBool,
    pub requests_ok: AtomicU64,
    pub requests_err: AtomicU64,
    pub pool_hits: AtomicU64,
    pub bytes_rx: AtomicU64,
    pub bridge_port: AtomicU16,
}

#[derive(Debug, Clone)]
pub struct NetTelemetrySnapshot {
    pub active_edge_ip: Option<String>,
    pub active_strategy: String,
    pub doh_provider: String,
    pub status_label: String,
    pub last_error: Option<String>,
    pub edge_latency_ms: u64,
    pub desync_active: bool,
    pub connected_ok: bool,
    pub requests_ok: u64,
    pub requests_err: u64,
    pub pool_hits: u64,
    pub bytes_rx: u64,
    pub bridge_port: u16,
}

impl NetTelemetry {
    pub fn new() -> Self {
        Self {
            active_strategy: RwLock::new("Auto".to_string()),
            doh_provider: RwLock::new("Cloudflare / AdGuard / Google DoH".to_string()),
            status_label: RwLock::new("Initializing network core...".to_string()),
            ..Default::default()
        }
    }

    pub fn snapshot(&self) -> NetTelemetrySnapshot {
        NetTelemetrySnapshot {
            active_edge_ip: self.active_edge_ip.read().clone(),
            active_strategy: self.active_strategy.read().clone(),
            doh_provider: self.doh_provider.read().clone(),
            status_label: self.status_label.read().clone(),
            last_error: self.last_error.read().clone(),
            edge_latency_ms: self.edge_latency_ms.load(Ordering::Relaxed),
            desync_active: self.desync_active.load(Ordering::Relaxed),
            connected_ok: self.connected_ok.load(Ordering::Relaxed),
            requests_ok: self.requests_ok.load(Ordering::Relaxed),
            requests_err: self.requests_err.load(Ordering::Relaxed),
            pool_hits: self.pool_hits.load(Ordering::Relaxed),
            bytes_rx: self.bytes_rx.load(Ordering::Relaxed),
            bridge_port: self.bridge_port.load(Ordering::Relaxed),
        }
    }
}
