use rc_core::Track;
use rc_net::NetClient;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const LASTFM_ENDPOINT: &str = "https://ws.audioscrobbler.com/2.0/";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LastFmConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub api_secret: String,
    #[serde(default)]
    pub session_key: String,
}

impl LastFmConfig {
    pub fn is_ready(&self) -> bool {
        self.enabled
            && !self.api_key.trim().is_empty()
            && !self.api_secret.trim().is_empty()
            && !self.session_key.trim().is_empty()
    }
}

/// Typed Last.fm API response outcome separating accepted requests, retryable transient outages,
/// and permanent service/auth rejections (never leaking API keys or session secrets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LastFmOutcome {
    Skipped,
    Accepted,
    TransientError { status: u16, code: Option<u32>, message: String },
    PermanentRejected { status: u16, code: Option<u32>, message: String },
}

impl LastFmOutcome {
    pub fn is_retryable(&self) -> bool {
        matches!(self, Self::TransientError { .. })
    }
}

/// Classifies a Last.fm HTTP + JSON response body into a typed [`LastFmOutcome`].
pub fn classify_lastfm_response(status: u16, body: &[u8]) -> LastFmOutcome {
    if status == 429 || status >= 500 {
        return LastFmOutcome::TransientError {
            status,
            code: None,
            message: format!("Last.fm HTTP {status}"),
        };
    }
    if let Ok(val) = serde_json::from_slice::<serde_json::Value>(body)
        && let Some(err_code) = val.get("error").and_then(|v| v.as_u64()).map(|n| n as u32)
    {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Last.fm service error")
            .to_string();
        // Last.fm temporary error codes: 11 (Service Offline), 16 (Temporarily Unavailable), 29 (Rate limit exceeded)
        return if matches!(err_code, 11 | 16 | 29) {
            LastFmOutcome::TransientError {
                status,
                code: Some(err_code),
                message: msg,
            }
        } else {
            LastFmOutcome::PermanentRejected {
                status,
                code: Some(err_code),
                message: msg,
            }
        };
    }
    if !(200..300).contains(&status) {
        return LastFmOutcome::PermanentRejected {
            status,
            code: None,
            message: format!("Last.fm HTTP {status}"),
        };
    }
    LastFmOutcome::Accepted
}

/// Computes the official Last.fm `api_sig` (alphabetical `key+val` concatenation + `api_secret`, MD5 hex).
pub fn sign_lastfm_params(params: &BTreeMap<&str, String>, api_secret: &str) -> String {
    let mut raw = String::new();
    for (k, v) in params {
        if *k == "format" || *k == "callback" {
            continue;
        }
        raw.push_str(k);
        raw.push_str(v);
    }
    raw.push_str(api_secret.trim());
    md5_hex(raw.as_bytes())
}

async fn post_lastfm_to_endpoint(
    net: &NetClient,
    endpoint: &str,
    body: String,
) -> anyhow::Result<LastFmOutcome> {
    let resp = net
        .request(
            http::Method::POST,
            endpoint,
            &[("Content-Type", "application/x-www-form-urlencoded")],
            Some(bytes::Bytes::from(body)),
        )
        .await?;
    Ok(classify_lastfm_response(resp.status.as_u16(), &resp.body))
}

pub async fn submit_lastfm_scrobble(
    net: &NetClient,
    cfg: &LastFmConfig,
    track: &Track,
    unix_ts: u64,
) -> anyhow::Result<LastFmOutcome> {
    submit_lastfm_scrobble_to(net, LASTFM_ENDPOINT, cfg, track, unix_ts).await
}

pub async fn submit_lastfm_scrobble_to(
    net: &NetClient,
    endpoint: &str,
    cfg: &LastFmConfig,
    track: &Track,
    unix_ts: u64,
) -> anyhow::Result<LastFmOutcome> {
    if !cfg.is_ready() {
        return Ok(LastFmOutcome::Skipped);
    }
    let mut params = BTreeMap::new();
    params.insert("api_key", cfg.api_key.trim().to_string());
    params.insert("artist", track.user.display_name().to_string());
    params.insert("method", "track.scrobble".to_string());
    params.insert("sk", cfg.session_key.trim().to_string());
    params.insert("timestamp", unix_ts.to_string());
    params.insert("track", track.title.clone());
    let sig = sign_lastfm_params(&params, &cfg.api_secret);
    params.insert("api_sig", sig);
    params.insert("format", "json".to_string());

    let body = encode_form(&params);
    // Retry at most once on transient HTTP 5xx / Last.fm temporary outage (never on permanent auth/param errors).
    let first = post_lastfm_to_endpoint(net, endpoint, body.clone()).await?;
    if first.is_retryable() {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        return post_lastfm_to_endpoint(net, endpoint, body).await;
    }
    Ok(first)
}

pub async fn update_lastfm_now_playing(
    net: &NetClient,
    cfg: &LastFmConfig,
    track: &Track,
) -> anyhow::Result<LastFmOutcome> {
    if !cfg.is_ready() {
        return Ok(LastFmOutcome::Skipped);
    }
    let mut params = BTreeMap::new();
    params.insert("api_key", cfg.api_key.trim().to_string());
    params.insert("artist", track.user.display_name().to_string());
    params.insert("method", "track.updateNowPlaying".to_string());
    params.insert("sk", cfg.session_key.trim().to_string());
    params.insert("track", track.title.clone());
    let sig = sign_lastfm_params(&params, &cfg.api_secret);
    params.insert("api_sig", sig);
    params.insert("format", "json".to_string());

    let body = encode_form(&params);
    post_lastfm_to_endpoint(net, LASTFM_ENDPOINT, body).await
}

fn encode_form(params: &BTreeMap<&str, String>) -> String {
    params
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                url::form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(),
                url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Pure-Rust RFC 1321 MD5 implementation (zero external crates).
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xefcd_ab89;
    let mut c0: u32 = 0x98ba_dcfe;
    let mut d0: u32 = 0x1032_5476;

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    for chunk in msg.as_chunks::<64>().0 {
        let mut m = [0u32; 16];
        for i in 0..16 {
            m[i] = u32::from_le_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = String::with_capacity(32);
    for w in [a0, b0, c0, d0] {
        for b in w.to_le_bytes() {
            out.push_str(&format!("{b:02x}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn md5_rfc1321_vectors() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"message digest"),
            "f96b697d7cb7938d525a2f31aaf161d0"
        );
    }

    #[test]
    fn lastfm_api_sig_sorts_keys_and_skips_format() {
        let mut p = BTreeMap::new();
        p.insert("method", "track.scrobble".to_string());
        p.insert("api_key", "key123".to_string());
        p.insert("format", "json".to_string());
        let sig = sign_lastfm_params(&p, "sec");
        assert_eq!(sig, md5_hex(b"api_keykey123methodtrack.scrobblesec"));
    }

    #[test]
    fn lastfm_distinguishes_503_json_error_and_accepted() {
        assert_eq!(
            classify_lastfm_response(200, br#"{"scrobbles":{"@attr":{"accepted":1}}}"#),
            LastFmOutcome::Accepted
        );
        assert!(matches!(
            classify_lastfm_response(503, b"Service Unavailable"),
            LastFmOutcome::TransientError { status: 503, .. }
        ));
        assert!(matches!(
            classify_lastfm_response(200, br#"{"error":9,"message":"Invalid session key"}"#),
            LastFmOutcome::PermanentRejected {
                status: 200,
                code: Some(9),
                ..
            }
        ));
        assert!(matches!(
            classify_lastfm_response(200, br#"{"error":16,"message":"Temporarily unavailable"}"#),
            LastFmOutcome::TransientError {
                status: 200,
                code: Some(16),
                ..
            }
        ));
    }

    #[tokio::test]
    async fn lastfm_mock_http_retries_transient_503_and_stops_on_200_service_rejection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            // Request 1: 503 transient -> Request 2: 200 Accepted -> Request 3: 200 permanent error
            for (status_line, body) in [
                ("HTTP/1.1 503 Service Unavailable", "busy"),
                ("HTTP/1.1 200 OK", "{}"),
                ("HTTP/1.1 200 OK", r#"{"error":9,"message":"Invalid session"}"#),
            ] {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let _ = sock.read(&mut buf).await;
                let resp = format!(
                    "{status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                sock.write_all(resp.as_bytes()).await.unwrap();
            }
        });

        let net_cfg = rc_net::NetConfig {
            mode: rc_net::NetMode::Direct,
            ..Default::default()
        };
        let net = NetClient::new(net_cfg);
        let cfg = LastFmConfig {
            enabled: true,
            api_key: "k".into(),
            api_secret: "s".into(),
            session_key: "sk".into(),
        };
        let track = Track {
            id: 1,
            title: "Song".into(),
            duration: 180_000,
            ..Default::default()
        };
        let url = format!("http://{addr}/2.0/");

        let out1 = submit_lastfm_scrobble_to(&net, &url, &cfg, &track, 1_700_000_000)
            .await
            .unwrap();
        assert_eq!(out1, LastFmOutcome::Accepted);

        let out2 = submit_lastfm_scrobble_to(&net, &url, &cfg, &track, 1_700_000_001)
            .await
            .unwrap();
        assert!(matches!(
            out2,
            LastFmOutcome::PermanentRejected { code: Some(9), .. }
        ));
        server.await.unwrap();
    }
}
