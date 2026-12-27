use rc_net::{DesyncStrategy, NetConfig, NetMode};

/// Shared, UI-agnostic draft form for network/proxy/relay settings across both Auth screen
/// and Settings -> Network (and reused by both egui and GPUI frontends).
///
/// Guarantees:
/// - Switching `Direct -> UpstreamProxy` NEVER immediately submits an empty proxy or collapses the input field.
/// - Typed proxy / relay URLs are NEVER discarded on validation error or SQLite save failure.
/// - Apply/Retry stays enabled after any validation or storage failure until cleanly persisted.
#[derive(Debug, Clone)]
pub struct NetConfigDraft {
    pub mode: NetMode,
    pub use_doh: bool,
    pub use_cf_edge_pool: bool,
    pub auto_refresh_routes: bool,
    pub desync: DesyncStrategy,
    pub data_saver_mode: bool,
    pub upstream_proxy: String,
    pub mtproto_proxy: String,
    pub ws_proxy: String,
    pub api_relay_base: String,
    pub custom_doh_url: String,
    pub prefer_http1_fallback: bool,
    pub auth_proxy_oauth_providers: bool,
    pub zapret2_binary_path: String,
    pub zapret2_preset: rc_net::Zapret2Preset,
    pub zapret2_pinned_sha256: String,
    pub zapret2_autostart_task: bool,
    pub zapret2_status: Option<Result<String, String>>,
    pub dirty: bool,
    pub initialized: bool,
    pub last_validation_error: Option<String>,
    pub probe_testing: bool,
    pub probe_result: Option<Result<String, String>>,
}

impl Default for NetConfigDraft {
    fn default() -> Self {
        Self {
            mode: NetMode::AutoAntiBlock,
            use_doh: true,
            use_cf_edge_pool: true,
            auto_refresh_routes: true,
            desync: DesyncStrategy::Auto,
            data_saver_mode: false,
            upstream_proxy: String::new(),
            mtproto_proxy: String::new(),
            ws_proxy: String::new(),
            api_relay_base: String::new(),
            custom_doh_url: String::new(),
            prefer_http1_fallback: true,
            auth_proxy_oauth_providers: false,
            zapret2_binary_path: String::new(),
            zapret2_preset: rc_net::Zapret2Preset::default(),
            zapret2_pinned_sha256: String::new(),
            zapret2_autostart_task: false,
            zapret2_status: None,
            dirty: false,
            initialized: false,
            last_validation_error: None,
            probe_testing: false,
            probe_result: None,
        }
    }
}

impl NetConfigDraft {
    pub fn from_config(cfg: &NetConfig) -> Self {
        let mut d = Self::default();
        d.sync_from_saved(cfg);
        d
    }

    /// Initializes the draft once from the active saved `NetConfig`, or refreshes it when not dirty.
    pub fn ensure_initialized(&mut self, cfg: &NetConfig) {
        if !self.initialized {
            self.sync_from_saved(cfg);
        }
    }

    /// Overwrites draft fields with a cleanly persisted `NetConfig` and clears dirty/error flags.
    pub fn sync_from_saved(&mut self, cfg: &NetConfig) {
        self.mode = cfg.mode;
        self.use_doh = cfg.use_doh;
        self.use_cf_edge_pool = cfg.use_cf_edge_pool;
        self.auto_refresh_routes = cfg.auto_refresh_routes;
        self.desync = cfg.desync;
        self.data_saver_mode = cfg.data_saver_mode;
        self.upstream_proxy = cfg.upstream_proxy.clone().unwrap_or_default();
        self.mtproto_proxy = cfg.mtproto_proxy.clone().unwrap_or_default();
        self.ws_proxy = cfg.ws_proxy.clone().unwrap_or_default();
        self.api_relay_base = cfg.api_relay_base.clone().unwrap_or_default();
        self.custom_doh_url = cfg.custom_doh_url.clone().unwrap_or_default();
        self.prefer_http1_fallback = cfg.prefer_http1_fallback;
        self.auth_proxy_oauth_providers = cfg.auth_proxy_oauth_providers;
        self.zapret2_binary_path = cfg.zapret2_helper.binary_path.clone().unwrap_or_default();
        self.zapret2_preset = cfg.zapret2_helper.preset;
        self.zapret2_pinned_sha256 = cfg.zapret2_helper.pinned_sha256.clone().unwrap_or_default();
        self.zapret2_autostart_task = cfg.zapret2_helper.autostart_task;
        self.dirty = false;
        self.initialized = true;
        self.last_validation_error = None;
    }

    /// Handles mode toggle in UI. Returns `true` ONLY if the change is safe to auto-save immediately
    /// (for example switching to `Direct` or `AutoAntiBlock`), and `false` when switching into
    /// `UpstreamProxy` with an empty proxy URL so the user can enter their proxy without the
    /// input box collapsing or firing a bogus empty-proxy error!
    pub fn set_mode(&mut self, new_mode: NetMode, active_saved: &NetConfig) -> bool {
        if self.mode == new_mode {
            return false;
        }
        self.mode = new_mode;
        self.dirty = true;
        self.last_validation_error = None;
        self.probe_result = None;
        if new_mode == NetMode::UpstreamProxy && self.upstream_proxy.trim().is_empty() {
            return false;
        }
        if new_mode == NetMode::MtprotoProxy && self.mtproto_proxy.trim().is_empty() {
            return false;
        }
        if new_mode == NetMode::WsProxy && self.ws_proxy.trim().is_empty() {
            return false;
        }
        // If user already had valid proxy/relay text or switched to Direct/Auto without unsaved text edits,
        // check whether it validates cleanly before auto-applying.
        self.build_validated_config(active_saved).is_ok()
    }

    pub fn set_upstream_proxy(&mut self, value: String) {
        if self.upstream_proxy != value {
            self.upstream_proxy = value;
            self.dirty = true;
            self.last_validation_error = None;
            self.probe_result = None;
        }
    }

    pub fn set_api_relay_base(&mut self, value: String) {
        if self.api_relay_base != value {
            self.api_relay_base = value;
            self.dirty = true;
            self.last_validation_error = None;
            self.probe_result = None;
        }
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
        self.last_validation_error = None;
        self.probe_result = None;
    }

    /// True if draft differs from the currently active persisted `NetConfig` or had a failed save.
    pub fn has_unsaved_changes(&self, active_saved: &NetConfig) -> bool {
        if self.dirty || self.last_validation_error.is_some() {
            return true;
        }
        let saved_proxy = active_saved.upstream_proxy.as_deref().unwrap_or("").trim();
        let saved_relay = active_saved
            .api_relay_base
            .as_deref()
            .unwrap_or("")
            .trim()
            .trim_end_matches('/');
        self.mode != active_saved.mode
            || self.use_doh != active_saved.use_doh
            || self.use_cf_edge_pool != active_saved.use_cf_edge_pool
            || self.auto_refresh_routes != active_saved.auto_refresh_routes
            || self.desync != active_saved.desync
            || self.data_saver_mode != active_saved.data_saver_mode
            || self.upstream_proxy.trim() != saved_proxy
            || self.mtproto_proxy.trim()
                != active_saved.mtproto_proxy.as_deref().unwrap_or("").trim()
            || self.ws_proxy.trim() != active_saved.ws_proxy.as_deref().unwrap_or("").trim()
            || self.api_relay_base.trim().trim_end_matches('/') != saved_relay
            || self.custom_doh_url.trim()
                != active_saved.custom_doh_url.as_deref().unwrap_or("").trim()
            || self.prefer_http1_fallback != active_saved.prefer_http1_fallback
            || self.auth_proxy_oauth_providers != active_saved.auth_proxy_oauth_providers
            || self.zapret2_binary_path.trim()
                != active_saved.zapret2_helper.binary_path.as_deref().unwrap_or("").trim()
            || self.zapret2_preset != active_saved.zapret2_helper.preset
            || self.zapret2_pinned_sha256.trim()
                != active_saved.zapret2_helper.pinned_sha256.as_deref().unwrap_or("").trim()
            || self.zapret2_autostart_task != active_saved.zapret2_helper.autostart_task
    }

    /// Returns whether the Apply / Save button should be enabled right now.
    pub fn can_apply(&self, active_saved: &NetConfig, saving: bool) -> bool {
        if saving {
            return false;
        }
        self.has_unsaved_changes(active_saved)
    }

    /// Validates draft fields and returns a ready-to-save `NetConfig` based on `base`.
    /// On error, stores the inline error message and preserves every typed character in the draft.
    pub fn build_validated_config(&mut self, base: &NetConfig) -> Result<NetConfig, String> {
        let mut cfg = base.clone();
        cfg.mode = self.mode;
        cfg.use_doh = self.use_doh;
        cfg.use_cf_edge_pool = self.use_cf_edge_pool;
        cfg.auto_refresh_routes = self.auto_refresh_routes;
        cfg.desync = self.desync;
        cfg.data_saver_mode = self.data_saver_mode;
        cfg.prefer_http1_fallback = self.prefer_http1_fallback;
        cfg.auth_proxy_oauth_providers = self.auth_proxy_oauth_providers;
        cfg.zapret2_helper.binary_path = {
            let p = self.zapret2_binary_path.trim();
            (!p.is_empty()).then(|| p.to_string())
        };
        cfg.zapret2_helper.preset = self.zapret2_preset;
        cfg.zapret2_helper.pinned_sha256 = {
            let h = self.zapret2_pinned_sha256.trim();
            (!h.is_empty()).then(|| h.to_ascii_lowercase())
        };
        cfg.zapret2_helper.autostart_task = self.zapret2_autostart_task;

        let proxy_trim = self.upstream_proxy.trim();
        if proxy_trim.is_empty() {
            cfg.upstream_proxy = None;
        } else {
            match rc_net::validate_proxy_url(proxy_trim) {
                Ok(norm) => cfg.upstream_proxy = Some(norm),
                Err(e) => {
                    let msg = format!("{e:#}");
                    self.last_validation_error = Some(msg.clone());
                    self.dirty = true;
                    return Err(msg);
                }
            }
        }

        if cfg.mode == NetMode::UpstreamProxy && cfg.upstream_proxy.is_none() {
            let msg = "Для режима «Прокси» укажи адрес прокси (socks5://, http:// или https://)."
                .to_string();
            self.last_validation_error = Some(msg.clone());
            self.dirty = true;
            return Err(msg);
        }

        if cfg.mode == NetMode::MtprotoProxy {
            let msg = "MTProto работает только с Telegram. Выбери HTTP/SOCKS5 или WebSocket-прокси для SoundCloud.".to_string();
            self.last_validation_error = Some(msg.clone());
            self.dirty = true;
            return Err(msg);
        }

        let ws_trim = self.ws_proxy.trim();
        if ws_trim.is_empty() {
            cfg.ws_proxy = None;
        } else {
            let entries: Vec<&str> = ws_trim
                .split([',', ';', '\n', '\r'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if entries.is_empty()
                || entries.iter().any(|entry| {
                    let Some(rest) = entry
                        .strip_prefix("ws://")
                        .or_else(|| entry.strip_prefix("wss://"))
                    else {
                        return true;
                    };
                    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
                    host.is_empty()
                        || host.contains('@')
                        || entry.contains('#')
                        || entry.chars().any(char::is_whitespace)
                })
            {
                let msg = "Каждый WS-прокси должен быть валидным ws:// или wss:// URL (можно через запятую)".to_string();
                self.last_validation_error = Some(msg.clone());
                self.dirty = true;
                return Err(msg);
            }
            cfg.ws_proxy = Some(entries.join(", "));
        }
        if cfg.mode == NetMode::WsProxy && cfg.ws_proxy.is_none() {
            let msg = "Для режима «WS Proxy» укажи адрес прокси (wss://host/path).".to_string();
            self.last_validation_error = Some(msg.clone());
            self.dirty = true;
            return Err(msg);
        }

        let relay_trim = self.api_relay_base.trim();
        if relay_trim.is_empty() {
            cfg.api_relay_base = None;
        } else {
            match rc_net::validate_api_relay_url(relay_trim) {
                Ok(norm) => cfg.api_relay_base = Some(norm),
                Err(e) => {
                    let msg = format!("{e:#}");
                    self.last_validation_error = Some(msg.clone());
                    self.dirty = true;
                    return Err(msg);
                }
            }
        }

        let doh_trim = self.custom_doh_url.trim();
        if doh_trim.is_empty() {
            cfg.custom_doh_url = None;
        } else {
            match rc_net::validate_doh_url(doh_trim) {
                Ok(norm) => cfg.custom_doh_url = Some(norm),
                Err(e) => {
                    let msg = format!("{e:#}");
                    self.last_validation_error = Some(msg.clone());
                    self.dirty = true;
                    return Err(msg);
                }
            }
        }

        self.last_validation_error = None;
        Ok(cfg)
    }

    /// Updates draft state after asynchronous SQLite persistence completes.
    /// On error, keeps `dirty = true` and preserves all user input so Retry stays immediately clickable!
    pub fn on_save_result(&mut self, result: Result<&NetConfig, &str>) {
        match result {
            Ok(saved) => self.sync_from_saved(saved),
            Err(err) => {
                self.dirty = true;
                self.last_validation_error = Some(err.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_direct_to_proxy_keeps_input_open_without_empty_submit() {
        let saved = NetConfig {
            mode: NetMode::Direct,
            upstream_proxy: None,
            ..Default::default()
        };
        let mut draft = NetConfigDraft::from_config(&saved);
        let should_autosave = draft.set_mode(NetMode::UpstreamProxy, &saved);
        assert!(
            !should_autosave,
            "switching Direct -> Proxy with empty proxy must NOT fire empty submit"
        );
        assert_eq!(draft.mode, NetMode::UpstreamProxy);
        assert!(draft.dirty);
        assert!(draft.last_validation_error.is_none());

        // User pastes valid SOCKS5 proxy
        draft.set_upstream_proxy("socks5://127.0.0.1:1080".into());
        assert!(draft.can_apply(&saved, false));
        let built = draft.build_validated_config(&saved).unwrap();
        assert_eq!(built.mode, NetMode::UpstreamProxy);
        assert_eq!(
            built.upstream_proxy.as_deref(),
            Some("socks5://127.0.0.1:1080")
        );
    }

    #[test]
    fn db_save_failure_preserves_typed_text_and_keeps_retry_enabled() {
        let saved = NetConfig::default();
        let mut draft = NetConfigDraft::from_config(&saved);
        draft.set_mode(NetMode::UpstreamProxy, &saved);
        draft.set_upstream_proxy("http://127.0.0.1:8080".into());
        let _built = draft.build_validated_config(&saved).unwrap();

        // Simulate SQLite write error
        draft.on_save_result(Err("SQLITE_BUSY"));
        assert_eq!(draft.upstream_proxy, "http://127.0.0.1:8080");
        assert_eq!(draft.mode, NetMode::UpstreamProxy);
        assert!(draft.dirty);
        assert!(
            draft.can_apply(&saved, false),
            "Retry must stay enabled after DB failure"
        );
        assert!(
            draft
                .last_validation_error
                .as_deref()
                .unwrap()
                .contains("SQLITE_BUSY")
        );

        // Retry succeeds
        let mut persisted = saved.clone();
        persisted.mode = NetMode::UpstreamProxy;
        persisted.upstream_proxy = Some("http://127.0.0.1:8080".into());
        draft.on_save_result(Ok(&persisted));
        assert!(!draft.dirty);
        assert!(draft.last_validation_error.is_none());
        assert!(!draft.can_apply(&persisted, false));
    }

    #[test]
    fn invalid_proxy_preserves_text_and_sets_inline_error() {
        let saved = NetConfig::default();
        let mut draft = NetConfigDraft::from_config(&saved);
        draft.set_upstream_proxy("ftp://bad-scheme:21".into());
        let err = draft.build_validated_config(&saved).unwrap_err();
        assert!(!err.is_empty());
        assert_eq!(draft.upstream_proxy, "ftp://bad-scheme:21");
        assert!(draft.dirty);
        assert!(draft.last_validation_error.is_some());
    }

    #[test]
    fn custom_doh_url_validates_and_tracks_unsaved_changes() {
        let saved = NetConfig::default();
        let mut draft = NetConfigDraft::from_config(&saved);
        draft.custom_doh_url = "http://insecure.example/dns-query".into();
        draft.mark_dirty();
        assert!(draft.build_validated_config(&saved).is_err());
        assert_eq!(draft.custom_doh_url, "http://insecure.example/dns-query");

        draft.custom_doh_url = "https://dns.adguard-dns.com/resolve".into();
        draft.mark_dirty();
        assert!(draft.has_unsaved_changes(&saved));
        let built = draft.build_validated_config(&saved).unwrap();
        assert_eq!(
            built.custom_doh_url.as_deref(),
            Some("https://dns.adguard-dns.com/resolve")
        );
    }
}
