pub mod bridge;
pub mod cf_edge;
pub mod config;
pub mod desync;
pub mod doh;
pub mod http;
pub mod proxy_tunnel;
pub mod selftest;
pub mod strategy;
pub mod zapret_helper;

pub use bridge::{LocalBridgeHandle, start_local_bridge};
pub use config::{
    DesyncStrategy, NetConfig, NetMode, NetTelemetry, NetTelemetrySnapshot, Zapret2HelperConfig,
    Zapret2Preset,
};
pub use http::{
    DEFAULT_USER_AGENT, HttpResponse, NetClient, TransportStream, classify_network_error,
    validate_api_relay_url, validate_doh_url, validate_proxy_url,
};
pub use selftest::{QuickSelftestResult, run_quick_selftest};
pub use strategy::{
    DiagnosticReport, DiagnosticStep, HostGroup, PersistedStrategyEntry, StrategyCache,
};

pub mod sc_cookies;
#[cfg(windows)]
pub(crate) mod winhttp_mut;
pub use sc_cookies::SoundCloudCookie;
