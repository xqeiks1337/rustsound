use crate::config::DesyncStrategy;
use crate::desync::DesyncTcpStream;
use anyhow::{Result, anyhow};
use bytes::Bytes;
use http_body_util::{BodyExt, Empty};
use hyper::Request;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use parking_lot::{Mutex, RwLock};
use rustls::pki_types::ServerName;
use serde::Deserialize;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_rustls::TlsConnector;

const STALE_FALLBACK_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const STALE_RETRY_GRACE: Duration = Duration::from_secs(30);
const STAGGER_BACKUP_DELAY: Duration = Duration::from_millis(300);

type InFlightTx = Arc<watch::Sender<Option<Result<Vec<IpAddr>, String>>>>;

#[derive(Clone)]
struct CachedDns {
    ips: Vec<IpAddr>,
    expires_at: Instant,
    stale_until: Instant,
}

#[derive(Deserialize)]
struct DohJsonResp {
    #[serde(rename = "Answer")]
    answer: Option<Vec<DohAnswer>>,
}

#[derive(Deserialize)]
struct DohAnswer {
    #[serde(rename = "type")]
    rtype: u16,
    data: String,
    #[serde(rename = "TTL")]
    ttl: Option<u64>,
}

struct DohEndpoint {
    name: &'static str,
    ip: IpAddr,
    sni: &'static str,
    host_header: &'static str,
    path_prefix: &'static str,
}

const DOH_ENDPOINTS: &[DohEndpoint] = &[
    DohEndpoint {
        name: "AdGuard DoH (94.140.14.14)",
        ip: IpAddr::V4(Ipv4Addr::new(94, 140, 14, 14)),
        sni: "dns.adguard-dns.com",
        host_header: "dns.adguard-dns.com",
        path_prefix: "/resolve?name=",
    },
    DohEndpoint {
        name: "Cloudflare DoH (1.1.1.1)",
        ip: IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)),
        sni: "cloudflare-dns.com",
        host_header: "cloudflare-dns.com",
        path_prefix: "/dns-query?name=",
    },
    DohEndpoint {
        name: "Google DoH (8.8.8.8)",
        ip: IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)),
        sni: "dns.google",
        host_header: "dns.google",
        path_prefix: "/resolve?name=",
    },
    DohEndpoint {
        name: "DNS.SB DoH (185.222.222.222)",
        ip: IpAddr::V4(Ipv4Addr::new(185, 222, 222, 222)),
        sni: "doh.dns.sb",
        host_header: "doh.dns.sb",
        path_prefix: "/dns-query?name=",
    },
    DohEndpoint {
        name: "Cloudflare Alt (1.0.0.1)",
        ip: IpAddr::V4(Ipv4Addr::new(1, 0, 0, 1)),
        sni: "cloudflare-dns.com",
        host_header: "cloudflare-dns.com",
        path_prefix: "/dns-query?name=",
    },
    DohEndpoint {
        name: "Quad9 DoH (9.9.9.9)",
        ip: IpAddr::V4(Ipv4Addr::new(9, 9, 9, 9)),
        sni: "dns.quad9.net",
        host_header: "dns.quad9.net",
        path_prefix: "/dns-query?name=",
    },
];

struct InFlightGuard<'a> {
    map: &'a Mutex<HashMap<String, InFlightTx>>,
    key: String,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        self.map.lock().remove(&self.key);
    }
}

/// Async DNS-over-HTTPS resolver with single-flight deduplication, preferred-provider staggered race,
/// and stale-while-revalidate fallback connecting by direct IP.
pub struct DohResolver {
    tls: TlsConnector,
    cache: RwLock<HashMap<String, CachedDns>>,
    in_flight: Mutex<HashMap<String, InFlightTx>>,
    last_provider: RwLock<String>,
    last_provider_idx: AtomicUsize,
}

impl DohResolver {
    pub fn new(tls_config: Arc<rustls::ClientConfig>) -> Self {
        Self {
            tls: TlsConnector::from(tls_config),
            cache: RwLock::new(HashMap::new()),
            in_flight: Mutex::new(HashMap::new()),
            last_provider: RwLock::new("AdGuard / Cloudflare DoH".to_string()),
            last_provider_idx: AtomicUsize::new(usize::MAX),
        }
    }

    pub fn last_provider(&self) -> String {
        self.last_provider.read().clone()
    }

    pub fn clear_cache(&self) {
        self.cache.write().clear();
    }

    fn fresh_cached(&self, key: &str) -> Option<Vec<IpAddr>> {
        let now = Instant::now();
        let cache = self.cache.read();
        let entry = cache.get(key)?;
        if entry.expires_at > now && !entry.ips.is_empty() {
            Some(entry.ips.clone())
        } else {
            None
        }
    }

    fn stale_cached(&self, key: &str) -> Option<Vec<IpAddr>> {
        let now = Instant::now();
        let cache = self.cache.read();
        let entry = cache.get(key)?;
        if entry.stale_until > now && !entry.ips.is_empty() {
            Some(entry.ips.clone())
        } else {
            None
        }
    }

    pub async fn resolve(
        &self,
        host: &str,
        use_doh: bool,
        desync: DesyncStrategy,
    ) -> Result<Vec<IpAddr>> {
        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(vec![ip]);
        }

        let key = host.to_ascii_lowercase();
        if let Some(ips) = self.fresh_cached(&key) {
            return Ok(ips);
        }

        // Single-flight deduplication: concurrent callers for the same hostname wait on one lookup.
        self.resolve_single_flight(&key, || async {
            self.resolve_network(host, &key, use_doh, desync).await
        })
        .await
    }

    async fn resolve_single_flight<F, Fut>(&self, key: &str, lookup: F) -> Result<Vec<IpAddr>>
    where
        F: Fn() -> Fut,
        Fut: std::future::Future<Output = Result<Vec<IpAddr>>>,
    {
        loop {
            if let Some(ips) = self.fresh_cached(key) {
                return Ok(ips);
            }

            let leader_tx = {
                let mut map = self.in_flight.lock();
                if let Some(existing_tx) = map.get(key) {
                    Err(existing_tx.subscribe())
                } else {
                    let (tx, _rx) = watch::channel(None);
                    let tx = Arc::new(tx);
                    map.insert(key.to_string(), tx.clone());
                    Ok(tx)
                }
            };

            match leader_tx {
                Ok(tx) => {
                    let _guard = InFlightGuard {
                        map: &self.in_flight,
                        key: key.to_string(),
                    };
                    let res = lookup().await;
                    let shared = match &res {
                        Ok(ips) => Ok(ips.clone()),
                        Err(e) => Err(e.to_string()),
                    };
                    let _ = tx.send(Some(shared));
                    return res;
                }
                Err(mut rx) => {
                    if let Ok(val) = rx.wait_for(|v| v.is_some()).await
                        && let Some(ref outcome) = *val
                    {
                        return outcome.clone().map_err(|msg| anyhow!("{msg}"));
                    }
                    // Leader was cancelled before publishing a result — retry cleanly.
                }
            }
        }
    }

    async fn resolve_network(
        &self,
        host: &str,
        key: &str,
        use_doh: bool,
        desync: DesyncStrategy,
    ) -> Result<Vec<IpAddr>> {
        let stale_fallback = self.stale_cached(key);

        if use_doh {
            let eff_desync = match desync {
                DesyncStrategy::Auto => DesyncStrategy::TlsRecordSplit,
                other => other,
            };

            let mut strategies = vec![DesyncStrategy::Disabled];
            if eff_desync != DesyncStrategy::Disabled {
                strategies.insert(0, eff_desync);
            }

            // Staggered race: launch the last known working provider immediately,
            // and delay backup providers by 300ms so healthy startups open ~1-2 TLS connections instead of 12.
            let preferred_idx = self.last_provider_idx.load(Ordering::Relaxed);
            let has_preferred = preferred_idx < DOH_ENDPOINTS.len();
            let mut set = JoinSet::new();
            for (ep_idx, ep) in DOH_ENDPOINTS.iter().enumerate() {
                let stagger = if has_preferred && ep_idx != preferred_idx {
                    STAGGER_BACKUP_DELAY
                } else {
                    Duration::ZERO
                };
                for &strat in &strategies {
                    let tls = self.tls.clone();
                    let domain = key.to_string();
                    set.spawn(async move {
                        if !stagger.is_zero() {
                            tokio::time::sleep(stagger).await;
                        }
                        let res = tokio::time::timeout(
                            Duration::from_secs(3),
                            query_endpoint(tls, ep, &domain, strat),
                        )
                        .await
                        .ok()?
                        .ok()?;
                        if res.0.is_empty() {
                            return None;
                        }
                        Some((ep_idx, ep.name, res.0, res.1))
                    });
                }
            }

            while let Some(joined) = set.join_next().await {
                if let Ok(Some((ep_idx, provider_name, ips, ttl))) = joined {
                    set.abort_all();
                    self.last_provider_idx.store(ep_idx, Ordering::Relaxed);
                    *self.last_provider.write() = provider_name.to_string();
                    let now = Instant::now();
                    self.cache.write().insert(
                        key.to_string(),
                        CachedDns {
                            ips: ips.clone(),
                            expires_at: now + Duration::from_secs(ttl.clamp(60, 1800)),
                            stale_until: now + STALE_FALLBACK_TTL,
                        },
                    );
                    return Ok(ips);
                }
            }
        }

        // System DNS fallback if all DoH endpoints are unreachable
        let sys_res =
            tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host((host, 443)))
                .await;
        if let Ok(Ok(iter)) = sys_res {
            let addrs: Vec<IpAddr> = iter.map(|sa| sa.ip()).collect();
            if !addrs.is_empty() {
                *self.last_provider.write() = "System DNS (fallback)".to_string();
                let now = Instant::now();
                self.cache.write().insert(
                    key.to_string(),
                    CachedDns {
                        ips: addrs.clone(),
                        expires_at: now + Duration::from_secs(120),
                        stale_until: now + STALE_FALLBACK_TTL,
                    },
                );
                return Ok(addrs);
            }
        }

        // Stale-while-revalidate fallback during temporary DNS outages
        if let Some(stale_ips) = stale_fallback {
            tracing::warn!("DNS lookup failed for {host}; serving stale cached IPs");
            let now = Instant::now();
            self.cache.write().insert(
                key.to_string(),
                CachedDns {
                    ips: stale_ips.clone(),
                    expires_at: now + STALE_RETRY_GRACE,
                    stale_until: now + STALE_FALLBACK_TTL,
                },
            );
            return Ok(stale_ips);
        }

        Err(anyhow!("Failed to resolve host {host}"))
    }
}

async fn query_endpoint(
    tls: TlsConnector,
    ep: &'static DohEndpoint,
    domain: &str,
    desync: DesyncStrategy,
) -> Result<(Vec<IpAddr>, u64)> {
    let addr = SocketAddr::new(ep.ip, 443);
    let tcp = TcpStream::connect(addr).await?;
    let wrapped = DesyncTcpStream::new(tcp, desync);
    let sni = ServerName::try_from(ep.sni.to_string()).map_err(|_| anyhow!("Invalid DoH SNI"))?;
    let tls_stream = tls.connect(sni, wrapped).await?;

    let (mut sender, conn) = http1::handshake(TokioIo::new(tls_stream)).await?;
    tokio::spawn(async move {
        let _ = conn.await;
    });

    let uri = format!("{}{}&type=A", ep.path_prefix, domain);
    let req = Request::builder()
        .method("GET")
        .uri(&uri)
        .header("Host", ep.host_header)
        .header("Accept", "application/dns-json")
        .header("User-Agent", concat!("Rustsound/", env!("CARGO_PKG_VERSION")))
        .body(Empty::<Bytes>::new())?;

    let resp = sender.send_request(req).await?;
    let body = resp.into_body().collect().await?.to_bytes();
    let parsed: DohJsonResp = serde_json::from_slice(&body)?;

    let mut ips = Vec::new();
    let mut min_ttl = 300u64;
    if let Some(answers) = parsed.answer {
        for ans in answers {
            if ans.rtype == 1
                && let Ok(ip) = ans.data.parse::<IpAddr>()
            {
                ips.push(ip);
                if let Some(t) = ans.ttl {
                    min_ttl = min_ttl.min(t);
                }
            }
        }
    }
    Ok((ips, min_ttl))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_resolver() -> Arc<DohResolver> {
        let roots = rustls::RootCertStore::empty();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls_cfg = Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        );
        Arc::new(DohResolver::new(tls_cfg))
    }

    #[tokio::test]
    async fn single_flight_deduplicates_concurrent_lookups() {
        let resolver = dummy_resolver();
        let calls = Arc::new(AtomicUsize::new(0));
        let mut set = JoinSet::new();
        for _ in 0..16 {
            let r = resolver.clone();
            let c = calls.clone();
            set.spawn(async move {
                r.resolve_single_flight("api-v2.soundcloud.com", || {
                    let c = c.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(60)).await;
                        Ok(vec![IpAddr::V4(Ipv4Addr::new(13, 35, 166, 94))])
                    }
                })
                .await
            });
        }
        while let Some(res) = set.join_next().await {
            let ips = res.unwrap().unwrap();
            assert_eq!(ips, vec![IpAddr::V4(Ipv4Addr::new(13, 35, 166, 94))]);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn stale_cache_fallback_serves_expired_ips_on_dns_failure() {
        let resolver = dummy_resolver();
        let stale_ip = IpAddr::V4(Ipv4Addr::new(18, 65, 229, 80));
        let past = Instant::now() - Duration::from_secs(10);
        resolver.cache.write().insert(
            "nonexistent.invalid".to_string(),
            CachedDns {
                ips: vec![stale_ip],
                expires_at: past,
                stale_until: Instant::now() + Duration::from_secs(3600),
            },
        );
        let ips = resolver
            .resolve("nonexistent.invalid", false, DesyncStrategy::Disabled)
            .await
            .expect("stale fallback must succeed when network DNS fails");
        assert_eq!(ips, vec![stale_ip]);
    }
}
