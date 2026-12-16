use crate::http::NetClient;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeEndpointState {
    /// Transport connected and endpoint accepted/returned 2xx (or expected API/CDN response).
    Healthy,
    /// Server reached, but returned 401 Unauthorized (session/token required).
    Unauthorized,
    /// Server reached, but returned 403 Forbidden (geo/WAF/signed URL required).
    Forbidden,
    /// Server reached, but returned 429 Too Many Requests (rate limited).
    RateLimited,
    /// Server reached, returned 5xx server error.
    ServerError(u16),
    /// Request timed out before response.
    Timeout,
    /// Transport / DNS / TLS / proxy failure.
    Unreachable,
}

impl ProbeEndpointState {
    pub fn transport_reached(self) -> bool {
        !matches!(self, Self::Timeout | Self::Unreachable)
    }

    pub fn is_healthy_for_api(self) -> bool {
        matches!(self, Self::Healthy | Self::Unauthorized)
    }

    pub fn label_ru(self) -> String {
        match self {
            Self::Healthy => "доступен".to_string(),
            Self::Unauthorized => "требуется авторизация (401)".to_string(),
            Self::Forbidden => "доступ ограничен (403)".to_string(),
            Self::RateLimited => "ограничение запросов (429)".to_string(),
            Self::ServerError(code) => format!("ошибка сервера ({code})"),
            Self::Timeout => "таймаут".to_string(),
            Self::Unreachable => "нет соединения".to_string(),
        }
    }
}

pub fn classify_http_probe(
    outcome: Result<anyhow::Result<crate::http::HttpResponse>, tokio::time::error::Elapsed>,
    is_cdn_root: bool,
) -> (ProbeEndpointState, Option<u16>) {
    match outcome {
        Err(_) => (ProbeEndpointState::Timeout, None),
        Ok(Err(_)) => (ProbeEndpointState::Unreachable, None),
        Ok(Ok(resp)) => {
            let code = resp.status.as_u16();
            let state = match code {
                200..=399 => ProbeEndpointState::Healthy,
                401 => ProbeEndpointState::Unauthorized,
                // SoundCloud API root `/` returns 404 when reachable; CDN root `/` returns 403/404 for unsigned requests.
                404 => ProbeEndpointState::Healthy,
                403 if is_cdn_root => ProbeEndpointState::Forbidden,
                403 => ProbeEndpointState::Forbidden,
                429 => ProbeEndpointState::RateLimited,
                500..=599 => ProbeEndpointState::ServerError(code),
                _ => ProbeEndpointState::Unreachable,
            };
            (state, Some(code))
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuickSelftestResult {
    pub ok: bool,
    pub ping_ms: u64,
    pub recovery_ms: Option<u64>,
    pub active_strategy: String,
    pub doh_ok: bool,
    pub api_ok: bool,
    pub transport_ok: bool,
    pub api_state: ProbeEndpointState,
    pub cdn_state: ProbeEndpointState,
    pub api_status_code: Option<u16>,
    pub cdn_status_code: Option<u16>,
    pub message: String,
}

/// Checks transport, API HTTP status, and CDN reachability separately without inflating ping with route recovery time.
pub async fn run_quick_selftest(net: &NetClient, auto_recover: bool) -> QuickSelftestResult {
    let probe_once = || async {
        let probe_start = Instant::now();
        let api_fut = tokio::time::timeout(
            Duration::from_secs(15),
            net.get_bytes("https://api-v2.soundcloud.com/", &[]),
        );
        let cdn_fut = tokio::time::timeout(
            Duration::from_secs(15),
            net.get_bytes("https://cf-hls-media.sndcdn.com/", &[]),
        );
        let (api_raw, cdn_raw) = tokio::join!(api_fut, cdn_fut);
        let elapsed_ms = probe_start.elapsed().as_millis() as u64;
        let (api_state, api_code) = classify_http_probe(api_raw, false);
        let (cdn_state, cdn_code) = classify_http_probe(cdn_raw, true);
        (api_state, api_code, cdn_state, cdn_code, elapsed_ms)
    };

    let (mut api_state, mut api_code, mut cdn_state, mut cdn_code, mut ping_ms) =
        probe_once().await;
    let mut recovery_ms = None;

    if auto_recover && (!api_state.transport_reached() || !cdn_state.transport_reached()) {
        let rec_start = Instant::now();
        let _ = tokio::time::timeout(Duration::from_secs(20), net.refresh_routes()).await;
        recovery_ms = Some(rec_start.elapsed().as_millis() as u64);
        (api_state, api_code, cdn_state, cdn_code, ping_ms) = probe_once().await;
    }

    let snapshot = net.telemetry_snapshot();
    let transport_ok = api_state.transport_reached() && cdn_state.transport_reached();
    let api_ok = api_state.is_healthy_for_api();
    // CDN root returns 403 for unsigned paths when CloudFront edge is healthy,
    // so explicitly distinguish "edge reachable (signed URL needed)" from HTTP 429 or API 403!
    let cdn_edge_ok = matches!(
        cdn_state,
        ProbeEndpointState::Healthy | ProbeEndpointState::Forbidden
    );
    let ok = api_ok && cdn_edge_ok;

    let message = if ok {
        if cdn_state == ProbeEndpointState::Forbidden {
            format!("Транспорт и API доступны · CDN edge отвечает (требуется подписанный поток) · {ping_ms} мс")
        } else {
            format!("API и аудиосервер доступны · {ping_ms} мс")
        }
    } else if api_state == ProbeEndpointState::RateLimited
        || cdn_state == ProbeEndpointState::RateLimited
    {
        format!(
            "Узел достигнут, но SoundCloud ограничил частоту запросов (HTTP 429) · {ping_ms} мс"
        )
    } else if api_state == ProbeEndpointState::Forbidden {
        format!(
            "Узел API достигнут, но доступ запрещён (HTTP 403 — проверь прокси/регион) · {ping_ms} мс"
        )
    } else {
        format!(
            "API: {} · CDN: {} · {ping_ms} мс",
            api_state.label_ru(),
            cdn_state.label_ru()
        )
    };

    QuickSelftestResult {
        ok,
        ping_ms,
        recovery_ms,
        active_strategy: snapshot.active_strategy,
        doh_ok: !snapshot.doh_provider.is_empty(),
        api_ok,
        transport_ok,
        api_state,
        cdn_state,
        api_status_code: api_code,
        cdn_status_code: cdn_code,
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use http::{HeaderMap, StatusCode};

    fn fake_resp(status: u16) -> crate::http::HttpResponse {
        crate::http::HttpResponse {
            status: StatusCode::from_u16(status).unwrap(),
            headers: HeaderMap::new(),
            body: Bytes::new(),
        }
    }

    #[test]
    fn api_403_and_429_are_not_classified_as_healthy() {
        let (st403, c403) = classify_http_probe(Ok(Ok(fake_resp(403))), false);
        assert_eq!(st403, ProbeEndpointState::Forbidden);
        assert_eq!(c403, Some(403));
        assert!(!st403.is_healthy_for_api());
        assert!(st403.transport_reached());

        let (st429, c429) = classify_http_probe(Ok(Ok(fake_resp(429))), false);
        assert_eq!(st429, ProbeEndpointState::RateLimited);
        assert_eq!(c429, Some(429));
        assert!(!st429.is_healthy_for_api());

        let (st503, _) = classify_http_probe(Ok(Ok(fake_resp(503))), false);
        assert_eq!(st503, ProbeEndpointState::ServerError(503));
        assert!(!st503.is_healthy_for_api());

        let (st401, _) = classify_http_probe(Ok(Ok(fake_resp(401))), false);
        assert_eq!(st401, ProbeEndpointState::Unauthorized);
        assert!(st401.is_healthy_for_api());
    }
}
