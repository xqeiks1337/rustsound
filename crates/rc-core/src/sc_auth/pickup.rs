//! Explicit (click-only) session pickup from unencrypted Gecko/Firefox profiles.
//!
//! Modern Chromium browsers protect cookies with App-Bound Encryption (`v20`), so we never
//! silently scan Chromium profiles on startup. Users on Chromium sign in cleanly via the
//! app-owned real browser window or paste their `oauth_token` / `Cookie` string explicitly.

use super::token::{is_strict_soundcloud_cookie_domain, parse_oauth_token_input};
use anyhow::Result;
use rc_net::SoundCloudCookie;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserCookieCandidate {
    pub browser: String,
    pub token: String,
    pub cookies: Vec<SoundCloudCookie>,
    pub user_agent: Option<String>,
}

/// Derives a realistic Gecko `User-Agent` from a Firefox/Gecko profile's `compatibility.ini`
/// (or its `LastPlatformDir/application.ini` fallback).
pub fn detect_gecko_ua_from_profile(profile_dir: &Path) -> Option<String> {
    let compat = profile_dir.join("compatibility.ini");
    let text = std::fs::read_to_string(&compat).ok()?;
    let mut last_platform_dir: Option<PathBuf> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(raw_ver) = trimmed.strip_prefix("LastVersion=") {
            let ver = raw_ver.trim();
            if let Some(major_str) = ver.split('.').next()
                && let Ok(major) = major_str.parse::<u32>()
                && (70..=300).contains(&major)
            {
                return Some(format_gecko_ua(major));
            }
        } else if let Some(dir) = trimmed.strip_prefix("LastPlatformDir=") {
            let dir = dir.trim();
            if !dir.is_empty() {
                last_platform_dir = Some(PathBuf::from(dir));
            }
        }
    }
    if let Some(dir) = last_platform_dir {
        let bin_name = if cfg!(target_os = "windows") {
            "firefox.exe"
        } else {
            "firefox"
        };
        return super::browsers::detect_gecko_user_agent(&dir.join(bin_name));
    }
    None
}

fn format_gecko_ua(major: u32) -> String {
    #[cfg(target_os = "linux")]
    {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else {
            "x86_64"
        };
        format!("Mozilla/5.0 (X11; Linux {arch}; rv:{major}.0) Gecko/20100101 Firefox/{major}.0")
    }
    #[cfg(not(target_os = "linux"))]
    {
        format!("Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:{major}.0) Gecko/20100101 Firefox/{major}.0")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BrowserPickupScan {
    pub candidates: Vec<BrowserCookieCandidate>,
    pub locked_browsers: Vec<String>,
}

struct TempSqliteBundle {
    dir: PathBuf,
    db_path: PathBuf,
}

impl Drop for TempSqliteBundle {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(target_os = "windows")]
fn copy_file_shared(src: &Path, dst: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    const FILE_SHARE_WRITE: u32 = 2;
    const FILE_SHARE_DELETE: u32 = 4;
    let mut reader = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(src)?;
    let mut writer = std::fs::File::create(dst)?;
    std::io::copy(&mut reader, &mut writer)?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn copy_file_shared(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::copy(src, dst).map(|_| ())
}

fn copy_sqlite_bundle_to_temp(src_db: &Path) -> std::io::Result<TempSqliteBundle> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let id = SEQ.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "rustsound-gecko-pickup-{}-{id}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir)?;
    let db_path = dir.join("cookies.sqlite");
    if let Err(err) = copy_file_shared(src_db, &db_path) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(err);
    }
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", src_db.display()));
        if sidecar.is_file() {
            let dst = PathBuf::from(format!("{}{suffix}", db_path.display()));
            let _ = copy_file_shared(&sidecar, &dst);
        }
    }
    Ok(TempSqliteBundle { dir, db_path })
}

fn open_sqlite_readonly(path: &Path) -> Result<rusqlite::Connection> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    let _ = conn.busy_timeout(std::time::Duration::from_secs(2));
    Ok(conn)
}

/// Reads scoped SoundCloud cookies from a Firefox/Gecko `cookies.sqlite` using a temporary
/// read-only copy that is always deleted on return.
pub fn read_soundcloud_cookies_from_gecko_db(db_path: &Path) -> Vec<SoundCloudCookie> {
    let Ok(bundle) = copy_sqlite_bundle_to_temp(db_path) else {
        return Vec::new();
    };
    let Ok(conn) = open_sqlite_readonly(&bundle.db_path) else {
        return Vec::new();
    };
    let Ok(mut stmt) = conn.prepare(
        "SELECT name, value, host, path, isSecure, isHttpOnly, expiry FROM moz_cookies \
         WHERE (host = 'soundcloud.com' OR host = '.soundcloud.com' OR host LIKE '%.soundcloud.com') \
         AND originAttributes = ''",
    ) else {
        return Vec::new();
    };
    let now = chrono::Utc::now().timestamp();
    stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, i64>(4)? != 0,
            row.get::<_, i64>(5)? != 0,
            row.get::<_, i64>(6)?,
        ))
    })
    .ok()
    .into_iter()
    .flatten()
    .flatten()
    .filter_map(|(name, value, domain, path, secure, http_only, expiry)| {
        if !rc_net::sc_cookies::is_soundcloud_domain(&domain) || (expiry > 0 && expiry <= now) {
            return None;
        }
        Some(SoundCloudCookie {
            name,
            value,
            domain,
            path,
            secure,
            http_only,
            expires: (expiry > 0).then_some(expiry),
        })
    })
    .collect()
}

/// Explicitly scans Firefox/Gecko profiles for an active SoundCloud `oauth_token`.
pub fn scan_gecko_soundcloud_cookies() -> BrowserPickupScan {
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        BrowserPickupScan::default()
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let mut scan = BrowserPickupScan::default();
        let mut seen = std::collections::HashSet::<String>::new();
        let mut dbs: Vec<(std::time::SystemTime, &str, PathBuf)> = Vec::new();

        #[cfg(target_os = "windows")]
        let roots: Vec<(Option<PathBuf>, &str, &str)> = {
            let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
            let roaming = std::env::var_os("APPDATA").map(PathBuf::from);
            vec![
                (roaming.clone(), "Firefox", r"Mozilla\Firefox\Profiles"),
                (
                    local,
                    "Firefox",
                    r"Packages\Mozilla.Firefox_n80bbvh6b1yt2\LocalCache\Roaming\Mozilla\Firefox\Profiles",
                ),
                (roaming.clone(), "Zen", r"zen\Profiles"),
                (roaming.clone(), "LibreWolf", r"librewolf\Profiles"),
                (roaming.clone(), "Waterfox", r"Waterfox\Profiles"),
                (roaming.clone(), "Floorp", r"Floorp\Profiles"),
                (
                    roaming,
                    "Pale Moon",
                    r"Moonchild Productions\Pale Moon\Profiles",
                ),
            ]
        };

        #[cfg(target_os = "linux")]
        let roots: Vec<(Option<PathBuf>, &str, &str)> = {
            let home = dirs::home_dir();
            vec![
                (home.clone(), "Firefox", ".mozilla/firefox"),
                (
                    home.clone(),
                    "Firefox (Flatpak)",
                    ".var/app/org.mozilla.firefox/.mozilla/firefox",
                ),
                (
                    home.clone(),
                    "Firefox (Snap)",
                    "snap/firefox/common/.mozilla/firefox",
                ),
                (home.clone(), "LibreWolf", ".librewolf"),
                (
                    home.clone(),
                    "LibreWolf (Flatpak)",
                    ".var/app/io.gitlab.librewolf-community/.librewolf",
                ),
                (home.clone(), "Zen", ".zen"),
                (home.clone(), "Waterfox", ".waterfox"),
                (home, "Floorp", ".floorp"),
            ]
        };

        for (base, name, rel) in roots {
            let Some(base) = base else { continue };
            let profiles_dir = base.join(rel);
            if let Ok(entries) = std::fs::read_dir(&profiles_dir) {
                for entry in entries.flatten() {
                    let db = entry.path().join("cookies.sqlite");
                    if db.is_file() {
                        let mtime = std::fs::metadata(&db)
                            .and_then(|m| m.modified())
                            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        dbs.push((mtime, name, db));
                    }
                }
            }
        }
        dbs.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (_, browser, db) in dbs {
            let cookies = read_soundcloud_cookies_from_gecko_db(&db);
            let user_agent = db.parent().and_then(detect_gecko_ua_from_profile);
            for c in &cookies {
                if c.name == "oauth_token"
                    && is_strict_soundcloud_cookie_domain(&c.domain)
                    && let Some(token) = parse_oauth_token_input(&c.value)
                    && seen.insert(token.clone())
                {
                    scan.candidates.push(BrowserCookieCandidate {
                        browser: browser.to_string(),
                        token,
                        cookies: cookies.clone(),
                        user_agent: user_agent.clone(),
                    });
                }
            }
        }
        scan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_scoped_soundcloud_cookies_from_gecko_sqlite() {
        let dir = std::env::temp_dir().join(format!("rustsound-gecko-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("cookies.sqlite");
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute(
            "CREATE TABLE moz_cookies (name TEXT, value TEXT, host TEXT, path TEXT, isSecure INT, isHttpOnly INT, expiry INT, originAttributes TEXT)",
            [],
        )
        .unwrap();
        let future = chrono::Utc::now().timestamp() + 86_400;
        conn.execute(
            "INSERT INTO moz_cookies VALUES ('oauth_token', '2-111111-222222-tokentokentoken', '.soundcloud.com', '/', 1, 1, ?1, '')",
            [future],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO moz_cookies VALUES ('oauth_token', '2-evil-999999-eviltokeneviltoken', 'soundcloud.com.evil.test', '/', 1, 1, ?1, '')",
            [future],
        )
        .unwrap();
        drop(conn);

        let cookies = read_soundcloud_cookies_from_gecko_db(&db);
        assert_eq!(cookies.len(), 1);
        assert_eq!(cookies[0].name, "oauth_token");
        assert_eq!(cookies[0].domain, ".soundcloud.com");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn firefox_pickup_populates_gecko_user_agent() {
        let dir = std::env::temp_dir().join(format!("rustsound-gecko-ua-prof-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("compatibility.ini"),
            "[Compatibility]\nLastVersion=140.0.2_20260701120000/20260701120000\n",
        )
        .unwrap();
        let ua = detect_gecko_ua_from_profile(&dir);
        let expected = format_gecko_ua(140);
        assert_eq!(ua.as_deref(), Some(expected.as_str()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
