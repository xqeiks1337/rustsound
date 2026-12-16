use crate::config::DesyncStrategy;
use crate::desync::DesyncTcpStream;
use parking_lot::RwLock;
use rustls::pki_types::ServerName;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinSet;
use tokio_rustls::TlsConnector;

/// Hosts eligible for the shared CloudFront IP pool. Website/login and JS
/// assets intentionally use their own DNS results, not API/audio pool IPs.
pub fn is_cloudfront_soundcloud_host(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    h == "api-v2.soundcloud.com"
        || h == "i1.sndcdn.com"
        || h == "wis.sndcdn.com"
        || h.starts_with("cf-")
}

/// Diverse Anycast nodes across distinct Amazon CloudFront IPv4 prefixes.
pub const CLOUDFRONT_ANYCAST_POOL: &[Ipv4Addr] = &[
    Ipv4Addr::new(13, 35, 166, 94),
    Ipv4Addr::new(18, 65, 229, 80),
    Ipv4Addr::new(18, 160, 200, 72),
    Ipv4Addr::new(18, 244, 102, 18),
    Ipv4Addr::new(52, 85, 132, 42),
    Ipv4Addr::new(54, 192, 18, 91),
    Ipv4Addr::new(65, 8, 248, 33),
    Ipv4Addr::new(99, 86, 4, 88),
    Ipv4Addr::new(108, 138, 85, 55),
    Ipv4Addr::new(108, 156, 201, 41),
    Ipv4Addr::new(143, 204, 101, 77),
    Ipv4Addr::new(18, 154, 144, 62),
];

#[derive(Clone, Debug)]
pub struct EdgeProbeResult {
    pub ip: IpAddr,
    pub strategy: DesyncStrategy,
    pub latency_ms: u64,
}

const BAD_EDGE_TTL: Duration = Duration::from_secs(180);
const BEST_EDGE_TTL: Duration = Duration::from_secs(600);

#[derive(Default)]
struct EdgeState {
    best_edge: Option<(EdgeProbeResult, Instant)>,
    bad_edges: HashMap<IpAddr, Instant>,
}

impl EdgeState {
    fn is_bad_locked(&self, ip: IpAddr) -> bool {
        self.bad_edges
            .get(&ip)
            .is_some_and(|ts| ts.elapsed() < BAD_EDGE_TTL)
    }

    fn prune_expired_bad(&mut self) {
        self.bad_edges.retain(|_, ts| ts.elapsed() < BAD_EDGE_TTL);
    }
}

/// Pool & cache of fastest clean CloudFront Anycast edges for SoundCloud.
pub struct CloudFrontEdgePool {
    tls: TlsConnector,
    state: RwLock<EdgeState>,
}

impl CloudFrontEdgePool {
    pub fn new(tls_config: Arc<rustls::ClientConfig>) -> Self {
        Self {
            tls: TlsConnector::from(tls_config),
            state: RwLock::new(EdgeState::default()),
        }
    }

    pub fn cached_edge(&self) -> Option<EdgeProbeResult> {
        let state = self.state.read();
        if let Some((res, ts)) = state.best_edge.as_ref()
            && ts.elapsed() < BEST_EDGE_TTL
            && !state.is_bad_locked(res.ip)
        {
            return Some(res.clone());
        }
        None
    }

    pub fn record_winner(&self, res: EdgeProbeResult) {
        let mut state = self.state.write();
        state.bad_edges.remove(&res.ip);
        state.best_edge = Some((res, Instant::now()));
    }

    pub fn mark_bad(&self, ip: IpAddr) {
        let mut state = self.state.write();
        state.prune_expired_bad();
        state.bad_edges.insert(ip, Instant::now());
        if let Some((res, _)) = state.best_edge.as_ref()
            && res.ip == ip
        {
            state.best_edge = None;
        }
    }

    pub fn clear(&self) {
        let mut state = self.state.write();
        state.best_edge = None;
        state.bad_edges.clear();
    }

    pub fn is_marked_bad(&self, ip: IpAddr) -> bool {
        self.state.read().is_bad_locked(ip)
    }

    pub fn candidate_ips(&self, doh_candidates: &[IpAddr]) -> Vec<IpAddr> {
        let state = self.state.read();
        let mut candidates: Vec<IpAddr> = Vec::with_capacity(doh_candidates.len() + 12);
        // Берём максимум 2 DoH IP в начало, чтобы одна заблокированная /24-подсеть (вроде 52.84.150.x)
        // не вытесняла разнообразные CloudFront Anycast-префиксы из гонки стратегий.
        for &ip in doh_candidates.iter().take(2) {
            if !state.is_bad_locked(ip) && !candidates.contains(&ip) {
                candidates.push(ip);
            }
        }
        for &ip4 in CLOUDFRONT_ANYCAST_POOL {
            let ip = IpAddr::V4(ip4);
            if !state.is_bad_locked(ip) && !candidates.contains(&ip) {
                candidates.push(ip);
            }
        }
        for &ip in doh_candidates.iter().skip(2) {
            if !state.is_bad_locked(ip) && !candidates.contains(&ip) {
                candidates.push(ip);
            }
        }
        candidates
    }

    /// Parallel Happy-Eyeballs race across DoH + CloudFront IPs and DPI bypass strategies.
    /// Verifies both TLS handshake AND a minimal HTTP response to catch post-handshake DPI resets.
    pub async fn probe_best_edge(
        &self,
        doh_candidates: &[IpAddr],
        sni_host: &str,
        desync: DesyncStrategy,
    ) -> Option<EdgeProbeResult> {
        if let Some(cached) = self.cached_edge()
            && (desync == DesyncStrategy::Auto || cached.strategy == desync)
        {
            return Some(cached);
        }

        let candidates = self.candidate_ips(doh_candidates);
        let strategies: Vec<DesyncStrategy> = match desync {
            DesyncStrategy::Auto => DesyncStrategy::all_probe_candidates().to_vec(),
            fixed => vec![fixed],
        };

        let mut set = JoinSet::new();
        let mut pairs = Vec::new();
        if strategies.len() == 1 {
            for ip in candidates.into_iter().take(10) {
                pairs.push((ip, strategies[0]));
            }
        } else {
            // Interleave strategies across diverse IPs so every strategy gets tested rapidly.
            for (idx, &strat) in strategies.iter().enumerate() {
                if let Some(&ip) = candidates.get(idx % candidates.len().max(1)) {
                    pairs.push((ip, strat));
                }
                if let Some(&ip2) = candidates.get((idx + 2) % candidates.len().max(1))
                    && ip2 != candidates[idx % candidates.len().max(1)]
                {
                    pairs.push((ip2, strat));
                }
            }
        }

        for (ip, strat) in pairs.into_iter().take(14) {
            let tls = self.tls.clone();
            let sni = sni_host.to_string();
            set.spawn(async move {
                let start = Instant::now();
                let addr = SocketAddr::new(ip, 443);
                let tcp =
                    tokio::time::timeout(Duration::from_millis(2200), TcpStream::connect(addr))
                        .await
                        .ok()?
                        .ok()?;
                let desync_stream = DesyncTcpStream::new(tcp, strat);
                let server_name = ServerName::try_from(sni.clone()).ok()?;
                let mut tls_stream = tokio::time::timeout(
                    Duration::from_millis(2800),
                    tls.connect(server_name, desync_stream),
                )
                .await
                .ok()?
                .ok()?;

                // Verify minimal HTTP response over TLS to detect post-handshake DPI resets/drops.
                let probe_req = format!(
                    "HEAD / HTTP/1.1\r\nHost: {sni}\r\nUser-Agent: Rustsound/{}\r\nConnection: close\r\n\r\n",
                    env!("CARGO_PKG_VERSION")
                );
                tokio::time::timeout(
                    Duration::from_millis(1800),
                    async {
                        tls_stream.write_all(probe_req.as_bytes()).await?;
                        tls_stream.flush().await?;
                        let mut head = [0u8; 16];
                        let n = tls_stream.read(&mut head).await?;
                        if n >= 7 && head.starts_with(b"HTTP/1.") {
                            Ok::<(), std::io::Error>(())
                        } else {
                            Err(std::io::Error::new(
                                std::io::ErrorKind::InvalidData,
                                "non-HTTP response during edge probe",
                            ))
                        }
                    },
                )
                .await
                .ok()?
                .ok()?;

                Some(EdgeProbeResult {
                    ip,
                    strategy: strat,
                    latency_ms: start.elapsed().as_millis().max(1) as u64,
                })
            });
        }

        while let Some(joined) = set.join_next().await {
            if let Ok(Some(winner)) = joined {
                set.abort_all();
                self.record_winner(winner.clone());
                return Some(winner);
            }
        }

        None
    }
}

#[cfg(test)]
mod auth_pool_tests {
    use super::*;

    fn dummy_tls() -> Arc<rustls::ClientConfig> {
        let roots = rustls::RootCertStore::empty();
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        Arc::new(
            rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    }

    #[test]
    fn bootstrap_hosts_do_not_use_shared_pool() {
        for host in [
            "soundcloud.com",
            "www.soundcloud.com",
            "m.soundcloud.com",
            "secure.soundcloud.com",
            "api-auth.soundcloud.com",
            "a-v2.sndcdn.com",
        ] {
            assert!(!is_cloudfront_soundcloud_host(host));
        }
        assert!(is_cloudfront_soundcloud_host("api-v2.soundcloud.com"));
    }

    #[test]
    fn bad_edges_are_deduplicated_and_invalidate_best_edge() {
        let pool = CloudFrontEdgePool::new(dummy_tls());
        let ip = IpAddr::V4(Ipv4Addr::new(13, 35, 166, 94));
        pool.record_winner(EdgeProbeResult {
            ip,
            strategy: DesyncStrategy::TlsRecordSplit,
            latency_ms: 25,
        });
        assert!(pool.cached_edge().is_some());
        pool.mark_bad(ip);
        pool.mark_bad(ip);
        assert!(pool.is_marked_bad(ip));
        assert!(pool.cached_edge().is_none());
        assert_eq!(pool.state.read().bad_edges.len(), 1);
    }

    #[test]
    fn concurrent_cached_edge_and_mark_bad_never_deadlock() {
        let pool = Arc::new(CloudFrontEdgePool::new(dummy_tls()));
        let ip = IpAddr::V4(Ipv4Addr::new(18, 65, 229, 80));
        let mut handles = Vec::new();
        for t in 0..8 {
            let p = pool.clone();
            handles.push(std::thread::spawn(move || {
                for i in 0..200 {
                    if (t + i) % 3 == 0 {
                        p.record_winner(EdgeProbeResult {
                            ip,
                            strategy: DesyncStrategy::TlsSniMultiRecord,
                            latency_ms: 15,
                        });
                    } else if (t + i) % 3 == 1 {
                        let _ = p.cached_edge();
                    } else {
                        p.mark_bad(ip);
                    }
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
    }
}
