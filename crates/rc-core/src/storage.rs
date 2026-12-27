use crate::dpapi;
use crate::models::{OfflineTrackEntry, Track};
use anyhow::{Context, Result};
use parking_lot::Mutex;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde::de::DeserializeOwned;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const SECRET_JSON_PREFIX: &[u8] = b"Rustsound.DPAPI\0";
const CURRENT_SCHEMA_VERSION: u32 = 2;

/// Structured SQLite/storage error distinguishing missing keys, corrupt data, and SQLite failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageError {
    Sql(String),
    CorruptJson {
        key: String,
        backup_key: Option<String>,
        detail: String,
    },
    Io(String),
}

impl std::fmt::Display for StorageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Sql(e) => write!(f, "SQLite error: {e}"),
            Self::CorruptJson {
                key,
                backup_key,
                detail,
            } => {
                if let Some(bak) = backup_key {
                    write!(
                        f,
                        "Повреждённые данные '{key}' (исходные байты сохранены в '{bak}'): {detail}"
                    )
                } else {
                    write!(f, "Повреждённые данные '{key}': {detail}")
                }
            }
            Self::Io(e) => write!(f, "I/O error: {e}"),
        }
    }
}

impl std::error::Error for StorageError {}

/// Actual result of a bulk file operation (e.g., cache cleanup) never hiding locked/skipped files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileOperationReport {
    pub deleted_files: usize,
    pub skipped_files: usize,
    pub freed_bytes: u64,
    pub errors: Vec<String>,
}

impl FileOperationReport {
    pub fn is_complete(&self) -> bool {
        self.skipped_files == 0 && self.errors.is_empty()
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TrackLoudness {
    pub integrated_lufs: f32,
    pub true_peak_db: f32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum SocialKind {
    Like = 0,
    Follow = 1,
    Repost = 2,
}

/// Пути хранения данных Rustsound (автоматически поддерживает `portable.flag` рядом с `rustsound.exe`).
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
    pub is_portable: bool,
    pub db_path: PathBuf,
    pub artwork_cache: PathBuf,
    pub waveform_cache: PathBuf,
    pub audio_cache: PathBuf,
    pub downloads_dir: PathBuf,
    pub themes_dir: PathBuf,
}

impl AppPaths {
    pub fn detect() -> Result<Self> {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.to_path_buf()))
            .unwrap_or_else(|| PathBuf::from("."));

        let is_system_install = cfg!(target_os = "linux")
            && (exe_dir.starts_with("/usr")
                || exe_dir.starts_with("/opt")
                || exe_dir.starts_with("/var"));
        let is_portable = !is_system_install && exe_dir.join("portable.flag").exists();
        let root = if is_portable {
            exe_dir.join("data")
        } else {
            let base = dirs::config_dir().unwrap_or(exe_dir);
            let new_root = base.join("Rustsound");
            let legacy_root = base.join("RustCloud");
            if !new_root.exists() && legacy_root.exists() {
                std::fs::rename(&legacy_root, &new_root).with_context(|| {
                    format!("Не удалось перенести папку данных {}. Повтори запуск после закрытия старой версии.", legacy_root.display())
                })?;
            }
            new_root
        };

        let db_path = root.join("rustsound.db");
        let legacy_db = root.join("rustcloud.db");
        if !db_path.try_exists()? && legacy_db.try_exists()? {
            migrate_legacy_database(&legacy_db, &db_path)?;
        } else if !legacy_db.try_exists()? && root.join("rustcloud.db-wal").try_exists()? {
            anyhow::bail!(
                "В {} остался журнал старой базы. Создай копию папки перед восстановлением.",
                root.display()
            );
        }

        let paths = Self {
            db_path,
            artwork_cache: root.join("cache").join("artwork"),
            waveform_cache: root.join("cache").join("waveforms"),
            audio_cache: root.join("cache").join("audio"),
            downloads_dir: root.join("downloads"),
            themes_dir: root.join("themes"),
            root,
            is_portable,
        };

        std::fs::create_dir_all(&paths.artwork_cache)?;
        std::fs::create_dir_all(&paths.waveform_cache)?;
        std::fs::create_dir_all(&paths.audio_cache)?;
        std::fs::create_dir_all(&paths.downloads_dir)?;
        std::fs::create_dir_all(&paths.themes_dir)?;

        Ok(paths)
    }
}

fn migrate_legacy_database(source: &Path, target: &Path) -> Result<()> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_nanos();
    let stage = target.with_file_name(format!(".migration-{}-{stamp}", std::process::id()));
    std::fs::create_dir(&stage)?;
    let snapshot = stage.join("snapshot.db");
    let result = (|| {
        let old = Connection::open_with_flags(source, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        old.execute(
            "VACUUM INTO ?1",
            [snapshot.to_str().context("Некорректный путь к копии БД")?],
        )?;
        drop(old);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&snapshot)?
            .sync_all()?;
        std::fs::rename(&snapshot, target)?;
        Ok::<_, anyhow::Error>(())
    })();
    let _ = std::fs::remove_file(&snapshot);
    let _ = std::fs::remove_dir(&stage);
    result.with_context(|| {
        format!(
            "Не удалось перенести базу. Исходная копия: {}",
            source.display()
        )
    })
}

/// Потокобезопасное локальное хранилище SQLite + файловые кэши.
pub struct Storage {
    paths: AppPaths,
    conn: Mutex<Connection>,
    offline_io: Mutex<()>,
}

impl Storage {
    pub fn open() -> Result<Arc<Self>> {
        let paths = AppPaths::detect()?;
        Self::open_at(paths)
    }

    pub fn open_at(paths: AppPaths) -> Result<Arc<Self>> {
        let conn = Connection::open(&paths.db_path)
            .with_context(|| format!("Не удалось открыть БД {:?}", paths.db_path))?;
        conn.execute_batch(
            "
            PRAGMA busy_timeout = 5000;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA secure_delete = ON;

            CREATE TABLE IF NOT EXISTS kv (
                key TEXT PRIMARY KEY,
                val BLOB NOT NULL
            );

            CREATE TABLE IF NOT EXISTS offline_tracks (
                track_id INTEGER PRIMARY KEY,
                file_path TEXT NOT NULL,
                file_size INTEGER NOT NULL,
                track_json TEXT NOT NULL,
                saved_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS search_history (
                query TEXT PRIMARY KEY,
                used_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS social_ids_by_account (
                account_id INTEGER NOT NULL,
                kind INTEGER NOT NULL,
                entity_id INTEGER NOT NULL,
                PRIMARY KEY (account_id, kind, entity_id)
            );
            CREATE TABLE IF NOT EXISTS liked_ids (
                track_id INTEGER PRIMARY KEY
            );

            CREATE TABLE IF NOT EXISTS followed_ids (
                user_id INTEGER PRIMARY KEY
            );

            CREATE TABLE IF NOT EXISTS reposted_ids (
                track_id INTEGER PRIMARY KEY
            );

            CREATE TABLE IF NOT EXISTS play_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                track_id INTEGER NOT NULL,
                title TEXT NOT NULL,
                artist TEXT NOT NULL,
                artwork_url TEXT,
                started_at INTEGER NOT NULL,
                listened_ms INTEGER NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_play_history_started_at ON play_history(started_at);

            CREATE TABLE IF NOT EXISTS lyrics_cache (
                track_id INTEGER PRIMARY KEY,
                payload_json TEXT NOT NULL,
                cached_at INTEGER NOT NULL
            );
            ",
        )?;

        // Track schema format version and create a safety snapshot before upgrading an existing DB.
        let existing_ver: Option<u32> = conn
            .query_row(
                "SELECT val FROM kv WHERE key = 'storage_schema_version'",
                [],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .and_then(|b| serde_json::from_slice::<u32>(&b).ok());
        if let Some(old_ver) = existing_ver
            && old_ver < CURRENT_SCHEMA_VERSION
            && paths.db_path.exists()
        {
            let bak = paths
                .db_path
                .with_file_name(format!("rustsound.db.v{old_ver}.bak"));
            if !bak.exists()
                && let Some(bak_str) = bak.to_str()
            {
                let _ = conn.execute("VACUUM INTO ?1", [bak_str]);
            }
        }
        if existing_ver != Some(CURRENT_SCHEMA_VERSION)
            && let Ok(ver_bytes) = serde_json::to_vec(&CURRENT_SCHEMA_VERSION)
        {
            let _ = conn.execute(
                "INSERT INTO kv (key, val) VALUES ('storage_schema_version', ?1)
                 ON CONFLICT(key) DO UPDATE SET val = excluded.val",
                params![ver_bytes],
            );
        }

        Ok(Arc::new(Self {
            paths,
            conn: Mutex::new(conn),
            offline_io: Mutex::new(()),
        }))
    }

    pub fn paths(&self) -> &AppPaths {
        &self.paths
    }

    pub fn set_kv_bytes(&self, key: &str, val: &[u8]) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO kv (key, val) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET val = excluded.val",
            params![key, val],
        )?;
        Ok(())
    }

    pub fn get_kv_bytes(&self, key: &str) -> Option<Vec<u8>> {
        let conn = self.conn.lock();
        conn.query_row("SELECT val FROM kv WHERE key = ?1", params![key], |row| {
            row.get::<_, Vec<u8>>(0)
        })
        .ok()
    }

    pub fn delete_kv(&self, key: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute("DELETE FROM kv WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn set_json<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(value)?;
        self.set_kv_bytes(key, &bytes)
    }

    pub fn get_json<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        let bytes = self.get_kv_bytes(key)?;
        serde_json::from_slice(&bytes).ok()
    }

    /// Checked JSON lookup returning `Ok(None)` when key is absent, `Err(StorageError::CorruptJson)`
    /// (preserving raw bytes in a backup key!) when JSON is incompatible, and `Err(StorageError::Sql)` on DB failure.
    pub fn get_json_checked<T: DeserializeOwned>(
        &self,
        key: &str,
    ) -> std::result::Result<Option<T>, StorageError> {
        let raw_opt = {
            let conn = self.conn.lock();
            conn.query_row("SELECT val FROM kv WHERE key = ?1", params![key], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()
            .map_err(|e| StorageError::Sql(e.to_string()))?
        };
        let Some(bytes) = raw_opt else {
            return Ok(None);
        };
        match serde_json::from_slice::<T>(&bytes) {
            Ok(val) => Ok(Some(val)),
            Err(err) => {
                let ts = chrono::Utc::now().timestamp();
                let backup_key = format!("{key}_corrupt_backup_{ts}");
                let saved = self.set_kv_bytes(&backup_key, &bytes).is_ok();
                Err(StorageError::CorruptJson {
                    key: key.to_string(),
                    backup_key: saved.then_some(backup_key),
                    detail: err.to_string(),
                })
            }
        }
    }

    pub fn set_protected_json<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        let protected = protect_json(&serde_json::to_vec(value)?)?;
        self.set_kv_bytes(key, &protected)
    }

    /// Reads existing settings and replaces a legacy plaintext value in the same transaction.
    pub fn get_protected_json<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let data = tx
            .query_row("SELECT val FROM kv WHERE key = ?1", [key], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?;
        let Some(data) = data else {
            return Ok(None);
        };
        let value = if let Some(cipher) = data.strip_prefix(SECRET_JSON_PREFIX) {
            serde_json::from_slice(&dpapi::unprotect_bytes(cipher)?)?
        } else {
            let value = serde_json::from_slice(&data)?;
            let protected = protect_json(&data)?;
            tx.execute(
                "UPDATE kv SET val = ?1 WHERE key = ?2",
                params![protected, key],
            )?;
            value
        };
        tx.commit()?;
        Ok(Some(value))
    }

    /// Сохраняет `oauth_token` в зашифрованном виде (Windows DPAPI).
    pub fn save_oauth_token(&self, token: &str) -> Result<()> {
        let protected = dpapi::protect_bytes(token.as_bytes())?;
        self.set_kv_bytes("oauth_token_dpapi", &protected)
    }

    pub fn save_soundcloud_session(&self, token: &str, profile: &crate::UserProfile) -> Result<()> {
        self.save_browser_session(token, profile, &[], None)
    }

    /// Atomically persists the OAuth token, profile, scoped SoundCloud cookies, and real browser
    /// `User-Agent` in one SQLite transaction encrypted via Windows DPAPI.
    pub fn save_browser_session(
        &self,
        token: &str,
        profile: &crate::UserProfile,
        cookies: &[rc_net::SoundCloudCookie],
        user_agent: Option<&str>,
    ) -> Result<()> {
        #[derive(serde::Serialize)]
        struct PersistedScCookies<'a> {
            account_id: u64,
            cookies: &'a [rc_net::SoundCloudCookie],
            user_agent: Option<&'a str>,
        }
        let token_blob = dpapi::protect_bytes(token.as_bytes())?;
        let profile_bytes = serde_json::to_vec(profile)?;
        let cookies_blob = if !cookies.is_empty() || user_agent.is_some() {
            let payload = serde_json::to_vec(&PersistedScCookies {
                account_id: profile.id,
                cookies,
                user_agent,
            })?;
            Some(dpapi::protect_bytes(&payload)?)
        } else {
            None
        };
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let previous_account_id = tx
            .query_row("SELECT val FROM kv WHERE key = 'cached_profile'", [], |row| {
                row.get::<_, Vec<u8>>(0)
            })
            .optional()?
            .and_then(|bytes| serde_json::from_slice::<crate::UserProfile>(&bytes).ok())
            .map(|p| p.id);
        tx.execute(
            "INSERT INTO kv (key, val) VALUES ('oauth_token_dpapi', ?1), ('cached_profile', ?2)
             ON CONFLICT(key) DO UPDATE SET val = excluded.val",
            params![token_blob, profile_bytes],
        )?;
        // Always clean up legacy OAuth-broker refresh tokens.
        tx.execute("DELETE FROM kv WHERE key = 'oauth_refresh_dpapi'", [])?;
        if let Some(blob) = cookies_blob {
            tx.execute(
                "INSERT INTO kv (key, val) VALUES ('sc_cookies_dpapi', ?1)
                 ON CONFLICT(key) DO UPDATE SET val = excluded.val",
                params![blob],
            )?;
        } else if previous_account_id.is_some_and(|prev| prev != profile.id) {
            tx.execute("DELETE FROM kv WHERE key = 'sc_cookies_dpapi'", [])?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Сохраняет SoundCloud cookies (включая `datadome`) и User-Agent браузера под Windows DPAPI,
    /// привязывая их к конкретному `account_id`.
    pub fn save_sc_cookies(
        &self,
        account_id: u64,
        cookies: &[rc_net::SoundCloudCookie],
        user_agent: Option<&str>,
    ) -> Result<()> {
        #[derive(serde::Serialize)]
        struct PersistedScCookies<'a> {
            account_id: u64,
            cookies: &'a [rc_net::SoundCloudCookie],
            user_agent: Option<&'a str>,
        }
        let payload = serde_json::to_vec(&PersistedScCookies {
            account_id,
            cookies,
            user_agent,
        })?;
        let protected = dpapi::protect_bytes(&payload)?;
        self.set_kv_bytes("sc_cookies_dpapi", &protected)
    }

    /// Загружает сохранённые SoundCloud cookies и User-Agent браузера для указанного `account_id`.
    pub fn load_sc_cookies(
        &self,
        account_id: u64,
    ) -> Option<(Vec<rc_net::SoundCloudCookie>, Option<String>)> {
        #[derive(serde::Deserialize)]
        struct PersistedScCookies {
            account_id: u64,
            cookies: Vec<rc_net::SoundCloudCookie>,
            user_agent: Option<String>,
        }
        let blob = self.get_kv_bytes("sc_cookies_dpapi")?;
        let plain = dpapi::unprotect_bytes(&blob).ok()?;
        let data: PersistedScCookies = serde_json::from_slice(&plain).ok()?;
        (data.account_id == account_id).then_some((data.cookies, data.user_agent))
    }

    pub fn clear_sc_cookies(&self) -> Result<()> {
        self.conn
            .lock()
            .execute("DELETE FROM kv WHERE key = 'sc_cookies_dpapi'", [])?;
        Ok(())
    }

    pub fn social_ids(&self, account: u64, kind: SocialKind) -> Result<HashSet<u64>> {
        let conn = self.conn.lock();
        let mut query = conn.prepare(
            "SELECT entity_id FROM social_ids_by_account WHERE account_id = ?1 AND kind = ?2",
        )?;
        let rows = query.query_map(params![account as i64, kind as i32], |r| r.get::<_, i64>(0))?;
        Ok(rows
            .map(|id| id.map(|id| id as u64))
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn merge_social_ids(&self, account: u64, kind: SocialKind, ids: &[u64]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut query = tx.prepare(
                "INSERT OR IGNORE INTO social_ids_by_account (account_id, kind, entity_id) VALUES (?1, ?2, ?3)",
            )?;
            for id in ids {
                query.execute(params![account as i64, kind as i32, *id as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn replace_social_ids(&self, account: u64, kind: SocialKind, ids: &[u64]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM social_ids_by_account WHERE account_id = ?1 AND kind = ?2",
            params![account as i64, kind as i32],
        )?;
        {
            let mut query = tx.prepare(
                "INSERT OR IGNORE INTO social_ids_by_account (account_id, kind, entity_id) VALUES (?1, ?2, ?3)",
            )?;
            for id in ids {
                query.execute(params![account as i64, kind as i32, *id as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_social_id(
        &self,
        account: u64,
        kind: SocialKind,
        id: u64,
        active: bool,
    ) -> Result<()> {
        if active {
            return self.merge_social_ids(account, kind, &[id]);
        }
        self.conn.lock().execute(
            "DELETE FROM social_ids_by_account WHERE account_id = ?1 AND kind = ?2 AND entity_id = ?3",
            params![account as i64, kind as i32, id as i64],
        )?;
        Ok(())
    }

    /// Загружает и расшифровывает `oauth_token` через Windows DPAPI.
    pub fn load_oauth_token(&self) -> Option<String> {
        let blob = self.get_kv_bytes("oauth_token_dpapi")?;
        let plain = dpapi::unprotect_bytes(&blob).ok()?;
        let s = String::from_utf8(plain).ok()?;
        if s.trim().is_empty() { None } else { Some(s) }
    }

    pub fn clear_oauth_token(&self) -> Result<()> {
        self.conn.lock().execute(
            "DELETE FROM kv WHERE key IN ('oauth_token_dpapi', 'cached_profile', 'oauth_refresh_dpapi', 'sc_cookies_dpapi')",
            [],
        )?;
        Ok(())
    }

    pub fn save_client_id(&self, client_id: &str) -> Result<()> {
        self.set_kv_bytes("client_id", client_id.as_bytes())
    }

    pub fn load_client_id(&self) -> Option<String> {
        let b = self.get_kv_bytes("client_id")?;
        String::from_utf8(b).ok().filter(|s| s.len() >= 16)
    }

    pub fn push_search_history(&self, query: &str) -> Result<()> {
        let q = query.trim();
        if q.is_empty() {
            return Ok(());
        }
        let now = chrono::Utc::now().timestamp();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO search_history (query, used_at) VALUES (?1, ?2) ON CONFLICT(query) DO UPDATE SET used_at = excluded.used_at",
            params![q, now],
        )?;
        Ok(())
    }

    pub fn get_search_history(&self, limit: usize) -> Vec<String> {
        let conn = self.conn.lock();
        let mut stmt =
            match conn.prepare("SELECT query FROM search_history ORDER BY used_at DESC LIMIT ?1") {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
        stmt.query_map(params![limit as i64], |r| r.get::<_, String>(0))
            .ok()
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }

    pub fn replace_liked_ids(&self, ids: &[u64]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM liked_ids", [])?;
        {
            let mut stmt = tx.prepare("INSERT OR IGNORE INTO liked_ids (track_id) VALUES (?1)")?;
            for &id in ids {
                stmt.execute(params![id as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Merges newly fetched liked track IDs without deleting older pages.
    pub fn merge_liked_ids(&self, ids: &[u64]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare("INSERT OR IGNORE INTO liked_ids (track_id) VALUES (?1)")?;
            for &id in ids {
                stmt.execute(params![id as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn set_followed_id(&self, user_id: u64, followed: bool) -> Result<()> {
        let conn = self.conn.lock();
        if followed {
            conn.execute(
                "INSERT OR IGNORE INTO followed_ids (user_id) VALUES (?1)",
                params![user_id as i64],
            )?;
        } else {
            conn.execute(
                "DELETE FROM followed_ids WHERE user_id = ?1",
                params![user_id as i64],
            )?;
        }
        Ok(())
    }

    pub fn merge_followed_ids(&self, ids: &[u64]) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        {
            let mut stmt =
                tx.prepare("INSERT OR IGNORE INTO followed_ids (user_id) VALUES (?1)")?;
            for &id in ids {
                stmt.execute(params![id as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_followed_ids(&self) -> HashSet<u64> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare("SELECT user_id FROM followed_ids") {
            Ok(s) => s,
            Err(_) => return HashSet::new(),
        };
        stmt.query_map([], |r| r.get::<_, i64>(0))
            .ok()
            .map(|rows| rows.filter_map(|r| r.ok().map(|v| v as u64)).collect())
            .unwrap_or_default()
    }

    pub fn set_reposted_id(&self, track_id: u64, reposted: bool) -> Result<()> {
        let conn = self.conn.lock();
        if reposted {
            conn.execute(
                "INSERT OR IGNORE INTO reposted_ids (track_id) VALUES (?1)",
                params![track_id as i64],
            )?;
        } else {
            conn.execute(
                "DELETE FROM reposted_ids WHERE track_id = ?1",
                params![track_id as i64],
            )?;
        }
        Ok(())
    }

    pub fn load_reposted_ids(&self) -> HashSet<u64> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare("SELECT track_id FROM reposted_ids") {
            Ok(s) => s,
            Err(_) => return HashSet::new(),
        };
        stmt.query_map([], |r| r.get::<_, i64>(0))
            .ok()
            .map(|rows| rows.filter_map(|r| r.ok().map(|v| v as u64)).collect())
            .unwrap_or_default()
    }

    pub fn set_liked_id(&self, track_id: u64, liked: bool) -> Result<()> {
        let conn = self.conn.lock();
        if liked {
            conn.execute(
                "INSERT OR IGNORE INTO liked_ids (track_id) VALUES (?1)",
                params![track_id as i64],
            )?;
        } else {
            conn.execute(
                "DELETE FROM liked_ids WHERE track_id = ?1",
                params![track_id as i64],
            )?;
        }
        Ok(())
    }

    pub fn load_liked_ids(&self) -> HashSet<u64> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare("SELECT track_id FROM liked_ids") {
            Ok(s) => s,
            Err(_) => return HashSet::new(),
        };
        stmt.query_map([], |r| r.get::<_, i64>(0))
            .ok()
            .map(|rows| rows.filter_map(|r| r.ok().map(|v| v as u64)).collect())
            .unwrap_or_default()
    }

    pub fn register_offline_track(&self, track: &Track, file_path: &Path, size: u64) -> Result<()> {
        let json = serde_json::to_string(track)?;
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
        let conn = self.conn.lock();
        conn.execute(
            "INSERT INTO offline_tracks (track_id, file_path, file_size, track_json, saved_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(track_id) DO UPDATE SET
               file_path = excluded.file_path,
               file_size = excluded.file_size,
               track_json = excluded.track_json,
               saved_at = excluded.saved_at",
            params![
                track.id as i64,
                file_path.to_string_lossy().as_ref(),
                size as i64,
                json,
                now
            ],
        )?;
        Ok(())
    }

    fn indexed_offline_path(&self, track_id: u64) -> Result<Option<PathBuf>> {
        let conn = self.conn.lock();
        let path: Option<String> = conn
            .query_row(
                "SELECT file_path FROM offline_tracks WHERE track_id = ?1",
                params![track_id as i64],
                |row| row.get(0),
            )
            .optional()?;
        Ok(path.map(PathBuf::from))
    }

    pub fn get_track_loudness(&self, track_id: u64) -> Option<TrackLoudness> {
        if track_id == 0 {
            return None;
        }
        self.get_json(&format!("loudness_v1_{track_id}"))
    }

    pub fn set_track_loudness(&self, track_id: u64, loudness: TrackLoudness) -> Result<()> {
        if track_id == 0 || !loudness.integrated_lufs.is_finite() {
            return Ok(());
        }
        self.set_json(&format!("loudness_v1_{track_id}"), &loudness)
    }

    pub fn get_offline_track_path(&self, track_id: u64) -> Option<PathBuf> {
        self.indexed_offline_path(track_id)
            .ok()
            .flatten()
            .filter(|path| path.is_file())
    }

    pub fn verify_offline_files(&self) -> Result<(usize, usize, usize)> {
        let paths = {
            let conn = self.conn.lock();
            let mut query = conn.prepare("SELECT file_path, file_size FROM offline_tracks")?;
            query.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut available = 0;
        let mut missing = 0;
        let mut size_changed_or_unreadable = 0;
        for (path, expected_size) in paths {
            match std::fs::metadata(path) {
                Ok(metadata) if metadata.is_file() && expected_size > 0 && metadata.len() == expected_size as u64 => {
                    available += 1;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => missing += 1,
                _ => size_changed_or_unreadable += 1,
            }
        }
        Ok((available, missing, size_changed_or_unreadable))
    }

    pub fn list_offline_tracks(&self) -> Vec<OfflineTrackEntry> {
        // Collect raw DB rows and release the SQLite mutex BEFORE doing filesystem stat (`Path::exists`)
        // and JSON deserialization, avoiding lock contention across UI/audio threads.
        let rows: Vec<(String, u64, String, String)> = {
            let conn = self.conn.lock();
            let mut stmt = match conn.prepare(
                "SELECT file_path, file_size, track_json, saved_at FROM offline_tracks ORDER BY saved_at DESC",
            ) {
                Ok(s) => s,
                Err(_) => return Vec::new(),
            };
            stmt.query_map([], |r| {
                let file_path: String = r.get(0)?;
                let file_size: i64 = r.get(1)?;
                let track_json: String = r.get(2)?;
                let saved_at: String = r.get(3)?;
                Ok((file_path, file_size as u64, track_json, saved_at))
            })
            .ok()
            .map(|iter| iter.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
        };

        rows.into_iter()
            .filter(|(p, _, _, _)| Path::new(p).exists())
            .filter_map(|(file_path, file_size_bytes, track_json, saved_at)| {
                let track: Track = serde_json::from_str(&track_json).ok()?;
                Some(OfflineTrackEntry {
                    track,
                    file_path,
                    file_size_bytes,
                    saved_at,
                })
            })
            .collect()
    }

    pub fn with_offline_file_lock<T>(&self, operation: impl FnOnce() -> Result<T>) -> Result<T> {
        let _guard = self.offline_io.lock();
        operation()
    }

    pub fn remove_offline_track(&self, track_id: u64) -> Result<()> {
        self.with_offline_file_lock(|| {
            if let Some(path) = self.indexed_offline_path(track_id)? {
                anyhow::ensure!(
                    path.parent() == Some(self.paths.downloads_dir.as_path()),
                    "Офлайн-файл находится вне папки загрузок"
                );
                match std::fs::remove_file(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error).context("Не удалось удалить офлайн-файл"),
                }
            }
            self.conn.lock().execute(
                "DELETE FROM offline_tracks WHERE track_id = ?1",
                [track_id as i64],
            )?;
            Ok(())
        })
    }

    pub fn cache_size_bytes(&self) -> u64 {
        fn dir_size(path: &Path) -> u64 {
            if !std::fs::symlink_metadata(path)
                .is_ok_and(|meta| meta.is_dir() && !is_link_or_reparse(&meta))
            {
                return 0;
            }
            std::fs::read_dir(path)
                .ok()
                .map(|rd| {
                    rd.filter_map(|e| e.ok())
                        .map(|e| {
                            let p = e.path();
                            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                                return 0;
                            };
                            if is_link_or_reparse(&meta) {
                                0
                            } else if meta.is_dir() {
                                dir_size(&p)
                            } else if meta.is_file() {
                                meta.len()
                            } else {
                                0
                            }
                        })
                        .sum()
                })
                .unwrap_or(0)
        }
        dir_size(&self.paths.artwork_cache)
            + dir_size(&self.paths.waveform_cache)
            + dir_size(&self.paths.audio_cache)
    }

    pub fn clear_media_cache(&self) -> Result<()> {
        let report = self.clear_media_cache_report();
        if !report.is_complete() {
            anyhow::bail!(
                "Очищено {} файлов, пропущено {} ({})",
                report.deleted_files,
                report.skipped_files,
                report
                    .errors
                    .first()
                    .map(String::as_str)
                    .unwrap_or("файл занят")
            );
        }
        Ok(())
    }

    /// Cleans media cache directories and reports exact deleted files, freed bytes, and any skipped/locked files.
    pub fn clear_media_cache_report(&self) -> FileOperationReport {
        let mut report = FileOperationReport::default();
        for dir in [
            self.paths.artwork_cache.clone(),
            self.paths.artwork_cache.join("thumbs"),
            self.paths.waveform_cache.clone(),
            self.paths.audio_cache.clone(),
        ] {
            if !std::fs::symlink_metadata(&dir)
                .is_ok_and(|meta| meta.is_dir() && !is_link_or_reparse(&meta))
            {
                continue;
            }
            match std::fs::read_dir(&dir) {
                Ok(rd) => {
                    for entry_res in rd {
                        match entry_res {
                            Ok(entry) => {
                                let path = entry.path();
                                let Ok(ft) = entry.file_type() else {
                                    report.skipped_files += 1;
                                    continue;
                                };
                                if ft.is_file() {
                                    let len = entry.metadata().map(|m| m.len()).unwrap_or(0);
                                    match std::fs::remove_file(&path) {
                                        Ok(()) => {
                                            report.deleted_files += 1;
                                            report.freed_bytes =
                                                report.freed_bytes.saturating_add(len);
                                        }
                                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                                        Err(err) => {
                                            report.skipped_files += 1;
                                            if report.errors.len() < 8 {
                                                report.errors.push(format!(
                                                    "{}: {}",
                                                    path.file_name()
                                                        .and_then(|n| n.to_str())
                                                        .unwrap_or("file"),
                                                    err.kind()
                                                ));
                                            }
                                        }
                                    }
                                }
                            }
                            Err(err) => {
                                report.skipped_files += 1;
                                if report.errors.len() < 8 {
                                    report.errors.push(format!("dir entry: {}", err.kind()));
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    report.skipped_files += 1;
                    if report.errors.len() < 8 {
                        report.errors.push(format!("read_dir: {}", err.kind()));
                    }
                }
            }
        }
        report
    }

    /// Enforces an LRU disk cache quota across artwork, waveform, and audio cache directories.
    pub fn enforce_cache_quota(&self, max_bytes: u64) -> u64 {
        let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total = 0u64;
        for dir in [
            self.paths.artwork_cache.clone(),
            self.paths.artwork_cache.join("thumbs"),
            self.paths.waveform_cache.clone(),
            self.paths.audio_cache.clone(),
        ] {
            if std::fs::symlink_metadata(&dir)
                .is_ok_and(|meta| meta.is_dir() && !is_link_or_reparse(&meta))
                && let Ok(rd) = std::fs::read_dir(dir)
            {
                for entry in rd.flatten() {
                    let path = entry.path();
                    if entry.file_type().is_ok_and(|kind| kind.is_file())
                        && let Ok(meta) = entry.metadata()
                    {
                        let len = meta.len();
                        let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                        total = total.saturating_add(len);
                        files.push((path, len, mtime));
                    }
                }
            }
        }
        if total <= max_bytes {
            return 0;
        }
        files.sort_by_key(|(_, _, mtime)| *mtime);
        let mut freed = 0u64;
        for (path, len, _) in files {
            if total <= max_bytes {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
                freed = freed.saturating_add(len);
            }
        }
        freed
    }

    pub fn delete_lyrics_cache(&self, track_id: u64) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM lyrics_cache WHERE track_id = ?1",
            params![track_id as i64],
        )?;
        Ok(())
    }

    /// Recursively scans local PC folders for audio files (`.mp3`, `.flac`, `.wav`, `.ogg`, `.m4a`, `.aac`).
    pub fn scan_local_music_folders(&self, folders: &[String]) -> Vec<Track> {
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for root in folders {
            let p = Path::new(root.trim());
            if p.exists() && p.is_dir() {
                collect_local_tracks_recursive(p, 0, &mut seen, &mut out);
            }
        }
        out.sort_by_key(|a| a.title.to_lowercase());
        out
    }

    pub fn delete_search_history_item(&self, query: &str) -> Result<()> {
        let conn = self.conn.lock();
        conn.execute(
            "DELETE FROM search_history WHERE query = ?1",
            params![query],
        )?;
        Ok(())
    }

    pub fn record_play(&self, track: &Track, listened_ms: u64) -> Result<()> {
        self.record_play_at(track, listened_ms, chrono::Utc::now().timestamp())
    }

    pub fn record_play_at(&self, track: &Track, listened_ms: u64, started_at: i64) -> Result<()> {
        self.upsert_play_at(track, listened_ms, started_at)
    }

    /// Updates the existing play row for `(track_id, started_at)` so periodic flushes never double-count plays.
    pub fn upsert_play_at(&self, track: &Track, listened_ms: u64, started_at: i64) -> Result<()> {
        if listened_ms < 1_000 {
            return Ok(());
        }
        let conn = self.conn.lock();
        let existing: Option<i64> = conn
            .query_row(
                "SELECT id FROM play_history WHERE track_id = ?1 AND started_at = ?2 LIMIT 1",
                params![track.id as i64, started_at],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(row_id) = existing {
            conn.execute(
                "UPDATE play_history SET listened_ms = MAX(listened_ms, ?1), title = ?2, artist = ?3, artwork_url = ?4 WHERE id = ?5",
                params![
                    listened_ms as i64,
                    track.title,
                    track.user.display_name(),
                    track.best_artwork_url(),
                    row_id,
                ],
            )?;
        } else {
            conn.execute(
                "INSERT INTO play_history (track_id, title, artist, artwork_url, started_at, listened_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    track.id as i64,
                    track.title,
                    track.user.display_name(),
                    track.best_artwork_url(),
                    started_at,
                    listened_ms as i64,
                ],
            )?;
        }
        Ok(())
    }

    pub fn list_play_history(&self) -> Vec<crate::stats::PlayHistoryRow> {
        self.list_play_history_between(i64::MIN, i64::MAX)
    }

    pub(crate) fn list_play_history_between(&self, start: i64, end: i64) -> Vec<crate::stats::PlayHistoryRow> {
        let conn = self.conn.lock();
        let mut stmt = match conn.prepare(
            "SELECT track_id, title, artist, artwork_url, started_at, listened_ms
             FROM play_history WHERE started_at >= ?1 AND started_at < ?2
             ORDER BY started_at DESC",
        ) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stmt.query_map(params![start, end], |r| {
            Ok(crate::stats::PlayHistoryRow {
                track_id: r.get::<_, i64>(0)? as u64,
                title: r.get(1)?,
                artist: r.get(2)?,
                artwork_url: r.get(3)?,
                started_at: r.get(4)?,
                listened_ms: r.get::<_, i64>(5)? as u64,
            })
        })
        .ok()
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
    }

    pub fn get_lyrics_cache(&self, track_id: u64) -> Option<String> {
        let conn = self.conn.lock();
        conn.query_row(
            "SELECT payload_json FROM lyrics_cache WHERE track_id = ?1",
            params![track_id as i64],
            |r| r.get(0),
        )
        .ok()
    }

    pub fn set_lyrics_cache(&self, track_id: u64, payload_json: &str) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO lyrics_cache (track_id, payload_json, cached_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(track_id) DO UPDATE SET payload_json = excluded.payload_json, cached_at = excluded.cached_at",
            params![track_id as i64, payload_json, now],
        )?;
        // Cap cache at 500 entries to keep disk usage tiny
        tx.execute(
            "DELETE FROM lyrics_cache WHERE track_id NOT IN (
                 SELECT track_id FROM lyrics_cache ORDER BY cached_at DESC LIMIT 500
             )",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_local_playlists(&self) -> Vec<crate::portable_lists::LocalPlaylist> {
        self.load_local_playlists_checked().unwrap_or_default()
    }

    /// Checked local playlist load: distinguishes absent key (`Ok(vec![])`), corrupt JSON (`Err(StorageError::CorruptJson)`
    /// with automatic raw-byte backup!), and SQLite I/O failure (`Err(StorageError::Sql)`).
    pub fn load_local_playlists_checked(
        &self,
    ) -> std::result::Result<Vec<crate::portable_lists::LocalPlaylist>, StorageError> {
        Ok(self
            .get_json_checked::<Vec<crate::portable_lists::LocalPlaylist>>("local_playlists_v1")?
            .unwrap_or_default())
    }

    pub fn save_local_playlists(
        &self,
        lists: &[crate::portable_lists::LocalPlaylist],
    ) -> Result<()> {
        self.set_json("local_playlists_v1", &lists)
    }
}

fn protect_json(json: &[u8]) -> Result<Vec<u8>> {
    let mut blob = SECRET_JSON_PREFIX.to_vec();
    blob.extend(dpapi::protect_bytes(json)?);
    Ok(blob)
}

fn is_link_or_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

fn collect_local_tracks_recursive(
    dir: &Path,
    depth: usize,
    seen: &mut HashSet<String>,
    out: &mut Vec<Track>,
) {
    if depth > 6 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if is_link_or_reparse(&meta) {
            continue;
        }
        if meta.is_dir() {
            collect_local_tracks_recursive(&path, depth + 1, seen, out);
            continue;
        }
        if !meta.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_l = ext.to_ascii_lowercase();
        if !matches!(
            ext_l.as_str(),
            "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus"
        ) {
            continue;
        }
        let full_str = path.to_string_lossy().to_string();
        if !seen.insert(full_str.clone()) {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Local Track")
            .trim();
        let (artist, title) = if let Some((a, t)) = stem
            .split_once(" - ")
            .or_else(|| stem.split_once(" — "))
            .or_else(|| stem.split_once(" – "))
        {
            (a.trim().to_string(), t.trim().to_string())
        } else {
            ("Local PC".to_string(), stem.to_string())
        };
        let id = local_path_track_id(&full_str);
        out.push(Track {
            id,
            title,
            user: crate::models::UserProfile {
                id: 0,
                username: artist,
                ..Default::default()
            },
            duration: local_audio_duration_ms(&path, &ext_l).unwrap_or_default(),
            genre: Some(format!("Local {}", ext_l.to_ascii_uppercase())),
            local_path: Some(full_str),
            ..Default::default()
        });
    }
}

fn local_audio_duration_ms(path: &Path, extension: &str) -> Option<u64> {
    use symphonia::core::formats::{TrackType, probe::Hint};
    use symphonia::core::io::MediaSourceStream;
    let file = std::fs::File::open(path).ok()?;
    let source = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(extension);
    let format = symphonia::default::get_probe()
        .probe(&hint, source, Default::default(), Default::default())
        .ok()?;
    let track = format.default_track(TrackType::Audio)?;
    let duration = track.time_base?.calc_duration(track.duration?)?;
    u64::try_from(duration.as_millis()).ok()
}

fn local_path_track_id(path: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in path.as_bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    0x8000_0000_0000_0000 | (hash & 0x7FFF_FFFF_FFFF_FFFF)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_paths(name: &str) -> AppPaths {
        let time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rustsound-test-{name}-{}-{time}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        AppPaths {
            db_path: root.join("rustsound.db"),
            is_portable: true,
            artwork_cache: root.join("artwork"),
            waveform_cache: root.join("waveforms"),
            audio_cache: root.join("audio"),
            downloads_dir: root.join("downloads"),
            themes_dir: root.join("themes"),
            root,
        }
    }

    #[test]
    fn upsert_play_at_updates_without_duplicating_rows() {
        let paths = test_paths("upsert_play");
        let storage = Storage::open_at(paths.clone()).unwrap();
        let track = Track {
            id: 42,
            title: "Test".into(),
            ..Default::default()
        };
        storage.upsert_play_at(&track, 30_000, 1_700_000_000).unwrap();
        storage.upsert_play_at(&track, 95_000, 1_700_000_000).unwrap();
        // Shorter write must not shrink recorded listening duration.
        storage.upsert_play_at(&track, 45_000, 1_700_000_000).unwrap();
        let rows = storage.list_play_history();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].listened_ms, 95_000);
        let _ = std::fs::remove_dir_all(&paths.root);
    }

    #[test]
    fn failed_offline_removal_preserves_database_record() {
        let paths = test_paths("offline-removal");
        let target = paths.downloads_dir.join("not-a-file.mp3");
        std::fs::create_dir_all(&target).unwrap();
        let storage = Storage::open_at(paths.clone()).unwrap();
        let track = Track {
            id: 42,
            ..Default::default()
        };
        storage.register_offline_track(&track, &target, 0).unwrap();
        assert!(storage.remove_offline_track(42).is_err());
        assert_eq!(storage.indexed_offline_path(42).unwrap(), Some(target));
        drop(storage);
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn quota_evicts_oldest_cache_entry_across_directories() {
        let paths = test_paths("quota");
        for dir in [
            &paths.artwork_cache,
            &paths.waveform_cache,
            &paths.audio_cache,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let old = paths.artwork_cache.join("old.jpg");
        let recent = paths.waveform_cache.join("recent.json");
        std::fs::write(&old, b"old!").unwrap();
        std::fs::write(&recent, b"new!").unwrap();
        let old_time = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(old_time)
            .unwrap();
        let storage = Storage::open_at(paths.clone()).unwrap();
        assert_eq!(storage.enforce_cache_quota(4), 4);
        assert!(!old.exists());
        assert!(recent.exists());
        drop(storage);
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn legacy_snapshot_includes_uncheckpointed_records() {
        let paths = test_paths("wal");
        let old_path = paths.root.join("rustcloud.db");
        let old = Connection::open(&old_path).unwrap();
        old.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;
            CREATE TABLE demo(value TEXT); INSERT INTO demo VALUES ('stored in WAL');",
        )
        .unwrap();
        assert!(paths.root.join("rustcloud.db-wal").exists());
        migrate_legacy_database(&old_path, &paths.db_path).unwrap();
        let snapshot = Connection::open(&paths.db_path).unwrap();
        let value: String = snapshot
            .query_row("SELECT value FROM demo", [], |row| row.get(0))
            .unwrap();
        assert_eq!(value, "stored in WAL");
        assert!(old_path.exists());
        drop((snapshot, old));
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn legacy_credentials_migrate_and_social_rows_remain_account_scoped() {
        let paths = test_paths("credentials");
        let storage = Storage::open_at(paths.clone()).unwrap();
        storage.set_json("legacy", &"fixture-secret").unwrap();
        assert_eq!(
            storage
                .get_protected_json::<String>("legacy")
                .unwrap()
                .as_deref(),
            Some("fixture-secret")
        );
        let saved = storage.get_kv_bytes("legacy").unwrap();
        assert!(saved.starts_with(SECRET_JSON_PREFIX));
        assert!(!saved.windows(14).any(|chunk| chunk == b"fixture-secret"));
        storage.set_social_id(1, SocialKind::Like, 8, true).unwrap();
        storage
            .set_social_id(2, SocialKind::Follow, 8, true)
            .unwrap();
        assert_eq!(
            storage.social_ids(1, SocialKind::Like).unwrap(),
            HashSet::from([8])
        );
        assert!(storage.social_ids(2, SocialKind::Like).unwrap().is_empty());
        drop(storage);
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn list_offline_tracks_filters_deleted_files_and_preserves_existing() {
        let paths = test_paths("list-offline");
        std::fs::create_dir_all(&paths.downloads_dir).unwrap();
        let storage = Storage::open_at(paths.clone()).unwrap();

        let kept_file = paths.downloads_dir.join("kept.mp3");
        let missing_file = paths.downloads_dir.join("missing.mp3");
        std::fs::write(&kept_file, b"audio-bytes").unwrap();

        let t1 = Track {
            id: 101,
            title: "Kept".into(),
            ..Default::default()
        };
        let t2 = Track {
            id: 102,
            title: "Missing".into(),
            ..Default::default()
        };
        storage.register_offline_track(&t1, &kept_file, 11).unwrap();
        storage
            .register_offline_track(&t2, &missing_file, 99)
            .unwrap();

        let listed = storage.list_offline_tracks();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].track.id, 101);
        assert_eq!(listed[0].file_size_bytes, 11);

        drop(storage);
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn corrupt_local_playlists_json_is_preserved_in_backup_and_returns_error() {
        let paths = test_paths("corrupt-playlists");
        std::fs::create_dir_all(&paths.root).unwrap();
        let storage = Storage::open_at(paths.clone()).unwrap();
        // Absent key -> Ok(empty)
        assert!(storage.load_local_playlists_checked().unwrap().is_empty());

        // Inject incompatible/corrupt JSON bytes
        let corrupt_raw = br#"{"broken_schema": [1, 2, 3]}"#;
        storage.set_kv_bytes("local_playlists_v1", corrupt_raw).unwrap();

        let err = storage
            .load_local_playlists_checked()
            .expect_err("corrupt JSON must return StorageError::CorruptJson instead of empty list");
        match err {
            StorageError::CorruptJson {
                key,
                backup_key: Some(bak),
                ..
            } => {
                assert_eq!(key, "local_playlists_v1");
                assert_eq!(
                    storage.get_kv_bytes(&bak).as_deref(),
                    Some(corrupt_raw.as_slice()),
                    "original corrupt bytes must be preserved in backup key"
                );
            }
            other => panic!("unexpected error variant: {other:?}"),
        }

        drop(storage);
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn clear_media_cache_report_tracks_deleted_and_locked_files() {
        let paths = test_paths("partial-cache-clear");
        std::fs::create_dir_all(&paths.artwork_cache).unwrap();
        let storage = Storage::open_at(paths.clone()).unwrap();

        let free_file = paths.artwork_cache.join("free.jpg");
        let locked_file = paths.artwork_cache.join("locked.jpg");
        std::fs::write(&free_file, vec![7u8; 512]).unwrap();
        std::fs::write(&locked_file, vec![9u8; 1024]).unwrap();

        #[cfg(windows)]
        let _lock = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&locked_file)
                .unwrap()
        };

        let rep = storage.clear_media_cache_report();
        #[cfg(windows)]
        {
            assert_eq!(rep.deleted_files, 1);
            assert_eq!(rep.freed_bytes, 512);
            assert_eq!(rep.skipped_files, 1);
            assert!(!rep.is_complete(), "partial cleanup must NOT claim complete success");
            drop(_lock);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(rep.deleted_files, 2);
            assert_eq!(rep.freed_bytes, 1536);
            assert_eq!(rep.skipped_files, 0);
            assert!(rep.is_complete());
        }

        drop(storage);
        std::fs::remove_dir_all(paths.root).unwrap();
    }

    #[test]
    fn sc_cookies_dpapi_roundtrip_account_isolation_and_clear_on_logout() {
        let paths = test_paths("sc-cookies-dpapi");
        std::fs::create_dir_all(&paths.root).unwrap();
        let storage = Storage::open_at(paths.clone()).unwrap();

        let cookies = vec![rc_net::SoundCloudCookie {
            name: "datadome".into(),
            value: "dd_valid_123~xyz".into(),
            domain: ".soundcloud.com".into(),
            path: "/".into(),
            secure: true,
            http_only: true,
            expires: None,
        }];
        storage
            .save_sc_cookies(101, &cookies, Some("Mozilla/5.0 Chrome/142.0.0.0"))
            .unwrap();

        let (loaded, ua) = storage.load_sc_cookies(101).expect("saved cookies must load");
        assert_eq!(loaded, cookies);
        assert_eq!(ua.as_deref(), Some("Mozilla/5.0 Chrome/142.0.0.0"));

        // Must never leak cookies across different accounts
        assert!(storage.load_sc_cookies(202).is_none());

        // Switching accounts via save_soundcloud_session must clear previous account cookies
        let profile_a = crate::UserProfile {
            id: 101,
            username: "alpha".into(),
            ..Default::default()
        };
        storage
            .save_soundcloud_session("2-101-token-aaaa", &profile_a)
            .unwrap();
        storage
            .save_sc_cookies(101, &cookies, Some("Mozilla/5.0 Chrome/142.0.0.0"))
            .unwrap();
        let profile_b = crate::UserProfile {
            id: 202,
            username: "beta".into(),
            ..Default::default()
        };
        storage
            .save_soundcloud_session("2-202-token-bbbb", &profile_b)
            .unwrap();
        assert!(storage.load_sc_cookies(101).is_none());
        assert!(storage.load_sc_cookies(202).is_none());

        // clear_oauth_token (logout) must wipe saved cookies
        storage.save_sc_cookies(202, &cookies, None).unwrap();
        assert!(storage.load_sc_cookies(202).is_some());
        storage.clear_oauth_token().unwrap();
        assert!(storage.load_sc_cookies(202).is_none());

        drop(storage);
        std::fs::remove_dir_all(paths.root).unwrap();
    }
}
