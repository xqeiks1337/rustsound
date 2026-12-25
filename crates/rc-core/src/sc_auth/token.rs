//! Parsing of user-provided `oauth_token` / `Cookie:` strings and safe default-browser launch.

use rc_net::SoundCloudCookie;

pub const SOUNDCLOUD_SIGNIN_URL: &str = "https://soundcloud.com/signin";

/// Strictly matches domains that are allowed to own SoundCloud's session token.
pub fn is_strict_soundcloud_cookie_domain(domain: &str) -> bool {
    let d = domain.trim().trim_start_matches('.').to_ascii_lowercase();
    d == "soundcloud.com" || d == "secure.soundcloud.com"
}

/// Parses `oauth_token` from a raw token, `OAuth ...`, `Bearer ...`, `Authorization: ...`,
/// percent-encoded value (`%2D`), or full `Cookie: oauth_token=...; ...` string.
pub fn parse_oauth_token_input(raw: &str) -> Option<String> {
    fn clean(raw: &str) -> Option<String> {
        let raw = raw.trim().trim_matches(['"', '\'']).trim();
        let decoded = if raw.contains('%') {
            // Percent decoding must never turn a literal '+' into a space.
            let escaped = raw.replace('+', "%2B");
            url::form_urlencoded::parse(format!("v={escaped}").as_bytes())
                .next()?
                .1
                .into_owned()
        } else {
            raw.to_owned()
        };
        let token = decoded.trim();
        if (12..=4096).contains(&token.len())
            && token.bytes().all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(b, b'-' | b'_' | b'.' | b'~' | b'+' | b'/' | b'=')
            })
        {
            Some(token.to_owned())
        } else {
            None
        }
    }

    let raw = raw.trim().trim_matches(['"', '\'']).trim();
    if raw.is_empty() {
        return None;
    }
    let stripped_cookie = raw
        .strip_prefix("Cookie:")
        .or_else(|| raw.strip_prefix("cookie:"))
        .unwrap_or(raw)
        .trim();
    if stripped_cookie.contains("oauth_token=") || stripped_cookie.contains(';') {
        return stripped_cookie
            .split(';')
            .find_map(|part| part.trim().strip_prefix("oauth_token=").and_then(clean));
    }
    let raw = raw
        .strip_prefix("Authorization:")
        .or_else(|| raw.strip_prefix("authorization:"))
        .unwrap_or(raw)
        .trim();
    let raw = raw
        .strip_prefix("OAuth ")
        .or_else(|| raw.strip_prefix("oauth "))
        .or_else(|| raw.strip_prefix("Bearer "))
        .or_else(|| raw.strip_prefix("bearer "))
        .unwrap_or(raw);
    clean(raw)
}

/// Extracts useful accompanying SoundCloud cookies (such as `datadome` or tracking IDs) from a
/// pasted `Cookie: ...` header so direct API mutations keep matching browser state.
pub fn parse_cookie_header_extras(raw: &str) -> Vec<SoundCloudCookie> {
    let raw = raw.trim().trim_matches(['"', '\'']).trim();
    let raw = raw
        .strip_prefix("Cookie:")
        .or_else(|| raw.strip_prefix("cookie:"))
        .unwrap_or(raw);
    if !raw.contains(';') {
        return Vec::new();
    }
    const ALLOWED_EXTRAS: [&str; 3] = ["datadome", "sc_tracking_anonymous_id", "sclocale"];
    raw.split(';')
        .filter_map(|part| {
            let (name, value) = part.trim().split_once('=')?;
            let name_clean = name.trim();
            let canonical = ALLOWED_EXTRAS
                .iter()
                .find(|k| k.eq_ignore_ascii_case(name_clean))?;
            let value = value.trim().trim_matches('"');
            if value.is_empty()
                || value.len() > 2048
                || value
                    .bytes()
                    .any(|b| b <= 0x20 || b == b';' || b == 0x7f)
            {
                return None;
            }
            Some(SoundCloudCookie {
                name: (*canonical).to_string(),
                value: value.to_string(),
                domain: ".soundcloud.com".to_string(),
                path: "/".to_string(),
                secure: true,
                http_only: canonical.eq_ignore_ascii_case("datadome"),
                expires: None,
            })
        })
        .collect()
}

/// Opens only trusted official HTTPS SoundCloud URLs via the platform default browser.
pub fn open_in_default_browser(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    if parsed.scheme() != "https"
        || parsed.port_or_known_default() != Some(443)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || !matches!(
            parsed.host_str(),
            Some("soundcloud.com" | "www.soundcloud.com" | "secure.soundcloud.com")
        )
    {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::c_void;

        #[link(name = "shell32")]
        unsafe extern "system" {
            fn ShellExecuteW(
                hwnd: *mut c_void,
                lpoperation: *const u16,
                lpfile: *const u16,
                lpparameters: *const u16,
                lpdirectory: *const u16,
                nshowcmd: i32,
            ) -> isize;
        }

        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
        let rc = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                5, // SW_SHOW
            )
        };
        rc > 32
    }
    #[cfg(target_os = "linux")]
    {
        use std::process::Stdio;
        std::process::Command::new("xdg-open")
            .arg(parsed.as_str())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = url;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_supported_token_formats() {
        let tok = "2-123456-78901234-abcdefghijkl";
        assert_eq!(parse_oauth_token_input(tok).as_deref(), Some(tok));
        assert_eq!(
            parse_oauth_token_input(&format!("OAuth {tok}")).as_deref(),
            Some(tok)
        );
        assert_eq!(
            parse_oauth_token_input(&format!("Authorization: Bearer {tok}")).as_deref(),
            Some(tok)
        );
        assert_eq!(
            parse_oauth_token_input("2%2D123456%2D78901234%2Dabcdefghijkl").as_deref(),
            Some(tok)
        );
        assert_eq!(
            parse_oauth_token_input(&format!("Cookie: foo=bar; oauth_token={tok}; datadome=xyz"))
                .as_deref(),
            Some(tok)
        );
        assert_eq!(
            parse_oauth_token_input("2-abc+def/ghi=123").as_deref(),
            Some("2-abc+def/ghi=123")
        );
        assert!(parse_oauth_token_input("short").is_none());
        assert!(parse_oauth_token_input("bad token with spaces").is_none());
    }

    #[test]
    fn parses_cookie_extras_strictly() {
        let raw = "Cookie: oauth_token=2-123456-aaaa-bbbb; datadome=dd_val_123; evil=drop; sc_tracking_anonymous_id=anon-42; sclocale=en";
        let extras = parse_cookie_header_extras(raw);
        let names: Vec<_> = extras.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, vec!["datadome", "sc_tracking_anonymous_id", "sclocale"]);
        assert!(extras[0].http_only);
        assert_eq!(extras[0].value, "dd_val_123");
    }

    #[test]
    fn strict_domain_rejects_spoofed_hosts() {
        assert!(is_strict_soundcloud_cookie_domain(".soundcloud.com"));
        assert!(is_strict_soundcloud_cookie_domain("secure.soundcloud.com"));
        assert!(!is_strict_soundcloud_cookie_domain("soundcloud.com.evil.test"));
        assert!(!is_strict_soundcloud_cookie_domain("api-v2.soundcloud.com"));
    }

    #[test]
    fn open_in_default_browser_rejects_untrusted_urls() {
        assert!(!open_in_default_browser("http://soundcloud.com/signin"));
        assert!(!open_in_default_browser("https://evil.example/signin"));
        assert!(!open_in_default_browser("https://user@soundcloud.com/signin"));
        assert!(!open_in_default_browser("javascript:alert(1)"));
    }
}
