use crate::config::DesyncStrategy;
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Logical host groups because SoundCloud API, CloudFront audio CDN, and third-party
/// media CDNs often behave differently under ISP DPI rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HostGroup {
    Api,
    Website,
    WebAssets,
    CloudFrontCdn,
    MediaCdn,
    Lyrics,
    Other,
}

impl HostGroup {
    pub fn from_host(host: &str) -> Self {
        let h = host.to_ascii_lowercase();
        if h == "api-v2.soundcloud.com" {
            Self::Api
        } else if matches!(
            h.as_str(),
            "soundcloud.com"
                | "www.soundcloud.com"
                | "m.soundcloud.com"
                | "on.soundcloud.com"
                | "secure.soundcloud.com"
                | "api-auth.soundcloud.com"
        ) {
            Self::Website
        } else if h == "a-v2.sndcdn.com" {
            Self::WebAssets
        } else if h.starts_with("cf-") || h == "i1.sndcdn.com" || h == "wis.sndcdn.com" {
            Self::CloudFrontCdn
        } else if h.ends_with(".sndcdn.com") || h.ends_with(".soundcloud.cloud") {
            Self::MediaCdn
        } else if h.contains("lrclib.net")
            || h.contains("lyrics.ovh")
            || h.contains("genius.com")
            || h.contains("itunes.apple.com")
            || h.contains("api.deezer.com")
            || h.contains("musicbrainz.org")
            || h.contains("music.163.com")
            || h.contains("huggingface.co")
            || h.contains("hf.co")
            || h.contains("hf-mirror.com")
            || h.contains("github.com")
            || h.contains("githubusercontent.com")
        {
            Self::Lyrics
        } else {
            Self::Other
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Api => "API",
            Self::Website => "Website",
            Self::WebAssets => "Web assets",
            Self::CloudFrontCdn => "CloudFront CDN",
            Self::MediaCdn => "Media CDN",
            Self::Lyrics => "Lyrics",
            Self::Other => "Other",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WinningRoute {
    pub strategy: DesyncStrategy,
    pub preferred_ip: Option<IpAddr>,
    pub latency_ms: u64,
    pub updated_at: Instant,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedStrategyEntry {
    pub group: HostGroup,
    pub strategy: DesyncStrategy,
    pub preferred_ip: Option<String>,
    pub latency_ms: u64,
}

/// Caches the winning DPI-bypass strategy + IP per `(network_profile, host_group)` with automatic
/// 10-minute expiration, EWMA RTT smoothing, and negative IP cooldowns for broken CDN edges.
pub struct StrategyCache {
    entries: RwLock<HashMap<(String, HostGroup), WinningRoute>>,
    ip_cooldowns: RwLock<HashMap<IpAddr, (u32, Instant)>>,
    active_profile: RwLock<String>,
    ttl: Duration,
}

impl Default for StrategyCache {
    fn default() -> Self {
        Self::new(Duration::from_secs(600))
    }
}

impl StrategyCache {
    pub fn new(ttl: Duration) -> Self {
        Self {
            entries: RwLock::new(HashMap::new()),
            ip_cooldowns: RwLock::new(HashMap::new()),
            active_profile: RwLock::new("default".to_string()),
            ttl,
        }
    }

    pub fn set_network_profile(&self, profile: impl Into<String>) {
        let next = profile.into();
        let clean = if next.trim().is_empty() {
            "default".to_string()
        } else {
            next.trim().to_string()
        };
        *self.active_profile.write() = clean;
    }

    pub fn network_profile(&self) -> String {
        self.active_profile.read().clone()
    }

    pub fn record_ip_failure(&self, ip: IpAddr) {
        let mut guard = self.ip_cooldowns.write();
        let (fails, _) = guard.get(&ip).copied().unwrap_or((0, Instant::now()));
        let next_fails = fails.saturating_add(1);
        let backoff_secs = (30u64 * (1u64 << next_fails.min(3))).min(300);
        guard.insert(ip, (next_fails, Instant::now() + Duration::from_secs(backoff_secs)));
    }

    pub fn record_ip_success(&self, ip: IpAddr) {
        self.ip_cooldowns.write().remove(&ip);
    }

    pub fn is_ip_cooled_down(&self, ip: IpAddr) -> bool {
        let now = Instant::now();
        let guard = self.ip_cooldowns.read();
        guard.get(&ip).is_some_and(|(_, until)| now < *until)
    }

    pub fn get(&self, group: HostGroup) -> Option<WinningRoute> {
        let profile = self.network_profile();
        let guard = self.entries.read();
        guard.get(&(profile, group)).and_then(|entry| {
            if entry.updated_at.elapsed() < self.ttl {
                Some(entry.clone())
            } else {
                None
            }
        })
    }

    pub fn record(
        &self,
        group: HostGroup,
        strategy: DesyncStrategy,
        preferred_ip: Option<IpAddr>,
        latency_ms: u64,
    ) {
        let profile = self.network_profile();
        let mut guard = self.entries.write();
        let ewma_ms = guard
            .get(&(profile.clone(), group))
            .filter(|prev| prev.strategy == strategy && prev.updated_at.elapsed() < self.ttl)
            .map(|prev| (prev.latency_ms * 7 + latency_ms * 3) / 10)
            .unwrap_or(latency_ms);
        if let Some(ip) = preferred_ip {
            self.ip_cooldowns.write().remove(&ip);
        }
        guard.insert(
            (profile, group),
            WinningRoute {
                strategy,
                preferred_ip,
                latency_ms: ewma_ms,
                updated_at: Instant::now(),
            },
        );
    }

    pub fn invalidate(&self, group: HostGroup) {
        let profile = self.network_profile();
        self.entries.write().remove(&(profile, group));
    }

    pub fn clear(&self) {
        self.entries.write().clear();
        self.ip_cooldowns.write().clear();
    }

    pub fn export_persisted(&self) -> Vec<PersistedStrategyEntry> {
        let profile = self.network_profile();
        self.entries
            .read()
            .iter()
            .filter(|((p, _), _)| *p == profile)
            .map(|(&(_, group), route)| PersistedStrategyEntry {
                group,
                strategy: route.strategy,
                preferred_ip: route.preferred_ip.map(|ip| ip.to_string()),
                latency_ms: route.latency_ms,
            })
            .collect()
    }

    pub fn import_persisted(&self, entries: &[PersistedStrategyEntry]) {
        let profile = self.network_profile();
        let mut guard = self.entries.write();
        for e in entries {
            guard.insert(
                (profile.clone(), e.group),
                WinningRoute {
                    strategy: e.strategy,
                    preferred_ip: e.preferred_ip.as_deref().and_then(|s| s.parse().ok()),
                    latency_ms: e.latency_ms,
                    updated_at: Instant::now(),
                },
            );
        }
    }
}

/// One step in the interactive "Check Connection" diagnostic report.
#[derive(Debug, Clone)]
pub struct DiagnosticStep {
    pub name: String,
    pub ok: bool,
    pub latency_ms: u64,
    pub detail: String,
    pub stage: String,
    pub host: String,
    pub route: String,
    pub attempts: u32,
    pub error_category: Option<String>,
}

/// Full result of running step-by-step connection diagnostics (DoH -> TCP -> TLS -> HTTP).
#[derive(Debug, Clone)]
pub struct DiagnosticReport {
    pub overall_ok: bool,
    pub doh_ok: bool,
    pub api_ok: bool,
    pub audio_cdn_ok: bool,
    pub website_ok: bool,
    pub assets_ok: bool,
    pub ip_block_suspected: bool,
    pub doh_provider: String,
    pub active_strategy: String,
    pub cf_edge_ip: Option<String>,
    pub cf_edge_ping_ms: Option<u64>,
    pub doh_latency_ms: u64,
    pub api_latency_ms: u64,
    pub cdn_latency_ms: u64,
    pub website_latency_ms: u64,
    pub assets_latency_ms: u64,
    pub steps: Vec<DiagnosticStep>,
    pub recommendation: String,
}

#[cfg(test)]
mod auth_route_tests {
    use super::*;

    #[test]
    fn bootstrap_routes_do_not_share_api_or_audio_groups() {
        assert_eq!(HostGroup::from_host("soundcloud.com"), HostGroup::Website);
        assert_eq!(
            HostGroup::from_host("api-v2.soundcloud.com"),
            HostGroup::Api
        );
        assert_eq!(
            HostGroup::from_host("a-v2.sndcdn.com"),
            HostGroup::WebAssets
        );
        assert_eq!(
            HostGroup::from_host("cf-media.sndcdn.com"),
            HostGroup::CloudFrontCdn
        );
    }
}
