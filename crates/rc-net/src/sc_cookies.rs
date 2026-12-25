//! SoundCloud cookies are scoped by origin/path, and never sent to CDN or relay hosts.
use cookie_store::{CookieDomain, CookieExpiration, CookieStore};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoundCloudCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    /// Unix seconds; None means a session cookie.
    pub expires: Option<i64>,
}

impl std::fmt::Debug for SoundCloudCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SoundCloudCookie")
            .field("name", &self.name)
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

pub fn is_soundcloud_domain(domain: &str) -> bool {
    let domain = domain
        .strip_prefix('.')
        .unwrap_or(domain)
        .to_ascii_lowercase();
    domain == "soundcloud.com" || domain.ends_with(".soundcloud.com")
}

fn allowed_url(url: &Url) -> bool {
    url.scheme() == "https" && url.host_str().is_some_and(is_soundcloud_domain)
}

fn valid_pair(name: &str, value: &str) -> bool {
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value);
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        && value.bytes().all(|b| {
            b == 0x21
                || (0x23..=0x2b).contains(&b)
                || (0x2d..=0x3a).contains(&b)
                || (0x3c..=0x5b).contains(&b)
                || (0x5d..=0x7e).contains(&b)
        })
}

fn is_soundcloud_api_cookie(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "datadome" | "oauth_token" | "sclocale"
    ) || lower.starts_with("sc_")
        || lower.starts_with("_soundcloud")
        || lower.starts_with("dd_")
}

#[derive(Default)]
pub(crate) struct SoundCloudCookies {
    store: CookieStore,
    generation: u64,
    revision: u64,
    browser_snapshot: Vec<SoundCloudCookie>,
}

impl SoundCloudCookies {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn replace(&mut self, cookies: Vec<SoundCloudCookie>) {
        self.generation = self.generation.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        self.store.clear();
        self.browser_snapshot.clear();
        self.update(cookies);
    }

    /// Only changed browser cookies replace server values. Re-reading an unchanged
    /// browser database must not roll back a newer Set-Cookie received by this client.
    pub fn update(&mut self, cookies: Vec<SoundCloudCookie>) {
        if self.browser_snapshot != cookies {
            self.generation = self.generation.wrapping_add(1);
            self.revision = self.revision.wrapping_add(1);
        }
        for old in &self.browser_snapshot {
            if !cookies
                .iter()
                .any(|c| c.name == old.name && c.domain == old.domain && c.path == old.path)
            {
                self.store
                    .remove(old.domain.trim_start_matches('.'), &old.path, &old.name);
            }
        }
        let previous = std::mem::replace(&mut self.browser_snapshot, cookies.clone());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        for c in cookies {
            if previous.contains(&c) {
                continue;
            }
            if !is_soundcloud_domain(&c.domain)
                || !valid_pair(&c.name, &c.value)
                || !c.path.starts_with('/')
                || c.path.bytes().any(|b| b < 0x20 || b == b';' || b == 0x7f)
                || c.expires.is_some_and(|expiry| expiry <= now)
            {
                continue;
            }
            let host = c.domain.strip_prefix('.').unwrap_or(&c.domain);
            let Ok(url) = Url::parse(&format!("https://{host}/")) else {
                continue;
            };
            if url.host_str() != Some(host) {
                continue;
            }
            let mut raw = format!("{}={}; Path={}", c.name, c.value, c.path);
            // A leading dot in browser exports denotes a domain cookie.
            if c.domain.starts_with('.') {
                raw.push_str(&format!("; Domain={host}"));
            }
            if c.secure {
                raw.push_str("; Secure");
            }
            if c.http_only {
                raw.push_str("; HttpOnly");
            }
            if let Some(expiry) = c.expires {
                raw.push_str(&format!("; Max-Age={}", expiry - now));
            }
            self.store_response(&url, &raw);
        }
    }

    pub fn store_response(&mut self, url: &Url, raw: &str) {
        self.store_response_filtered(url, raw, false);
    }

    /// Stores a response `Set-Cookie` / `X-Set-Cookie` header.
    /// When `ignore_datadome` is true (e.g. a DataDome 403 challenge rejection),
    /// an unsolved `datadome` cookie is ignored so it never overwrites a working one.
    pub fn store_response_filtered(&mut self, url: &Url, raw: &str, ignore_datadome: bool) {
        if !allowed_url(url) {
            return;
        }
        let Ok(cookie) = cookie_store::RawCookie::parse(raw) else {
            return;
        };
        if ignore_datadome && cookie.name().eq_ignore_ascii_case("datadome") {
            return;
        }
        if !valid_pair(cookie.name(), cookie.value())
            || cookie.domain().is_some_and(|d| !is_soundcloud_domain(d))
        {
            return;
        }
        if self.store.insert_raw(&cookie, url).is_ok() {
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn cookie_value(&self, url: &Url, name: &str) -> Option<String> {
        if !allowed_url(url) {
            return None;
        }
        let mut cookies = self.store.matches(url);
        cookies.sort_by_key(|a| std::cmp::Reverse(a.path.len()));
        cookies.into_iter().find_map(|c| {
            (c.name().eq_ignore_ascii_case(name) && !c.value().is_empty())
                .then(|| c.value().to_string())
        })
    }

    pub fn export_cookies(&self) -> Vec<SoundCloudCookie> {
        self.store
            .iter_unexpired()
            .filter_map(|c| {
                let domain = match &c.domain {
                    CookieDomain::Suffix(s) => format!(".{}", s.trim_start_matches('.')),
                    CookieDomain::HostOnly(s) => s.clone(),
                    _ => return None,
                };
                if !is_soundcloud_domain(&domain) || !valid_pair(c.name(), c.value()) {
                    return None;
                }
                let expires = match c.expires {
                    CookieExpiration::AtUtc(dt) => Some(dt.unix_timestamp()),
                    CookieExpiration::SessionEnd => None,
                };
                Some(SoundCloudCookie {
                    name: c.name().to_string(),
                    value: c.value().to_string(),
                    domain,
                    path: c.path().unwrap_or("/").to_string(),
                    secure: c.secure().unwrap_or(false),
                    http_only: c.http_only().unwrap_or(false),
                    expires,
                })
            })
            .collect()
    }

    pub fn header(&self, url: &Url) -> Option<String> {
        if !allowed_url(url) {
            return None;
        }
        let mut cookies = self.store.matches(url);
        cookies.sort_by(|a, b| {
            b.path
                .len()
                .cmp(&a.path.len())
                .then_with(|| a.name().cmp(b.name()))
        });
        let pairs: Vec<_> = cookies
            .into_iter()
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }

    /// Builds a clean `Cookie:` header for `api-v2.soundcloud.com` / `api.soundcloud.com`,
    /// keeping SoundCloud session & DataDome anti-bot cookies while stripping third-party
    /// ad/CMP/analytics cookies (`OptanonConsent`, `cto_*`, `_ga*`, `_fbp`, etc.).
    pub fn api_header(&self, url: &Url) -> Option<String> {
        if !allowed_url(url) {
            return None;
        }
        let mut cookies = self.store.matches(url);
        cookies.retain(|c| is_soundcloud_api_cookie(c.name()));
        cookies.sort_by(|a, b| {
            b.path
                .len()
                .cmp(&a.path.len())
                .then_with(|| a.name().cmp(b.name()))
        });
        let pairs: Vec<_> = cookies
            .into_iter()
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn scopes_cookies_and_processes_deletion() {
        let mut jar = SoundCloudCookies::default();
        let origin = url("https://soundcloud.com/login");
        jar.store_response(
            &origin,
            "datadome=old; Domain=.soundcloud.com; Path=/; Secure",
        );
        jar.store_response(&origin, "session=host; Path=/; Secure");
        jar.store_response(&origin, "sc=private; Domain=.soundcloud.com; Path=/private");
        assert_eq!(
            jar.header(&url("https://api-v2.soundcloud.com/tracks"))
                .as_deref(),
            Some("datadome=old")
        );
        for host in [
            "evil-soundcloud.com",
            "soundcloud.com.evil.test",
            "sndcdn.com",
            "relay.test",
        ] {
            assert!(jar.header(&url(&format!("https://{host}/"))).is_none());
        }
        assert!(jar.header(&url("http://soundcloud.com/")).is_none());
        jar.store_response(
            &origin,
            "datadome=new; Domain=.soundcloud.com; Path=/; Secure",
        );
        assert_eq!(
            jar.header(&url("https://api-v2.soundcloud.com/tracks"))
                .as_deref(),
            Some("datadome=new")
        );
        jar.store_response(
            &origin,
            "datadome=; Domain=.soundcloud.com; Path=/; Max-Age=0",
        );
        assert!(
            jar.header(&url("https://api-v2.soundcloud.com/tracks"))
                .is_none()
        );
    }

    #[test]
    fn unchanged_browser_snapshot_does_not_revert_server_cookie() {
        let mut jar = SoundCloudCookies::default();
        let mut cookie = SoundCloudCookie {
            name: "datadome".into(),
            value: "browser-old".into(),
            domain: ".soundcloud.com".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: None,
        };
        let origin = url("https://soundcloud.com/");
        jar.replace(vec![cookie.clone()]);
        jar.store_response(
            &origin,
            "datadome=server-new; Domain=.soundcloud.com; Path=/; Secure",
        );
        jar.store_response(
            &origin,
            "server_only=yes; Domain=.soundcloud.com; Path=/; Secure",
        );
        jar.update(vec![cookie.clone()]);
        assert_eq!(
            jar.header(&origin).as_deref(),
            Some("datadome=server-new; server_only=yes")
        );
        cookie.value = "browser-new".into();
        jar.update(vec![cookie]);
        assert_eq!(
            jar.header(&origin).as_deref(),
            Some("datadome=browser-new; server_only=yes")
        );
        jar.update(vec![]);
        assert_eq!(jar.header(&origin).as_deref(), Some("server_only=yes"));
    }

    #[test]
    fn import_preserves_scope_and_rejects_expired_or_injected_values() {
        let cookie = SoundCloudCookie {
            name: "a".into(),
            value: "1".into(),
            domain: ".soundcloud.com".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: None,
        };
        let mut expired = cookie.clone();
        expired.name = "expired".into();
        expired.expires = Some(1);
        let mut injected = cookie.clone();
        injected.value = "1; injected=yes".into();
        let mut jar = SoundCloudCookies::default();
        jar.replace(vec![cookie, expired, injected]);
        assert_eq!(
            jar.header(&url("https://api-v2.soundcloud.com/"))
                .as_deref(),
            Some("a=1")
        );
        jar.replace(vec![]);
        assert!(jar.header(&url("https://soundcloud.com/")).is_none());
    }

    #[test]
    fn datadome_403_cookie_never_overwrites_working_cookie_and_exports_roundtrip() {
        let mut jar = SoundCloudCookies::default();
        let api_url = url("https://api-v2.soundcloud.com/users/42/track_likes/99");
        jar.store_response_filtered(
            &api_url,
            "datadome=valid_session_token~abc; Domain=.soundcloud.com; Path=/; Secure",
            false,
        );
        assert_eq!(
            jar.cookie_value(&api_url, "datadome").as_deref(),
            Some("valid_session_token~abc")
        );

        // Unsolved 403 challenge response must NOT clobber the valid datadome cookie
        jar.store_response_filtered(
            &api_url,
            "datadome=unsolved_challenge_403; Domain=.soundcloud.com; Path=/; Secure",
            true,
        );
        assert_eq!(
            jar.cookie_value(&api_url, "datadome").as_deref(),
            Some("valid_session_token~abc")
        );

        // Non-datadome cookies from the same response are still processed if allowed
        jar.store_response_filtered(
            &api_url,
            "sc_hint=ok; Domain=.soundcloud.com; Path=/; Secure",
            true,
        );
        assert_eq!(jar.cookie_value(&api_url, "sc_hint").as_deref(), Some("ok"));

        // 2xx refreshed datadome cookie DOES update
        jar.store_response_filtered(
            &api_url,
            "datadome=fresh_2xx_token; Domain=.soundcloud.com; Path=/; Secure",
            false,
        );
        assert_eq!(
            jar.cookie_value(&api_url, "datadome").as_deref(),
            Some("fresh_2xx_token")
        );

        // Export & re-import roundtrip preserves domain scoping
        let exported = jar.export_cookies();
        assert!(exported.iter().any(|c| c.name == "datadome"
            && c.value == "fresh_2xx_token"
            && c.domain == ".soundcloud.com"));
        let mut restored = SoundCloudCookies::default();
        restored.replace(exported);
        assert_eq!(
            restored.cookie_value(&api_url, "datadome").as_deref(),
            Some("fresh_2xx_token")
        );
    }

    #[test]
    fn api_cookie_filter_strips_ad_trackers_keeps_datadome() {
        let mut jar = SoundCloudCookies::default();
        let origin = url("https://soundcloud.com/");
        for raw in [
            "datadome=dd_valid_123; Domain=.soundcloud.com; Path=/; Secure",
            "sc_session=sess_456; Domain=.soundcloud.com; Path=/; Secure",
            "sc_anonymous_id=anon_789; Domain=.soundcloud.com; Path=/; Secure",
            "sclocale=en; Domain=.soundcloud.com; Path=/; Secure",
            "OptanonConsent=isGpcEnabled=0&datestamp=foo; Domain=.soundcloud.com; Path=/; Secure",
            "eupubconsent-v2=CPxxx; Domain=.soundcloud.com; Path=/; Secure",
            "cto_bundle=huge_ad_blob; Domain=.soundcloud.com; Path=/; Secure",
            "_ga=GA1.1.123456; Domain=.soundcloud.com; Path=/; Secure",
            "_fbp=fb.1.99999; Domain=.soundcloud.com; Path=/; Secure",
            "connectId=tracker_xyz; Domain=.soundcloud.com; Path=/; Secure",
        ] {
            jar.store_response(&origin, raw);
        }
        let api_url = url("https://api-v2.soundcloud.com/users/1/track_likes/2");
        let hdr = jar.api_header(&api_url).expect("filtered API cookie header");
        assert!(hdr.contains("datadome=dd_valid_123"), "must keep datadome: {hdr}");
        assert!(hdr.contains("sc_session=sess_456"), "must keep sc_session: {hdr}");
        assert!(hdr.contains("sc_anonymous_id=anon_789"), "must keep sc_anonymous_id: {hdr}");
        assert!(hdr.contains("sclocale=en"), "must keep sclocale: {hdr}");
        for stripped in ["OptanonConsent", "eupubconsent-v2", "cto_bundle", "_ga", "_fbp", "connectId"] {
            assert!(!hdr.contains(stripped), "must strip {stripped}: {hdr}");
        }
        // Full export for seeding SoundCloudWindow still preserves all cookies.
        let exported = jar.export_cookies();
        assert!(exported.iter().any(|c| c.name == "OptanonConsent"));
        assert!(exported.iter().any(|c| c.name == "datadome"));
    }
}
