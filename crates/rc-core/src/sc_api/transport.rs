//! HTTP transport layer over `rc-net` for SoundCloud API v2 (no WebView2, no blind mutation redirects).

use crate::sc_api::client_meta::ClientMeta;
use crate::sc_api::error::{ApiError, ApiOp};
use anyhow::{Result, anyhow};
use bytes::Bytes;
use http::Method;
use rc_net::HttpResponse;
use serde_json::Value;
use url::Url;

pub(crate) fn trusted_api_url(url: &Url, #[cfg(test)] allow_loopback: bool) -> bool {
    if url.username() != "" || url.password().is_some() {
        return false;
    }
    #[cfg(test)]
    if allow_loopback && url.scheme() == "http" && url.host_str() == Some("127.0.0.1") {
        return true;
    }
    url.scheme() == "https"
        && url.port_or_known_default() == Some(443)
        && matches!(
            url.host_str(),
            Some("api-v2.soundcloud.com" | "api.soundcloud.com")
        )
}

pub(crate) fn build_api_url(
    base: &str,
    endpoint: &str,
    #[cfg(test)] allow_loopback: bool,
) -> Result<Url> {
    let url = if endpoint.starts_with('/') && !endpoint.starts_with("//") {
        Url::parse(&format!("{}{endpoint}", base.trim_end_matches('/')))
    } else {
        Url::parse(endpoint)
    }
    .map_err(|_| anyhow!("Некорректный адрес SoundCloud API"))?;
    #[cfg(test)]
    let ok = trusted_api_url(&url, allow_loopback);
    #[cfg(not(test))]
    let ok = trusted_api_url(&url);
    if !ok {
        return Err(anyhow!("Недоверенный адрес SoundCloud API"));
    }
    Ok(url)
}

#[cfg(test)]
pub(crate) fn build_api_url_default(endpoint: &str) -> Result<Url> {
    build_api_url(crate::sc_api::error::API_V2_BASE, endpoint, false)
}

/// Appends dynamic `client_id`, `app_version`, and `app_locale` without clobbering existing query params.
pub(crate) fn with_client_meta(mut url: Url, meta: &ClientMeta) -> Url {
    let mut has_version = false;
    let mut has_locale = false;
    let other: Vec<_> = url
        .query_pairs()
        .filter_map(|(k, v)| {
            has_version |= k == "app_version";
            has_locale |= k == "app_locale";
            (k != "client_id").then(|| (k.into_owned(), v.into_owned()))
        })
        .collect();
    {
        let mut q = url.query_pairs_mut();
        q.clear().extend_pairs(other);
        if !meta.client_id.is_empty() {
            q.append_pair("client_id", &meta.client_id);
        }
        if !has_version {
            q.append_pair("app_version", meta.effective_app_version());
        }
        if !has_locale {
            q.append_pair("app_locale", "en");
        }
    }
    url
}

fn parse_ua_major(ua: &str, token: &str) -> Option<u32> {
    let idx = ua.find(token)?;
    let tail = &ua[idx + token.len()..];
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    let major: u32 = digits.parse().ok()?;
    (60..=300).contains(&major).then_some(major)
}

fn is_gecko_user_agent(ua: &str) -> bool {
    let lower = ua.to_ascii_lowercase();
    lower.contains("firefox/") || (lower.contains("gecko/") && !lower.contains("like gecko"))
}

fn build_sec_ch_ua(ua: &str) -> Option<String> {
    if is_gecko_user_agent(ua) {
        return None;
    }
    let chrome_major = parse_ua_major(ua, "Chrome/").unwrap_or(138);
    if let Some(edg) = parse_ua_major(ua, "Edg/") {
        return Some(format!(
            "\"Microsoft Edge\";v=\"{edg}\", \"Chromium\";v=\"{chrome_major}\", \"Not)A;Brand\";v=\"8\""
        ));
    }
    if let Some(opr) = parse_ua_major(ua, "OPR/") {
        return Some(format!(
            "\"Opera\";v=\"{opr}\", \"Chromium\";v=\"{chrome_major}\", \"Not)A;Brand\";v=\"8\""
        ));
    }
    if let Some(ya) = parse_ua_major(ua, "YaBrowser/") {
        return Some(format!(
            "\"YaBrowser\";v=\"{ya}\", \"Chromium\";v=\"{chrome_major}\", \"Not)A;Brand\";v=\"8\""
        ));
    }
    Some(format!(
        "\"Not)A;Brand\";v=\"8\", \"Chromium\";v=\"{chrome_major}\", \"Google Chrome\";v=\"{chrome_major}\""
    ))
}

pub(crate) fn build_request_headers(
    auth: Option<&str>,
    datadome_cid: Option<&str>,
    user_agent: Option<&str>,
    has_body: bool,
) -> Vec<(&'static str, String)> {
    let effective_ua = user_agent.unwrap_or(rc_net::DEFAULT_USER_AGENT);
    let mut headers: Vec<(&'static str, String)> = vec![
        (
            "Accept",
            "application/json, text/javascript, */*; q=0.01".to_string(),
        ),
        ("Accept-Language", "en-US,en;q=0.9".to_string()),
        ("Origin", "https://soundcloud.com".to_string()),
        ("Referer", "https://soundcloud.com/".to_string()),
        ("Sec-Fetch-Site", "same-site".to_string()),
        ("Sec-Fetch-Mode", "cors".to_string()),
        ("Sec-Fetch-Dest", "empty".to_string()),
    ];
    if let Some(ch_ua) = build_sec_ch_ua(effective_ua) {
        headers.push(("Sec-Ch-Ua", ch_ua));
        headers.push(("Sec-Ch-Ua-Mobile", "?0".to_string()));
        headers.push(("Sec-Ch-Ua-Platform", "\"Windows\"".to_string()));
    }
    if let Some(cid) = datadome_cid.map(str::trim).filter(|s| !s.is_empty()) {
        headers.push(("X-Datadome-ClientId", cid.to_string()));
    }
    if let Some(a) = auth {
        headers.push(("Authorization", a.to_string()));
    }
    if has_body {
        headers.push(("Content-Type", "application/json".to_string()));
    }
    headers
}

pub(crate) fn is_confirmed_security_challenge(body_lower: &str) -> bool {
    body_lower.contains("captcha-delivery")
        || body_lower.contains("geo.captcha")
        || body_lower.contains("datadome")
        || body_lower.contains("challenge-platform")
        || body_lower.contains("cf-chl")
        || body_lower.contains("g-recaptcha")
        || body_lower.contains("hcaptcha")
}

pub(crate) fn has_datadome_challenge_headers(headers: &http::HeaderMap) -> bool {
    headers
        .get("x-datadome")
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| !v.trim().is_empty())
        || headers.contains_key("x-dd-b")
}

fn looks_like_html(content_type: &str, body: &[u8]) -> bool {
    let ct = content_type.to_ascii_lowercase();
    if ct.contains("text/html") || ct.contains("application/xhtml") {
        return true;
    }
    let head_bytes: Vec<u8> = body
        .iter()
        .copied()
        .skip_while(|b| b.is_ascii_whitespace())
        .take(32)
        .collect();
    let head = String::from_utf8_lossy(&head_bytes).to_ascii_lowercase();
    head.starts_with("<!doctype html") || head.starts_with("<html")
}

fn safe_error_snippet(content_type: &str, body: &[u8]) -> String {
    if body.is_empty() || looks_like_html(content_type, body) {
        return String::new();
    }
    let raw = String::from_utf8_lossy(body);
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(140)
        .collect::<String>()
        .trim()
        .to_string();
    cleaned
}

pub(crate) fn parse_retry_after(headers: &http::HeaderMap) -> u64 {
    headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .unwrap_or(10)
        .clamp(1, 3600)
}

/// Parses a SoundCloud mutation HTTP response into either `Ok(Value)` or a typed `ApiError`.
pub(crate) fn parse_mutation_response(
    op: ApiOp,
    resp: &HttpResponse,
    track_url: Option<&str>,
) -> std::result::Result<Value, ApiError> {
    let content_type = resp
        .headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let body_lower = String::from_utf8_lossy(&resp.body).to_ascii_lowercase();
    let challenge_hdr = !resp.status.is_success() && has_datadome_challenge_headers(&resp.headers);
    if challenge_hdr
        || ((!resp.status.is_success() || looks_like_html(content_type, &resp.body))
            && is_confirmed_security_challenge(&body_lower))
    {
        tracing::warn!(
            op = ?op,
            status = resp.status.as_u16(),
            x_datadome = resp.headers.contains_key("x-datadome"),
            x_dd_b = resp.headers.contains_key("x-dd-b"),
            content_type,
            "SoundCloud mutation triggered DataDome/security challenge"
        );
        return Err(ApiError::SecurityChallenge {
            op,
            track_url: track_url.map(str::to_owned),
        });
    }

    if !resp.status.is_success() {
        if resp.status.as_u16() == 403 {
            tracing::warn!(
                op = ?op,
                status = 403,
                content_type,
                body_len = resp.body.len(),
                "SoundCloud mutation rejected with HTTP 403 Forbidden"
            );
        }
        return Err(match resp.status.as_u16() {
            401 => ApiError::SessionExpired(op),
            403 => ApiError::Forbidden {
                op,
                detail: safe_error_snippet(content_type, &resp.body),
            },
            404 => ApiError::NotFound(op),
            429 => ApiError::RateLimited {
                op,
                retry_after_secs: parse_retry_after(&resp.headers),
            },
            status => ApiError::HttpStatus { op, status },
        });
    }

    if resp.body.is_empty() || resp.status == http::StatusCode::NO_CONTENT {
        if op.expects_json() {
            return Err(ApiError::BadResponse {
                op,
                detail: "пустой ответ вместо JSON".into(),
            });
        }
        return Ok(Value::Null);
    }

    if looks_like_html(content_type, &resp.body) {
        return Err(ApiError::BadResponse {
            op,
            detail: "получена HTML-страница вместо JSON".into(),
        });
    }

    match resp.json::<Value>() {
        Ok(val) => Ok(val),
        Err(_) if !op.expects_json() => {
            let trimmed = String::from_utf8_lossy(&resp.body).trim().to_string();
            if trimmed.eq_ignore_ascii_case("ok") || trimmed.eq_ignore_ascii_case("true") {
                Ok(Value::Null)
            } else {
                Err(ApiError::BadResponse {
                    op,
                    detail: "некорректный текст ответа вместо JSON".into(),
                })
            }
        }
        Err(_) => Err(ApiError::BadResponse {
            op,
            detail: "некорректный JSON".into(),
        }),
    }
}

pub(crate) fn is_mutation_method(method: &Method) -> bool {
    matches!(method, &Method::POST | &Method::PUT | &Method::DELETE | &Method::PATCH)
}

pub(crate) fn maybe_body_bytes(json_body: Option<Value>) -> Result<Option<Bytes>> {
    match json_body {
        Some(v) => Ok(Some(Bytes::from(serde_json::to_vec(&v)?))),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{HeaderMap, HeaderValue, StatusCode};

    fn resp(status: StatusCode, body: &'static [u8], headers: Vec<(&'static str, &'static str)>) -> HttpResponse {
        let mut map = HeaderMap::new();
        for (k, v) in headers {
            map.insert(k, HeaderValue::from_static(v));
        }
        HttpResponse {
            status,
            headers: map,
            body: Bytes::from_static(body),
        }
    }

    #[test]
    fn mutation_response_distinguishes_ok_403_and_datadome() {
        assert!(parse_mutation_response(ApiOp::LikeTrack, &resp(StatusCode::NO_CONTENT, b"", vec![]), None).is_ok());
        assert!(parse_mutation_response(ApiOp::LikeTrack, &resp(StatusCode::OK, b"OK", vec![]), None).is_ok());
        assert!(parse_mutation_response(ApiOp::LikeTrack, &resp(StatusCode::OK, b"true", vec![]), None).is_ok());

        let forbidden = parse_mutation_response(
            ApiOp::LikeTrack,
            &resp(StatusCode::FORBIDDEN, b"{\"error\":\"nope\"}", vec![("content-type", "application/json")]),
            None,
        )
        .unwrap_err();
        assert!(matches!(forbidden, ApiError::Forbidden { op: ApiOp::LikeTrack, .. }));

        let challenge = parse_mutation_response(
            ApiOp::LikeTrack,
            &resp(
                StatusCode::FORBIDDEN,
                b"{\"url\":\"https://geo.captcha-delivery.com/captcha/\"}",
                vec![("x-datadome", "protected")],
            ),
            Some("https://soundcloud.com/a/b"),
        )
        .unwrap_err();
        assert!(matches!(
            challenge,
            ApiError::SecurityChallenge {
                op: ApiOp::LikeTrack,
                track_url: Some(_)
            }
        ));

        let html_200 = parse_mutation_response(
            ApiOp::LikeTrack,
            &resp(StatusCode::OK, b"<!doctype html><html></html>", vec![("content-type", "text/html")]),
            None,
        )
        .unwrap_err();
        assert!(matches!(html_200, ApiError::BadResponse { .. }));
    }

    #[test]
    fn trusted_api_url_blocks_spoofed_hosts() {
        assert!(build_api_url_default("/me").is_ok());
        assert!(build_api_url_default("https://api-v2.soundcloud.com/tracks/1").is_ok());
        assert!(build_api_url_default("http://api-v2.soundcloud.com/me").is_err());
        assert!(build_api_url_default("https://evil.example/me").is_err());
        assert!(build_api_url_default("//evil.example/me").is_err());
    }

    #[test]
    fn request_headers_include_sec_fetch_ch_ua_and_datadome_cid() {
        let chrome_ua =
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36";
        let chrome_hdrs = build_request_headers(
            Some("OAuth tok"),
            Some("dd_cid_abc123"),
            Some(chrome_ua),
            false,
        );
        fn find<'a>(list: &'a [(&str, String)], key: &str) -> Option<&'a str> {
            list.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v.as_str())
        }
        assert_eq!(find(&chrome_hdrs, "Sec-Fetch-Site"), Some("same-site"));
        assert_eq!(find(&chrome_hdrs, "Sec-Fetch-Mode"), Some("cors"));
        assert_eq!(find(&chrome_hdrs, "Sec-Fetch-Dest"), Some("empty"));
        assert_eq!(find(&chrome_hdrs, "Sec-Ch-Ua-Mobile"), Some("?0"));
        assert_eq!(find(&chrome_hdrs, "Sec-Ch-Ua-Platform"), Some("\"Windows\""));
        assert!(
            find(&chrome_hdrs, "Sec-Ch-Ua")
                .is_some_and(|v| v.contains("Google Chrome") && v.contains("v=\"142\""))
        );
        assert_eq!(find(&chrome_hdrs, "X-Datadome-ClientId"), Some("dd_cid_abc123"));

        let firefox_ua =
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:139.0) Gecko/20100101 Firefox/139.0";
        let ff_hdrs = build_request_headers(Some("OAuth tok"), None, Some(firefox_ua), true);
        assert_eq!(find(&ff_hdrs, "Sec-Fetch-Site"), Some("same-site"));
        assert_eq!(find(&ff_hdrs, "Content-Type"), Some("application/json"));
        assert!(
            find(&ff_hdrs, "Sec-Ch-Ua").is_none(),
            "Firefox/Gecko UA must NOT send Chromium Sec-Ch-Ua hints"
        );
        assert!(find(&ff_hdrs, "X-Datadome-ClientId").is_none());
    }
}
