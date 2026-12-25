//! Unified SoundCloud API client rewritten from scratch (zero WebView2, zero oauth-broker).

pub mod catalog;
pub mod client_meta;
pub mod error;
pub mod social;
pub mod transport;

pub use error::{ApiError, ApiOp, MutationOutcome, SessionVerifyError};
pub use social::can_confirm_like_from_first_page;

use crate::models::UserProfile;
use crate::sc_api::client_meta::{ClientMeta, RecentRefresh, fetch_fresh_client_meta};
use crate::sc_api::transport::{
    build_api_url, build_request_headers, is_mutation_method, maybe_body_bytes,
    parse_mutation_response, parse_retry_after, with_client_meta,
};
use crate::sc_auth::{
    AuthError, LoginStage, detect_installed_browser_ua, mark_sc_logout_for_signin_profile,
    parse_cookie_header_extras, parse_oauth_token_input, reset_signin_profile,
    scan_gecko_soundcloud_cookies, sign_in_via_browser,
};
use crate::storage::{SocialKind, Storage};
use anyhow::{Context, Result, anyhow};
use http::Method;
use parking_lot::RwLock;
use rc_net::NetClient;
use serde_json::Value;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use url::Url;

const CLIENT_META_KEY: &str = "sc_client_meta_v2";

pub struct SoundCloudApi {
    pub(crate) net: Arc<NetClient>,
    pub(crate) storage: Arc<Storage>,
    pub(crate) api_base: String,
    #[cfg(test)]
    pub(crate) allow_loopback: bool,
    #[cfg(test)]
    pub(crate) test_meta_override: parking_lot::Mutex<Option<ClientMeta>>,
    meta: RwLock<ClientMeta>,
    meta_refresh: Mutex<Option<RecentRefresh>>,
    pub(crate) playlist_edits: [Mutex<()>; 32],
    pub(crate) session_epoch: parking_lot::Mutex<u64>,
    pub(crate) oauth_token: RwLock<Option<String>>,
    profile: RwLock<Option<UserProfile>>,
    preferred_browser: RwLock<Option<String>>,
}

impl SoundCloudApi {
    pub fn new(net: Arc<NetClient>, storage: Arc<Storage>) -> Arc<Self> {
        let cached_meta = storage
            .get_json::<ClientMeta>(CLIENT_META_KEY)
            .filter(|m| m.has_valid_client_id())
            .unwrap_or_else(|| ClientMeta {
                client_id: storage.load_client_id().unwrap_or_default(),
                app_version: String::new(),
                updated_at: 0,
            });
        let cached_token = storage.load_oauth_token();
        let cached_profile = cached_token
            .as_ref()
            .and_then(|_| storage.get_json::<UserProfile>("cached_profile"));
        let preferred_browser = storage.get_json::<String>("preferred_login_browser_v2");
        if let Some(ref prof) = cached_profile {
            if let Some((cookies, ua)) = storage.load_sc_cookies(prof.id) {
                net.replace_sc_cookies(cookies);
                if ua.is_some() {
                    net.set_browser_user_agent(ua);
                } else if let Some(detected) =
                    detect_installed_browser_ua(preferred_browser.as_deref())
                {
                    net.set_browser_user_agent(Some(detected));
                }
            } else if let Some(detected) =
                detect_installed_browser_ua(preferred_browser.as_deref())
            {
                net.set_browser_user_agent(Some(detected));
            }
        }
        Arc::new(Self {
            net,
            storage,
            api_base: error::API_V2_BASE.to_string(),
            #[cfg(test)]
            allow_loopback: false,
            #[cfg(test)]
            test_meta_override: parking_lot::Mutex::new(None),
            meta: RwLock::new(cached_meta),
            meta_refresh: Mutex::new(None),
            playlist_edits: std::array::from_fn(|_| Mutex::new(())),
            session_epoch: parking_lot::Mutex::new(0),
            oauth_token: RwLock::new(cached_token),
            profile: RwLock::new(cached_profile),
            preferred_browser: RwLock::new(preferred_browser),
        })
    }

    pub fn net(&self) -> Arc<NetClient> {
        self.net.clone()
    }

    pub fn storage(&self) -> Arc<Storage> {
        self.storage.clone()
    }

    pub fn has_token(&self) -> bool {
        self.oauth_token.read().is_some()
    }

    pub fn session_generation(&self) -> u64 {
        *self.session_epoch.lock()
    }

    pub fn current_profile(&self) -> Option<UserProfile> {
        self.profile.read().clone()
    }

    pub fn preferred_browser_id(&self) -> Option<String> {
        self.preferred_browser.read().clone()
    }

    pub fn set_preferred_browser_id(&self, id: Option<String>) {
        let cleaned = id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        *self.preferred_browser.write() = cleaned.clone();
        match cleaned {
            Some(v) => {
                let _ = self.storage.set_json("preferred_login_browser_v2", &v);
            }
            None => {
                let _ = self.storage.set_json("preferred_login_browser_v2", &String::new());
            }
        }
    }

    pub fn account_social_ids(&self, kind: SocialKind) -> HashSet<u64> {
        self.current_profile()
            .and_then(|p| self.storage.social_ids(p.id, kind).ok())
            .unwrap_or_default()
    }

    pub(crate) fn require_account(&self, user: u64) -> Result<()> {
        anyhow::ensure!(
            self.current_profile().is_some_and(|p| p.id == user),
            ApiError::AccountChanged
        );
        Ok(())
    }

    pub(crate) fn auth_header_value(&self) -> Option<String> {
        self.oauth_token
            .read()
            .as_ref()
            .map(|t| format!("OAuth {t}"))
    }

    pub(crate) fn client_meta_snapshot(&self) -> ClientMeta {
        self.meta.read().clone()
    }

    pub(crate) fn persist_sc_cookies(&self, account_id: u64) {
        let cookies = self.net.export_sc_cookies();
        let ua = self.net.browser_user_agent();
        if cookies.is_empty() && ua.is_none() {
            return;
        }
        if let Err(err) = self
            .storage
            .save_sc_cookies(account_id, &cookies, ua.as_deref())
        {
            tracing::warn!("Failed to persist SoundCloud cookies via DPAPI: {err:#}");
        }
    }

    pub(crate) fn persist_sc_cookies_for_current_account(&self) {
        if let Some(prof) = self.current_profile() {
            self.persist_sc_cookies(prof.id);
        }
    }

    pub fn logout(&self) -> Result<()> {
        let mut epoch = self.session_epoch.lock();
        *epoch = epoch.wrapping_add(1);
        *self.oauth_token.write() = None;
        *self.profile.write() = None;
        self.net.clear_sc_cookies();
        // Keep the isolated sign-in browser profile (Google/Apple sessions & cache);
        // only mark SoundCloud oauth_token to be cleared on next browser open.
        mark_sc_logout_for_signin_profile(&self.storage.paths().root);
        self.storage.clear_oauth_token()
    }

    /// Explicitly deletes the persistent sign-in browser profile (cookies + Google/Apple sessions + cache).
    pub fn reset_browser_signin_profile(&self) {
        reset_signin_profile(&self.storage.paths().root);
    }

    pub fn cancel_login(&self) {
        let mut epoch = self.session_epoch.lock();
        *epoch = epoch.wrapping_add(1);
    }

    pub(crate) fn build_api_headers(
        &self,
        auth: Option<&str>,
        has_body: bool,
    ) -> Vec<(&'static str, String)> {
        let datadome_cid = self
            .net
            .sc_cookie_value("https://api-v2.soundcloud.com/", "datadome");
        let ua = self.net.browser_user_agent();
        build_request_headers(auth, datadome_cid.as_deref(), ua.as_deref(), has_body)
    }

    pub async fn ensure_client_id(&self) -> Result<String> {
        {
            let current = self.meta.read();
            if current.has_valid_client_id() {
                return Ok(current.client_id.clone());
            }
        }
        Ok(self.refresh_client_meta(None).await?.client_id)
    }

    /// Ensures both `client_id` and `app_version` (`window.__sc_version`) are populated
    /// and cached in `sc_client_meta_v2`.
    pub async fn ensure_client_meta(&self) -> Result<ClientMeta> {
        {
            let current = self.meta.read();
            if current.is_complete() {
                return Ok(current.clone());
            }
        }
        self.refresh_client_meta(None).await
    }

    /// Background startup helper: refreshes `ClientMeta` when incomplete or older than 24 hours
    /// so `app_version` and `client_id` never rot across days/weeks of cached sessions.
    pub async fn ensure_client_meta_fresh(&self) -> Result<ClientMeta> {
        let stale_cid = {
            let current = self.meta.read();
            if current.is_complete() && !current.is_stale(24 * 3600) {
                return Ok(current.clone());
            }
            current.has_valid_client_id().then(|| current.client_id.clone())
        };
        self.refresh_client_meta(stale_cid.as_deref()).await
    }

    async fn refresh_client_meta(&self, rejected_cid: Option<&str>) -> Result<ClientMeta> {
        #[cfg(test)]
        if self.allow_loopback {
            let next_meta = self.test_meta_override.lock().clone();
            if let Some(next_meta) = next_meta {
                return self
                    .refresh_client_meta_with(rejected_cid, || async move { Ok(next_meta) })
                    .await;
            }
            return Err(anyhow!("loopback test meta refresh disabled"));
        }
        self.refresh_client_meta_with(rejected_cid, || fetch_fresh_client_meta(&self.net))
            .await
    }

    async fn refresh_client_meta_with<F, Fut>(
        &self,
        rejected_cid: Option<&str>,
        fetch: F,
    ) -> Result<ClientMeta>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<ClientMeta>>,
    {
        let mut guard = self.meta_refresh.lock().await;
        {
            let current = self.meta.read();
            if current.is_complete() && rejected_cid != Some(current.client_id.as_str()) {
                return Ok(current.clone());
            }
            if let Some(recent) = guard.as_ref()
                && recent.rejected_client_id.as_deref() == rejected_cid
                && recent.at.elapsed() < Duration::from_secs(5)
            {
                if recent.succeeded && current.is_complete() {
                    return Ok(current.clone());
                }
                return Err(anyhow!("SoundCloud client_id временно недоступен"));
            }
        }
        let fresh = fetch().await;
        *guard = Some(RecentRefresh {
            at: Instant::now(),
            rejected_client_id: rejected_cid.map(str::to_owned),
            succeeded: fresh.is_ok(),
        });
        let fresh = fresh?;
        let _ = self.storage.save_client_id(&fresh.client_id);
        let _ = self.storage.set_json(CLIENT_META_KEY, &fresh);
        *self.meta.write() = fresh.clone();
        Ok(fresh)
    }

    pub(crate) fn public_api_base(&self) -> Option<String> {
        let raw = self.net.config().api_relay_base?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        #[cfg(test)]
        if let Ok(parsed) = Url::parse(trimmed)
            && parsed.scheme() == "http"
            && parsed.host_str() == Some("127.0.0.1")
            && parsed.username().is_empty()
            && parsed.password().is_none()
        {
            return Some(trimmed.trim_end_matches('/').to_string());
        }
        rc_net::validate_api_relay_url(trimmed).ok()
    }

    pub(crate) async fn get_api_value(&self, path_and_query: &str) -> Result<Value> {
        let url = build_api_url(
            &self.api_base,
            path_and_query,
            #[cfg(test)]
            self.allow_loopback,
        )?;
        let (generation, auth) = {
            let g = self.session_epoch.lock();
            (*g, self.auth_header_value())
        };
        self.fetch_api_value(url, auth, generation).await
    }

    pub(crate) async fn get_public_api_value(&self, path_and_query: &str) -> Result<Value> {
        let Some(base) = self.public_api_base() else {
            return self.get_api_value(path_and_query).await;
        };
        anyhow::ensure!(
            path_and_query.starts_with('/') && !path_and_query.starts_with("//"),
            "Публичный API-релей принимает только относительные GET-пути"
        );
        let full = Url::parse(&format!("{base}{path_and_query}"))
            .map_err(|_| anyhow!("Некорректный адрес публичного API"))?;
        let generation = self.session_generation();
        let initial = self.client_meta_snapshot();
        let req_url = if initial.has_valid_client_id() {
            with_client_meta(full.clone(), &initial)
        } else {
            full.clone()
        };
        let headers = [("Accept", "application/json, text/javascript, */*; q=0.01")];
        let resp = self
            .net
            .get_bytes(req_url.as_str(), &headers)
            .await
            .map_err(|e| anyhow!("Публичный API-релей недоступен: {e:#}"))?;
        anyhow::ensure!(self.session_generation() == generation, "Аккаунт изменился");
        if matches!(resp.status.as_u16(), 401 | 403)
            && let Ok(fresh) = self
                .refresh_client_meta(initial.has_valid_client_id().then_some(initial.client_id.as_str()))
                .await
        {
            anyhow::ensure!(self.session_generation() == generation, "Аккаунт изменился");
            let retry_url = with_client_meta(full, &fresh);
            let retry = self.net.get_bytes(retry_url.as_str(), &headers).await?;
            anyhow::ensure!(self.session_generation() == generation, "Аккаунт изменился");
            if retry.status.is_success() {
                return retry.json();
            }
            anyhow::bail!("Публичный API-релей ответил HTTP {}", retry.status);
        }
        if !resp.status.is_success() {
            anyhow::bail!("Публичный API-релей ошибка HTTP {}", resp.status);
        }
        resp.json()
    }

    fn request_auth<'a>(&self, auth: Option<&'a str>, _url: &Url) -> Option<&'a str> {
        // Loopback HTTP mock tests exercise responses without transmitting credentials.
        #[cfg(test)]
        if self.allow_loopback && _url.scheme() == "http" && _url.host_str() == Some("127.0.0.1") {
            return None;
        }
        auth
    }

    pub(crate) async fn fetch_api_value(
        &self,
        full: Url,
        auth: Option<String>,
        generation: u64,
    ) -> Result<Value> {
        let mut meta = if auth.is_some() {
            self.client_meta_snapshot()
        } else {
            let cid = self.ensure_client_id().await?;
            let mut snap = self.client_meta_snapshot();
            snap.client_id = cid;
            snap
        };
        let original_cid = meta.client_id.clone();
        let mut tried_without_cid = meta.client_id.is_empty();
        let cookies_rev_before = self.net.sc_cookies_revision();

        for attempt in 0..3 {
            anyhow::ensure!(self.session_generation() == generation, "Аккаунт изменился");
            let url = with_client_meta(full.clone(), &meta);
            let owned_headers =
                self.build_api_headers(self.request_auth(auth.as_deref(), &url), false);
            let headers: Vec<(&str, &str)> = owned_headers
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .collect();
            let resp = self.net.get_bytes(url.as_str(), &headers).await?;
            anyhow::ensure!(self.session_generation() == generation, "Аккаунт изменился");
            if resp.status.is_success() {
                if self.net.sc_cookies_revision() != cookies_rev_before {
                    self.persist_sc_cookies_for_current_account();
                }
                if meta.client_id.is_empty() && !original_cid.is_empty() {
                    let mut cached = self.meta.write();
                    if cached.client_id == original_cid {
                        cached.client_id.clear();
                        let _ = self.storage.save_client_id("");
                    }
                }
                return resp.json();
            }
            if resp.status.as_u16() == 429 {
                let seconds = parse_retry_after(&resp.headers);
                if attempt < 2 && seconds <= 5 {
                    tokio::time::sleep(Duration::from_secs(seconds)).await;
                    continue;
                }
                anyhow::bail!(
                    "SoundCloud временно ограничил запросы (HTTP 429). Повтори через {seconds} с."
                );
            }
            if attempt < 2 && matches!(resp.status.as_u16(), 401 | 403) {
                if auth.is_some() && !tried_without_cid {
                    tried_without_cid = true;
                    meta.client_id.clear();
                    continue;
                }
                if let Ok(fresh) = self
                    .refresh_client_meta((!meta.client_id.is_empty()).then_some(meta.client_id.as_str()))
                    .await
                {
                    meta = fresh;
                    continue;
                }
            }
            anyhow::bail!(
                "SoundCloud API ответил HTTP {}. Повтори загрузку; при HTTP 401 войди заново.",
                resp.status
            );
        }
        unreachable!("fetch_api_value loop always returns")
    }

    pub(crate) async fn mutate_api_json(
        &self,
        op: ApiOp,
        method: Method,
        path_and_query: &str,
        json_body: Option<Value>,
        track_url: Option<&str>,
    ) -> std::result::Result<Value, ApiError> {
        let full = build_api_url(
            &self.api_base,
            path_and_query,
            #[cfg(test)]
            self.allow_loopback,
        )
        .map_err(|e| ApiError::BadResponse {
            op,
            detail: e.to_string(),
        })?;
        let body_bytes = maybe_body_bytes(json_body).map_err(|e| ApiError::BadResponse {
            op,
            detail: e.to_string(),
        })?;

        let generation = self.session_generation();
        let mut meta = match self.ensure_client_meta().await {
            Ok(fresh) => fresh,
            Err(_) => self.client_meta_snapshot(),
        };
        let cookies_rev_before = self.net.sc_cookies_revision();

        for attempt in 0..2 {
            let (epoch, auth) = {
                let g = self.session_epoch.lock();
                if *g != generation {
                    return Err(ApiError::AccountChanged);
                }
                let auth = self.auth_header_value().ok_or(ApiError::NotAuthenticated)?;
                (*g, auth)
            };
            let url = with_client_meta(full.clone(), &meta);
            let owned_headers = self.build_api_headers(
                self.request_auth(Some(auth.as_str()), &url),
                body_bytes.is_some(),
            );
            let headers: Vec<(&str, &str)> = owned_headers
                .iter()
                .map(|(k, v)| (*k, v.as_str()))
                .collect();
            debug_assert!(is_mutation_method(&method));

            // Strictly no redirects for mutations and no blind retries on network drop.
            let resp = self
                .net
                .request_no_redirect(method.clone(), url.as_str(), &headers, body_bytes.clone())
                .await
                .map_err(|e| {
                    let detail = format!("{e:#}");
                    let category = rc_net::classify_network_error(&detail).to_string();
                    ApiError::UncertainNetwork {
                        op,
                        category,
                        detail,
                    }
                })?;

            if *self.session_epoch.lock() != epoch {
                return Err(ApiError::AccountChanged);
            }

            let parsed = parse_mutation_response(op, &resp, track_url);
            let is_like_op = matches!(op, ApiOp::LikeTrack | ApiOp::UnlikeTrack);
            let should_try_meta_refresh = attempt == 0
                && matches!(
                    parsed,
                    Err(ApiError::SessionExpired(_)) | Err(ApiError::Forbidden { .. })
                );
            if should_try_meta_refresh
                && let Ok(fresh) = self
                    .refresh_client_meta((!meta.client_id.is_empty()).then_some(meta.client_id.as_str()))
                    .await
            {
                let meta_changed =
                    fresh.client_id != meta.client_id || fresh.app_version != meta.app_version;
                let allow_retry = if is_like_op {
                    meta.uses_fallback_app_version() || meta_changed
                } else {
                    fresh.client_id != meta.client_id
                };
                if allow_retry && meta_changed {
                    meta = fresh;
                    continue;
                }
            }

            if self.net.sc_cookies_revision() != cookies_rev_before {
                self.persist_sc_cookies_for_current_account();
            }
            return parsed;
        }
        unreachable!("mutate_api_json loop always returns")
    }

    /// Validates the persisted session via `GET /me`, separating real `401` from transient failures.
    pub async fn verify_saved_session_status(
        &self,
    ) -> std::result::Result<UserProfile, SessionVerifyError> {
        let (generation, auth) = {
            let g = self.session_epoch.lock();
            let auth = self
                .auth_header_value()
                .ok_or(SessionVerifyError::MissingToken)?;
            (*g, auth)
        };
        let meta = self.client_meta_snapshot();
        let cookies_rev_before = self.net.sc_cookies_revision();
        let full = build_api_url(
            &self.api_base,
            "/me",
            #[cfg(test)]
            self.allow_loopback,
        )
        .map_err(|e| SessionVerifyError::Transient(e.to_string()))?;
        let url = with_client_meta(full.clone(), &meta);
        let owned_headers =
            self.build_api_headers(self.request_auth(Some(auth.as_str()), &url), false);
        let headers: Vec<(&str, &str)> = owned_headers
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();
        let resp = self
            .net
            .get_bytes(url.as_str(), &headers)
            .await
            .map_err(|e| SessionVerifyError::Transient(e.to_string()))?;

        let final_resp = if resp.status.as_u16() == 401 {
            match self
                .refresh_client_meta((!meta.client_id.is_empty()).then_some(meta.client_id.as_str()))
                .await
            {
                Ok(fresh) => {
                    let retry_url = with_client_meta(full, &fresh);
                    let retry = self
                        .net
                        .get_bytes(retry_url.as_str(), &headers)
                        .await
                        .map_err(|e| SessionVerifyError::Transient(e.to_string()))?;
                    if retry.status.as_u16() == 401 {
                        return Err(SessionVerifyError::Unauthorized(
                            "SoundCloud отклонил сессию (HTTP 401)".into(),
                        ));
                    }
                    retry
                }
                Err(e) => return Err(SessionVerifyError::Transient(e.to_string())),
            }
        } else {
            resp
        };

        if !final_resp.status.is_success() {
            return Err(SessionVerifyError::Transient(format!(
                "SoundCloud API HTTP {}",
                final_resp.status
            )));
        }

        let profile: UserProfile = final_resp
            .json()
            .map_err(|e| SessionVerifyError::Transient(e.to_string()))?;
        if profile.id == 0 {
            return Err(SessionVerifyError::Transient(
                "Недействительный профиль SoundCloud".into(),
            ));
        }
        if *self.session_epoch.lock() != generation {
            return Err(SessionVerifyError::Transient("Аккаунт изменился".into()));
        }
        let cookies_updated_by_me = self.net.sc_cookies_revision() != cookies_rev_before;
        // If `cached_profile` was absent at startup, hydrate persisted cookies + UA for this account now,
        // while preserving any fresh Set-Cookie headers that `GET /me` just delivered.
        if self.profile.read().is_none()
            && let Some((saved_cookies, saved_ua)) = self.storage.load_sc_cookies(profile.id)
        {
            let fresh_from_me = if cookies_updated_by_me {
                self.net.export_sc_cookies()
            } else {
                Vec::new()
            };
            self.net.replace_sc_cookies(saved_cookies);
            if !fresh_from_me.is_empty() {
                self.net.update_sc_cookies(fresh_from_me);
            }
            if self.net.browser_user_agent().is_none() && saved_ua.is_some() {
                self.net.set_browser_user_agent(saved_ua);
            }
        }
        if self.net.browser_user_agent().is_none()
            && let Some(detected) = detect_installed_browser_ua(self.preferred_browser_id().as_deref())
        {
            self.net.set_browser_user_agent(Some(detected));
        }
        let _ = self.storage.set_json("cached_profile", &profile);
        *self.profile.write() = Some(profile.clone());
        if cookies_updated_by_me {
            self.persist_sc_cookies(profile.id);
        }
        Ok(profile)
    }

    pub async fn verify_saved_session(&self) -> Result<UserProfile> {
        self.verify_saved_session_status()
            .await
            .map_err(|e| anyhow!("{e}"))
    }

    /// Launches the real default (or chosen) browser window with Rustsound's local PAC bypass bridge.
    pub async fn login_via_browser(&self) -> Result<UserProfile> {
        self.login_via_browser_with_stage(None, None, |_| {}).await
    }

    pub async fn login_via_browser_with_stage<S>(
        &self,
        preferred_browser_id: Option<&str>,
        prefill_email: Option<&str>,
        on_stage: S,
    ) -> Result<UserProfile>
    where
        S: FnMut(LoginStage),
    {
        let generation = self.session_generation();
        let pref = preferred_browser_id
            .map(str::to_owned)
            .or_else(|| self.preferred_browser_id());
        sign_in_via_browser(
            self.net.clone(),
            &self.storage.paths().root,
            pref.as_deref(),
            prefill_email,
            on_stage,
            |session| async move {
                anyhow::ensure!(self.session_generation() == generation, AuthError::Cancelled);
                let token = session
                    .oauth_token
                    .ok_or(AuthError::InvalidSession("Cookie oauth_token не найдена".into()))?;
                if !session.cookies.is_empty() {
                    self.net.replace_sc_cookies(session.cookies);
                }
                if let Some(ua) = session.user_agent {
                    self.net.set_browser_user_agent(Some(ua));
                }
                self.login_with_token(&token).await
            },
        )
        .await
    }

    /// Explicit click-only import from unencrypted Firefox/Gecko profiles (never called on startup).
    pub async fn login_from_firefox<S>(&self, mut on_stage: S) -> Result<(UserProfile, String)>
    where
        S: FnMut(LoginStage),
    {
        let generation = self.session_generation();
        on_stage(LoginStage::ScanningBrowsers);
        let scan = tokio::task::spawn_blocking(scan_gecko_soundcloud_cookies)
            .await
            .context("Не удалось просканировать профили Firefox")?;
        anyhow::ensure!(self.session_generation() == generation, AuthError::Cancelled);

        let mut last_err = None;
        for cand in scan.candidates {
            anyhow::ensure!(self.session_generation() == generation, AuthError::Cancelled);
            on_stage(LoginStage::ImportingFromBrowser(cand.browser.clone()));
            self.net.replace_sc_cookies(cand.cookies);
            if let Some(ua) = cand.user_agent {
                self.net.set_browser_user_agent(Some(ua));
            }
            match tokio::time::timeout(
                Duration::from_secs(45),
                self.login_with_token(&cand.token),
            )
            .await
            {
                Ok(Ok(profile)) => return Ok((profile, cand.browser)),
                Ok(Err(err)) => last_err = Some(err),
                Err(_) => {
                    last_err = Some(anyhow!(
                        "Таймаут проверки сессии из {} (45 с). Проверь настройки обхода/прокси.",
                        cand.browser
                    ));
                }
            }
        }
        self.net.clear_sc_cookies();
        if let Some(err) = last_err {
            return Err(err);
        }
        anyhow::bail!("Вход в SoundCloud в Firefox/Zen/LibreWolf не найден. Войди через окно браузера.")
    }

    /// Validates an `oauth_token` (or full `Cookie:` string) against `GET /me` and persists under DPAPI.
    pub async fn login_with_token(&self, raw_input: &str) -> Result<UserProfile> {
        let token = parse_oauth_token_input(raw_input).ok_or(AuthError::InvalidTokenFormat)?;
        let extra_cookies = parse_cookie_header_extras(raw_input);
        let generation = self.session_generation();
        let meta = self.client_meta_snapshot();
        let full = build_api_url(
            &self.api_base,
            "/me",
            #[cfg(test)]
            self.allow_loopback,
        )?;
        let auth_header = format!("OAuth {token}");
        if !extra_cookies.is_empty() {
            self.net.update_sc_cookies(extra_cookies);
        }
        if self.net.browser_user_agent().is_none()
            && let Some(detected) = detect_installed_browser_ua(self.preferred_browser_id().as_deref())
        {
            self.net.set_browser_user_agent(Some(detected));
        }
        let owned_headers = self.build_api_headers(Some(auth_header.as_str()), false);
        let headers: Vec<(&str, &str)> = owned_headers
            .iter()
            .map(|(k, v)| (*k, v.as_str()))
            .collect();

        let mut resp = self
            .net
            .get_bytes(with_client_meta(full.clone(), &meta).as_str(), &headers)
            .await
            .context("Ошибка сети при проверке токена SoundCloud")?;

        if matches!(resp.status.as_u16(), 401 | 403)
            && let Ok(fresh) = self
                .refresh_client_meta((!meta.client_id.is_empty()).then_some(meta.client_id.as_str()))
                .await
            && let Ok(retry) = self
                .net
                .get_bytes(with_client_meta(full, &fresh).as_str(), &headers)
                .await
        {
            resp = retry;
        }

        match resp.status.as_u16() {
            401 => {
                return Err(AuthError::InvalidSession(
                    "SoundCloud отклонил сессию (HTTP 401). Войди через браузер заново.".into(),
                )
                .into());
            }
            403 => {
                return Err(AuthError::InvalidSession(
                    "SoundCloud отклонил запрос (HTTP 403). Проверь подключение и попробуй вход через окно браузера.".into(),
                )
                .into());
            }
            429 => {
                return Err(AuthError::Network(
                    "SoundCloud ограничил частоту запросов (HTTP 429). Подожди немного и повтори.".into(),
                )
                .into());
            }
            code if !resp.status.is_success() => {
                return Err(AuthError::Network(format!(
                    "SoundCloud не подтвердил сессию (HTTP {code})."
                ))
                .into());
            }
            _ => {}
        }

        let profile: UserProfile = resp
            .json()
            .context("Некорректный ответ профиля SoundCloud")?;
        if profile.id == 0 {
            return Err(AuthError::InvalidSession("SoundCloud вернул пустой профиль".into()).into());
        }

        let cookies = self.net.export_sc_cookies();
        let ua = self.net.browser_user_agent();
        let mut current = self.session_epoch.lock();
        anyhow::ensure!(*current == generation, AuthError::Cancelled);
        self.storage
            .save_browser_session(&token, &profile, &cookies, ua.as_deref())?;
        *self.oauth_token.write() = Some(token);
        *self.profile.write() = Some(profile.clone());
        *current = current.wrapping_add(1);
        Ok(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn test_api(base_url: String) -> (Arc<SoundCloudApi>, std::path::PathBuf) {
        static TEST_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = TEST_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "rustsound-sc-api-{}-{}-{seq}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let paths = crate::AppPaths {
            db_path: root.join("rustsound.db"),
            is_portable: true,
            artwork_cache: root.join("art"),
            waveform_cache: root.join("wave"),
            audio_cache: root.join("audio"),
            downloads_dir: root.join("downloads"),
            themes_dir: root.join("themes"),
            root: root.clone(),
        };
        let net = NetClient::new(rc_net::NetConfig {
            mode: rc_net::NetMode::Direct,
            use_doh: false,
            use_cf_edge_pool: false,
            auto_refresh_routes: false,
            ..Default::default()
        });
        let storage = Storage::open_at(paths).unwrap();
        let mut inner = Arc::try_unwrap(SoundCloudApi::new(net, storage)).ok().unwrap();
        inner.api_base = base_url;
        inner.allow_loopback = true;
        *inner.meta.write() = ClientMeta {
            client_id: "01234567890123456789012345678901".into(),
            app_version: "1799999999".into(),
            updated_at: chrono::Utc::now().timestamp(),
        };
        (Arc::new(inner), root)
    }

    async fn spawn_mock_server(
        responses: Vec<(&'static str, &'static str, &'static str)>,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, extra_hdr, body) in responses {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 4096];
                let n = sock.read(&mut buf).await.unwrap();
                let first = String::from_utf8_lossy(&buf[..n])
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                seen.push(first);
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra_hdr}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
            }
            seen
        });
        (format!("http://127.0.0.1:{port}"), task)
    }

    #[tokio::test]
    async fn like_403_does_not_cascade_into_three_mutations() {
        let (base, server) = spawn_mock_server(vec![(
            "403 Forbidden",
            "",
            r#"{"error":"forbidden"}"#,
        )])
        .await;
        let (api, root) = test_api(base);
        let prof = UserProfile {
            id: 42,
            username: "tester".into(),
            ..Default::default()
        };
        *api.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api.profile.write() = Some(prof);

        let err = api.set_track_like(42, 777, true).await.unwrap_err();
        let api_err = err.downcast_ref::<ApiError>().expect("typed ApiError");
        assert!(matches!(api_err, ApiError::Forbidden { op: ApiOp::LikeTrack, .. }));

        let seen = server.await.unwrap();
        assert_eq!(seen.len(), 1, "must NOT cascade into multiple mutations on 403");
        assert!(seen[0].starts_with("PUT /users/42/track_likes/777?"));
        assert!(seen[0].contains("app_version=1799999999"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn manual_like_verification_reads_ids_without_writing_to_soundcloud() {
        let (base, server) = spawn_mock_server(vec![
            ("200 OK", "", r#"["soundcloud:tracks:777",42]"#),
            ("200 OK", "", r#"{"collection":[42]}"#),
        ]).await;
        let (api, root) = test_api(base);
        *api.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api.profile.write() = Some(UserProfile { id: 42, ..Default::default() });

        assert!(api.confirm_track_like(42, 777, true).await.unwrap());
        assert!(api.account_social_ids(SocialKind::Like).contains(&777));
        assert!(api.confirm_track_like(42, 777, false).await.unwrap());
        assert!(!api.account_social_ids(SocialKind::Like).contains(&777));
        let requests = server.await.unwrap();
        assert_eq!(requests.len(), 2);
        assert!(requests.iter().all(|request| request.starts_with("GET /me/track_likes/ids?")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn like_404_falls_back_once_to_me_endpoint_and_persists() {
        let (base, server) = spawn_mock_server(vec![
            ("404 Not Found", "", ""),
            ("200 OK", "", "OK"),
        ])
        .await;
        let (api, root) = test_api(base);
        let prof = UserProfile {
            id: 42,
            username: "tester".into(),
            ..Default::default()
        };
        *api.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api.profile.write() = Some(prof);

        api.set_track_like(42, 888, true).await.unwrap();
        assert!(api.account_social_ids(SocialKind::Like).contains(&888));

        let seen = server.await.unwrap();
        assert_eq!(seen.len(), 2);
        assert!(seen[0].starts_with("PUT /users/42/track_likes/888?"));
        assert!(seen[1].starts_with("PUT /me/track_likes/888?"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn like_datadome_403_returns_security_challenge_and_429_parses_retry_after() {
        let (base, server) = spawn_mock_server(vec![
            ("403 Forbidden", "X-Datadome: protected\r\n", r#"{"url":"https://geo.captcha-delivery.com/"}"#),
            ("429 Too Many Requests", "Retry-After: 25\r\n", ""),
        ])
        .await;
        let (api, root) = test_api(base);
        let prof = UserProfile {
            id: 42,
            username: "tester".into(),
            ..Default::default()
        };
        *api.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api.profile.write() = Some(prof);

        let e1 = api.set_track_like(42, 100, true).await.unwrap_err();
        assert!(matches!(e1.downcast_ref::<ApiError>(), Some(ApiError::SecurityChallenge { .. })));

        let e2 = api.set_track_like(42, 100, true).await.unwrap_err();
        assert!(matches!(
            e2.downcast_ref::<ApiError>(),
            Some(ApiError::RateLimited { retry_after_secs: 25, .. })
        ));
        server.await.unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn stale_app_version_triggers_single_meta_refresh_without_cascade() {
        // Case 1: legacy DB has empty app_version -> ensure_client_meta refreshes BEFORE sending mutation.
        let (base, server) = spawn_mock_server(vec![("200 OK", "", "OK")]).await;
        let (api, root) = test_api(base);
        *api.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api.profile.write() = Some(UserProfile {
            id: 42,
            username: "tester".into(),
            ..Default::default()
        });
        *api.meta.write() = ClientMeta {
            client_id: "01234567890123456789012345678901".into(),
            app_version: String::new(),
            updated_at: 0,
        };
        *api.test_meta_override.lock() = Some(ClientMeta {
            client_id: "01234567890123456789012345678901".into(),
            app_version: "1801234567".into(),
            updated_at: chrono::Utc::now().timestamp(),
        });

        api.set_track_like(42, 901, true).await.unwrap();
        let seen = server.await.unwrap();
        assert_eq!(seen.len(), 1);
        assert!(seen[0].contains("app_version=1801234567"), "{}", seen[0]);
        let _ = std::fs::remove_dir_all(&root);

        // Case 2: 403 with stale client_id triggers ONE meta refresh + single retry, never cascading.
        let (base2, server2) = spawn_mock_server(vec![
            ("403 Forbidden", "", r#"{"error":"stale client_id"}"#),
            ("200 OK", "", "OK"),
        ])
        .await;
        let (api2, root2) = test_api(base2);
        *api2.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api2.profile.write() = Some(UserProfile {
            id: 42,
            username: "tester".into(),
            ..Default::default()
        });
        *api2.test_meta_override.lock() = Some(ClientMeta {
            client_id: "NEW_CLIENT_ID_9876543210987654321".into(),
            app_version: "1802222222".into(),
            updated_at: chrono::Utc::now().timestamp(),
        });

        api2.set_track_like(42, 902, true).await.unwrap();
        let seen2 = server2.await.unwrap();
        assert_eq!(seen2.len(), 2, "must refresh once and retry once");
        assert!(seen2[0].contains("client_id=01234567890123456789012345678901"));
        assert!(seen2[1].contains("client_id=NEW_CLIENT_ID_9876543210987654321"));
        assert!(seen2[1].contains("app_version=1802222222"));
        let _ = std::fs::remove_dir_all(&root2);

        // Case 3: 403 when refreshed client_id + app_version are UNCHANGED must NOT retry.
        let (base3, server3) = spawn_mock_server(vec![(
            "403 Forbidden",
            "",
            r#"{"error":"forbidden"}"#,
        )])
        .await;
        let (api3, root3) = test_api(base3);
        *api3.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api3.profile.write() = Some(UserProfile {
            id: 42,
            username: "tester".into(),
            ..Default::default()
        });
        *api3.test_meta_override.lock() = Some(api3.client_meta_snapshot());

        let err3 = api3.set_track_like(42, 903, true).await.unwrap_err();
        assert!(matches!(
            err3.downcast_ref::<ApiError>(),
            Some(ApiError::Forbidden { .. })
        ));
        let seen3 = server3.await.unwrap();
        assert_eq!(seen3.len(), 1, "unchanged meta must NOT trigger a second mutation");
        let _ = std::fs::remove_dir_all(&root3);
    }

    #[tokio::test]
    async fn ensure_client_meta_fresh_refreshes_expired_meta() {
        let (api, root) = test_api("http://127.0.0.1:9".into());
        let old_ts = chrono::Utc::now().timestamp() - 48 * 3600;
        *api.meta.write() = ClientMeta {
            client_id: "01234567890123456789012345678901".into(),
            app_version: "1700000000".into(),
            updated_at: old_ts,
        };
        assert!(api.client_meta_snapshot().is_stale(24 * 3600));
        *api.test_meta_override.lock() = Some(ClientMeta {
            client_id: "01234567890123456789012345678901".into(),
            app_version: "1809999999".into(),
            updated_at: chrono::Utc::now().timestamp(),
        });

        let fresh = api.ensure_client_meta_fresh().await.unwrap();
        assert_eq!(fresh.app_version, "1809999999");
        assert!(!fresh.is_stale(24 * 3600));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn verify_saved_session_hydrates_cookies_without_cached_profile_and_persists_set_cookie() {
        let (base, server) = spawn_mock_server(vec![
            (
                "200 OK",
                "Set-Cookie: datadome=fresh_from_me_cookie; Domain=.soundcloud.com; Path=/; Secure\r\n",
                r#"{"id":42,"username":"hydrated"}"#,
            ),
            (
                "200 OK",
                "Set-Cookie: datadome=fresh_from_get_cookie; Domain=.soundcloud.com; Path=/; Secure\r\n",
                r#"{"collection":[]}"#,
            ),
        ])
        .await;
        let (api, root) = test_api(base);
        // Simulate saved session where cookies + token exist in SQLite, but cached_profile was not loaded.
        api.storage
            .save_sc_cookies(
                42,
                &[rc_net::SoundCloudCookie {
                    name: "datadome".into(),
                    value: "saved_dd_val".into(),
                    domain: ".soundcloud.com".into(),
                    path: "/".into(),
                    secure: true,
                    http_only: false,
                    expires: None,
                }],
                Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/141.0.0.0 Safari/537.36"),
            )
            .unwrap();
        *api.oauth_token.write() = Some("2-42-valid-token-value-12345".into());
        *api.profile.write() = None;
        api.net.clear_sc_cookies();

        // Confirm verify_saved_session_status hydrates saved cookies + UA for profile 42 even when cached_profile was absent.
        let profile = api.verify_saved_session_status().await.unwrap();
        assert_eq!(profile.id, 42);
        assert!(
            api.net
                .export_sc_cookies()
                .iter()
                .any(|c| c.name == "datadome" && c.value == "saved_dd_val"),
            "saved cookies for profile 42 must be hydrated into NetClient"
        );
        assert!(
            api.net
                .browser_user_agent()
                .as_deref()
                .is_some_and(|ua| ua.contains("Chrome/141")),
            "saved browser UA must be hydrated into NetClient"
        );

        // Also confirm GET via get_api_value succeeds and persists any jar cookie updates to SQLite.
        let _ = api.get_api_value("/me/likes/tracks?limit=1").await.unwrap();
        api.net.update_sc_cookies(vec![rc_net::SoundCloudCookie {
            name: "datadome".into(),
            value: "rotated_dd_val".into(),
            domain: ".soundcloud.com".into(),
            path: "/".into(),
            secure: true,
            http_only: false,
            expires: None,
        }]);
        api.persist_sc_cookies_for_current_account();
        let (stored, _) = api.storage.load_sc_cookies(42).unwrap();
        assert!(
            stored
                .iter()
                .any(|c| c.name == "datadome" && c.value == "rotated_dd_val"),
            "updated cookies must be persisted to SQLite"
        );

        let _ = server.await.unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}
