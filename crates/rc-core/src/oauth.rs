//! Official OAuth 2.1 / PKCE. The confidential client secret lives on the broker.
use anyhow::{Context, Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rc_net::{NetClient, NetConfig, NetMode};
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};
use url::Url;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct RefreshSession {
    pub refresh_token: String,
    pub expires_at: i64,
    pub client_id: String,
    pub broker: String,
}
#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
}
struct Config {
    client_id: String,
    broker: Url,
    redirect: Url,
}
impl Config {
    fn load() -> Result<Self> {
        let get = |key| {
            std::env::var(key).or_else(|_| match key {
                "RUSTSOUND_SC_CLIENT_ID" => option_env!("RUSTSOUND_SC_CLIENT_ID")
                    .map(str::to_owned)
                    .ok_or(std::env::VarError::NotPresent),
                "RUSTSOUND_OAUTH_BROKER" => option_env!("RUSTSOUND_OAUTH_BROKER")
                    .map(str::to_owned)
                    .ok_or(std::env::VarError::NotPresent),
                "RUSTSOUND_OAUTH_REDIRECT" => option_env!("RUSTSOUND_OAUTH_REDIRECT")
                    .map(str::to_owned)
                    .ok_or(std::env::VarError::NotPresent),
                _ => Err(std::env::VarError::NotPresent),
            })
        };
        let client_id = get("RUSTSOUND_SC_CLIENT_ID").context("OAuth: не настроен Client ID")?;
        let broker = Url::parse(
            &get("RUSTSOUND_OAUTH_BROKER").context("OAuth: не настроен сервер авторизации")?,
        )?;
        let redirect = Url::parse(
            &get("RUSTSOUND_OAUTH_REDIRECT").context("OAuth: не настроен Redirect URI")?,
        )?;
        ensure!(
            !client_id.is_empty()
                && client_id.len() <= 128
                && client_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
            "OAuth: неверный Client ID"
        );
        ensure!(
            broker.scheme() == "https"
                && broker.host_str().is_some()
                && broker.username().is_empty()
                && broker.password().is_none()
                && broker.query().is_none()
                && broker.fragment().is_none(),
            "OAuth: сервер должен использовать HTTPS"
        );
        ensure!(
            redirect.scheme() == "http"
                && redirect.host_str() == Some("127.0.0.1")
                && redirect.port().is_some()
                && redirect.path() == "/oauth/callback"
                && redirect.query().is_none()
                && redirect.fragment().is_none()
                && redirect.username().is_empty()
                && redirect.password().is_none(),
            "OAuth: нужен зарегистрированный loopback callback http://127.0.0.1:PORT/oauth/callback"
        );
        Ok(Self {
            client_id,
            broker,
            redirect,
        })
    }
}
pub fn configured() -> bool {
    Config::load().is_ok()
}

pub fn configured_client_id() -> Option<String> {
    Config::load().ok().map(|c| c.client_id)
}
fn random_value() -> Result<String> {
    let mut bytes = [0u8; 32];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| anyhow!("OAuth: ошибка генератора случайных чисел"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest::digest(&digest::SHA256, verifier.as_bytes()).as_ref())
}
fn callback_code(target: &str, redirect: &Url, expected: &str) -> Result<Option<String>> {
    if !target.starts_with('/') || target.starts_with("//") {
        return Ok(None);
    }
    let Ok(url) = redirect.join(target) else {
        return Ok(None);
    };
    if url.origin() != redirect.origin() || url.path() != redirect.path() {
        return Ok(None);
    }
    let mut state = None;
    let mut code = None;
    let mut denied = false;
    for (key, value) in url.query_pairs() {
        match key.as_ref() {
            "state" => {
                if state.replace(value.into_owned()).is_some() {
                    return Ok(None);
                }
            }
            "code" => {
                if code.replace(value.into_owned()).is_some() {
                    return Ok(None);
                }
            }
            "error" => denied = true,
            _ => (),
        }
    }
    if state.as_deref() != Some(expected) {
        return Ok(None);
    }
    if denied {
        bail!("Авторизация отменена на SoundCloud");
    }
    Ok(code.filter(|s| !s.is_empty() && s.len() <= 4096))
}
async fn wait_callback(listener: TcpListener, redirect: &Url, state: &str) -> Result<String> {
    loop {
        let (mut socket, _) = listener.accept().await?;
        let target = tokio::time::timeout(Duration::from_secs(3), async {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 1024];
            while buf.len() < 8192 {
                let n = socket.read(&mut chunk).await?;
                if n == 0 {
                    break;
                }
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&buf);
            let first = request.lines().next().unwrap_or_default();
            let mut parts = first.split_whitespace();
            Ok::<_, std::io::Error>(if parts.next() == Some("GET") {
                parts.next().map(str::to_owned)
            } else {
                None
            })
        })
        .await;
        let result = match target {
            Ok(Ok(Some(target))) => callback_code(&target, redirect, state),
            _ => Ok(None),
        };
        let (status, msg) = match &result {
            Ok(Some(_)) => (
                "200 OK",
                "SoundCloud sign-in received. Return to Rustsound.",
            ),
            Err(_) => ("400 Bad Request", "Sign-in cancelled. Return to Rustsound."),
            _ => ("400 Bad Request", "Invalid sign-in callback."),
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{msg}",
            msg.len()
        );
        let _ =
            tokio::time::timeout(Duration::from_secs(2), socket.write_all(reply.as_bytes())).await;
        if let Some(code) = result? {
            return Ok(code);
        }
    }
}
fn direct_net() -> std::sync::Arc<NetClient> {
    NetClient::new(NetConfig {
        mode: NetMode::Direct,
        use_doh: false,
        use_cf_edge_pool: false,
        auto_refresh_routes: false,
        ..Default::default()
    })
}
async fn exchange(config: &Config, payload: serde_json::Value) -> Result<(String, RefreshSession)> {
    let net = direct_net();
    let resp = net
        .request(
            http::Method::POST,
            config.broker.as_str(),
            &[
                ("Content-Type", "application/json"),
                ("Accept", "application/json"),
            ],
            Some(bytes::Bytes::from(serde_json::to_vec(&payload)?)),
        )
        .await
        .map_err(|e| {
            let cat = rc_net::classify_network_error(&format!("{e:#}"));
            anyhow!("OAuth: сервер авторизации недоступен ({cat})")
        })?;
    if resp.status.as_u16() == 400
        && resp
            .json::<serde_json::Value>()
            .ok()
            .and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_owned))
            .as_deref()
            == Some("invalid_grant")
    {
        bail!("OAuth: invalid_grant");
    }
    match resp.status.as_u16() {
        401 => bail!("OAuth: сессия истекла (HTTP 401)"),
        403 => bail!("OAuth: доступ отклонён сервером авторизации (HTTP 403)"),
        429 => bail!("OAuth: слишком много попыток входа (HTTP 429), подожди и повтори"),
        _ => {}
    }
    ensure!(
        resp.status.is_success(),
        "OAuth: сервер вернул HTTP {}",
        resp.status.as_u16()
    );
    let tokens: TokenResponse = resp
        .json()
        .map_err(|_| anyhow!("OAuth: неверный ответ сервера"))?;
    ensure!(
        crate::auth::parse_oauth_token_input(&tokens.access_token).as_deref()
            == Some(tokens.access_token.as_str())
            && !tokens.refresh_token.is_empty()
            && tokens.refresh_token.len() <= 8192
            && (1..=86400 * 30).contains(&tokens.expires_in),
        "OAuth: неверные параметры сессии"
    );
    Ok((
        tokens.access_token,
        RefreshSession {
            refresh_token: tokens.refresh_token,
            expires_at: chrono::Utc::now().timestamp() + tokens.expires_in,
            client_id: config.client_id.clone(),
            broker: config.broker.to_string(),
        },
    ))
}
pub(crate) async fn sign_in() -> Result<(String, RefreshSession)> {
    let config = Config::load()?;
    let listener = TcpListener::bind(("127.0.0.1", config.redirect.port().unwrap()))
        .await
        .context("OAuth: порт callback занят")?;
    let state = random_value()?;
    let verifier = random_value()?;
    let mut authorize = Url::parse("https://secure.soundcloud.com/authorize")?;
    authorize
        .query_pairs_mut()
        .append_pair("client_id", &config.client_id)
        .append_pair("redirect_uri", config.redirect.as_str())
        .append_pair("response_type", "code")
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge(&verifier))
        .append_pair("code_challenge_method", "S256");
    ensure!(
        crate::auth::open_in_default_browser(authorize.as_str()),
        "Не удалось открыть браузер"
    );
    let code = tokio::time::timeout(
        Duration::from_secs(300),
        wait_callback(listener, &config.redirect, &state),
    )
    .await
    .context("OAuth: время входа истекло")??;
    exchange(&config, serde_json::json!({"grant_type":"authorization_code", "code":code, "code_verifier":verifier, "redirect_uri":config.redirect.as_str()})).await
}
pub(crate) async fn refresh(session: &RefreshSession) -> Result<(String, RefreshSession)> {
    let config = Config::load()?;
    ensure!(
        config.client_id == session.client_id && config.broker.as_str() == session.broker,
        "OAuth: конфигурация изменилась; войдите заново"
    );
    exchange(
        &config,
        serde_json::json!({"grant_type":"refresh_token", "refresh_token":session.refresh_token}),
    )
    .await
}
pub(crate) async fn profile(net: &NetClient, token: &str) -> Result<crate::UserProfile> {
    let header = format!("OAuth {token}");
    let resp = net
        .get_bytes(
            "https://api.soundcloud.com/me",
            &[("Authorization", &header), ("Accept", "application/json")],
        )
        .await
        .map_err(|e| {
            let cat = rc_net::classify_network_error(&format!("{e:#}"));
            anyhow!("OAuth: профиль недоступен ({cat})")
        })?;
    match resp.status.as_u16() {
        401 => bail!("OAuth: профиль HTTP 401"),
        403 => bail!("OAuth: доступ к профилю отклонён (HTTP 403)"),
        429 => bail!("OAuth: ограничение запросов к профилю (HTTP 429)"),
        _ => {}
    }
    ensure!(
        resp.status.is_success(),
        "OAuth: профиль HTTP {}",
        resp.status.as_u16()
    );
    let mut value: serde_json::Value = resp
        .json()
        .map_err(|_| anyhow!("OAuth: неверный профиль"))?;
    normalize_resource_id(&mut value, "soundcloud:users:");
    let profile: crate::UserProfile =
        serde_json::from_value(value).map_err(|_| anyhow!("OAuth: неверный профиль"))?;
    ensure!(
        profile.id != 0,
        "OAuth: формат идентификатора профиля не поддерживается"
    );
    Ok(profile)
}

pub(crate) fn normalize_resource_id(value: &mut serde_json::Value, urn_prefix: &str) {
    if value.get("id").and_then(|v| v.as_u64()).unwrap_or_default() != 0 {
        return;
    }
    let id = value
        .get("urn")
        .and_then(|v| v.as_str())
        .and_then(|urn| urn.strip_prefix(urn_prefix))
        .and_then(|id| id.parse::<u64>().ok());
    if let (Some(id), Some(object)) = (id, value.as_object_mut()) {
        object.insert("id".into(), serde_json::json!(id));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pkce_rfc7636() {
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
    #[test]
    fn callback_checks_state_and_path() {
        let url = Url::parse("http://127.0.0.1:17891/oauth/callback").unwrap();
        assert_eq!(
            callback_code("/oauth/callback?code=abc&state=good", &url, "good")
                .unwrap()
                .as_deref(),
            Some("abc")
        );
        for target in [
            "/favicon.ico",
            "/oauth/callback?code=abc&state=bad",
            "/oauth/callback?code=abc&state=good&state=good",
            "//example.org/oauth/callback?code=abc&state=good",
        ] {
            assert!(callback_code(target, &url, "good").unwrap().is_none());
        }
        assert!(
            callback_code(
                "/oauth/callback?error=access_denied&state=good",
                &url,
                "good"
            )
            .is_err()
        );
    }
}
