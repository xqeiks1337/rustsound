//! Single-flight discovery and caching of SoundCloud's public `client_id` and `app_version`.

use anyhow::{Context, Result, anyhow};
use futures_util::StreamExt;
use rc_net::NetClient;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const FALLBACK_APP_VERSION: &str = "1770000000";

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClientMeta {
    pub client_id: String,
    pub app_version: String,
    #[serde(default)]
    pub updated_at: i64,
}

impl ClientMeta {
    pub fn has_valid_client_id(&self) -> bool {
        self.client_id.len() >= 20
    }

    pub fn is_complete(&self) -> bool {
        self.has_valid_client_id() && !self.app_version.is_empty()
    }

    /// Returns `true` when metadata is missing a timestamp or older than `max_age_secs`.
    pub fn is_stale(&self, max_age_secs: i64) -> bool {
        if self.updated_at <= 0 {
            return true;
        }
        let now = chrono::Utc::now().timestamp();
        now.saturating_sub(self.updated_at) >= max_age_secs
    }

    pub fn uses_fallback_app_version(&self) -> bool {
        self.app_version.is_empty() || self.app_version == FALLBACK_APP_VERSION
    }

    pub fn effective_app_version(&self) -> &str {
        if !self.app_version.is_empty() {
            &self.app_version
        } else {
            FALLBACK_APP_VERSION
        }
    }
}

pub(crate) struct RecentRefresh {
    pub at: Instant,
    pub rejected_client_id: Option<String>,
    pub succeeded: bool,
}

/// Extracts `window.__sc_version="..."` from SoundCloud's HTML shell.
pub fn extract_app_version_from_html(html: &str) -> Option<String> {
    for needle in [
        "window.__sc_version=\"",
        "window.__sc_version='",
        "__sc_version=\"",
        "\"app_version\":\"",
        "\"app_version\":",
    ] {
        if let Some(pos) = html.find(needle) {
            let tail = &html[pos + needle.len()..];
            let ver: String = tail
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if (8..=14).contains(&ver.len()) {
                return Some(ver);
            }
        }
    }
    None
}

/// Extracts a valid SoundCloud web `client_id` from a JS asset bundle.
pub fn extract_client_id_from_js(js: &str) -> Option<String> {
    for needle in [
        "client_id:\"",
        "client_id:'",
        "client_id=\"",
        "\"client_id\":\"",
        "client_id=",
    ] {
        let mut search = js;
        while let Some(pos) = search.find(needle) {
            let start = pos + needle.len();
            let tail = &search[start..];
            let candidate: String = tail
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if (24..=40).contains(&candidate.len()) {
                return Some(candidate);
            }
            search = &search[start..];
        }
    }
    None
}

/// Fetches both `client_id` and `app_version` directly from `https://soundcloud.com/` and its JS bundles.
pub async fn fetch_fresh_client_meta(net: &NetClient) -> Result<ClientMeta> {
    let html_resp = tokio::time::timeout(
        Duration::from_secs(40),
        net.get_bytes("https://soundcloud.com/", &[]),
    )
    .await
    .context("Таймаут загрузки soundcloud.com (40 с) при получении client_id")?
    .context("Не удалось загрузить soundcloud.com для получения client_id")?;
    if !html_resp.status.is_success() {
        anyhow::bail!(
            "SoundCloud вернул HTTP {} при получении client_id",
            html_resp.status
        );
    }
    let html = html_resp.text()?;
    let app_version = extract_app_version_from_html(&html)
        .unwrap_or_else(|| FALLBACK_APP_VERSION.to_string());

    let mut script_urls = Vec::new();
    let mut rest = html.as_str();
    let marker = "https://a-v2.sndcdn.com/assets/";
    while let Some(idx) = rest.find(marker) {
        let after = &rest[idx..];
        if let Some(end) = after.find(['"', '\'']) {
            let candidate = &after[..end];
            if candidate.ends_with(".js") && !script_urls.contains(&candidate.to_string()) {
                script_urls.push(candidate.to_string());
            }
            rest = &after[end..];
        } else {
            break;
        }
    }

    let candidates: Vec<String> = script_urls.into_iter().rev().take(10).collect();
    let mut fetches = futures_util::stream::iter(candidates)
        .map(|url| async move {
            let resp = tokio::time::timeout(Duration::from_secs(15), net.get_bytes(&url, &[]))
                .await
                .ok()?
                .ok()?;
            if !resp.status.is_success() {
                return None;
            }
            let js = resp.text().ok()?;
            extract_client_id_from_js(&js)
        })
        .buffer_unordered(4);

    while let Some(found) = fetches.next().await {
        if let Some(client_id) = found {
            return Ok(ClientMeta {
                client_id,
                app_version,
                updated_at: chrono::Utc::now().timestamp(),
            });
        }
    }

    Err(anyhow!(
        "Не удалось автоматически извлечь client_id со страницы SoundCloud"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_client_id_and_app_version() {
        let html = r#"<script>window.__sc_version="1798765432"</script>"#;
        assert_eq!(
            extract_app_version_from_html(html).as_deref(),
            Some("1798765432")
        );
        let js = r#"foo({client_id:"AbCdEfGhIjKlMnOpQrStUvWxYz012345"})"#;
        assert_eq!(
            extract_client_id_from_js(js).as_deref(),
            Some("AbCdEfGhIjKlMnOpQrStUvWxYz012345")
        );
    }
}
