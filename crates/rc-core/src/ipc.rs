use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MAX_URL_BYTES: usize = 4096;
static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static IPC_BACKOFF: OnceLock<Mutex<HashMap<PathBuf, (Instant, u8)>>> = OnceLock::new();

pub fn is_soundcloud_url(input: &str) -> bool {
    input.len() <= MAX_URL_BYTES
        && url::Url::parse(input).is_ok_and(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.port_or_known_default() == Some(443)
                && url.host_str().is_some_and(|host| {
                    host == "soundcloud.com" || host.ends_with(".soundcloud.com")
                })
        })
}

fn inbox_path() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("Папка локальных данных пользователя недоступна")?
        .join("Rustsound")
        .join("link-inbox"))
}

/// Returns the per-user private runtime directory on Linux (`$XDG_RUNTIME_DIR/rustsound`
/// or `/tmp/rustsound-<uid>`), enforcing mode `0700` and owner check.
#[cfg(target_os = "linux")]
pub fn linux_runtime_dir() -> Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

    let uid = unsafe { libc::geteuid() };
    let dir = match std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        Some(base) => base.join("rustsound"),
        None => PathBuf::from(format!("/tmp/rustsound-rt-{uid}")),
    };
    if !dir.exists() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&dir)?;
    }
    let meta = std::fs::symlink_metadata(&dir)?;
    ensure!(
        meta.is_dir() && !meta.file_type().is_symlink(),
        "Небезопасный каталог runtime IPC"
    );
    ensure!(meta.uid() == uid, "Чужой владелец каталога runtime IPC");
    if meta.permissions().mode() & 0o077 != 0 {
        let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

#[cfg(target_os = "linux")]
pub fn linux_ipc_socket_path() -> Result<PathBuf> {
    Ok(linux_runtime_dir()?.join("ipc.sock"))
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcCommand {
    Focus,
    OpenUrl(String),
}

/// Sends a `FOCUS` or `URL <soundcloud-url>` command to an already-running Linux instance.
#[cfg(target_os = "linux")]
pub fn send_linux_ipc_command(cmd: &IpcCommand) -> Result<()> {
    use std::os::unix::net::UnixStream;
    let sock_path = linux_ipc_socket_path()?;
    let mut stream = UnixStream::connect(&sock_path)?;
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let line = match cmd {
        IpcCommand::Focus => "FOCUS\n".to_string(),
        IpcCommand::OpenUrl(url) => {
            ensure!(is_soundcloud_url(url), "Некорректная ссылка SoundCloud");
            format!("URL {url}\n")
        }
    };
    stream.write_all(line.as_bytes())?;
    stream.flush()?;
    Ok(())
}

/// Binds the Linux Unix Domain Socket listener with mode `0600` (clears stale sockets only
/// after the caller already holds the single-instance flock).
#[cfg(target_os = "linux")]
pub fn bind_linux_ipc_listener() -> Result<std::os::unix::net::UnixListener> {
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixListener;
    let sock_path = linux_ipc_socket_path()?;
    if sock_path.exists() {
        let _ = std::fs::remove_file(&sock_path);
    }
    let listener = UnixListener::bind(&sock_path)?;
    let _ = std::fs::set_permissions(&sock_path, std::fs::Permissions::from_mode(0o600));
    Ok(listener)
}

#[cfg(target_os = "linux")]
pub fn parse_linux_ipc_line(line: &str) -> Option<IpcCommand> {
    let trimmed = line.trim();
    if trimmed == "FOCUS" {
        return Some(IpcCommand::Focus);
    }
    if let Some(url) = trimmed.strip_prefix("URL ")
        && is_soundcloud_url(url)
    {
        return Some(IpcCommand::OpenUrl(url.to_string()));
    }
    None
}

pub fn queue_soundcloud_url(url: &str) -> Result<()> {
    queue_soundcloud_url_in(&inbox_path()?, url)
}

pub fn queue_soundcloud_url_in(inbox: &Path, url: &str) -> Result<()> {
    ensure!(is_soundcloud_url(url), "Некорректная ссылка SoundCloud");
    std::fs::create_dir_all(inbox)?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let id = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let temp = inbox.join(format!(
        "{now:032}-{:010}-{id:020}.part",
        std::process::id()
    ));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let result = file
        .write_all(url.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&temp, temp.with_extension("url")));
    if result.is_err() {
        let _ = std::fs::remove_file(temp);
    }
    Ok(result?)
}

/// Reads and consumes the next readable SoundCloud URL from the inbox directory.
/// Temporarily locked or unreadable files are deferred with exponential backoff so a single
/// stuck file NEVER blocks subsequent links or triggers tight disk polling.
pub fn take_soundcloud_url() -> Result<Option<String>> {
    take_soundcloud_url_from(&inbox_path()?)
}

pub fn take_soundcloud_url_from(inbox: &Path) -> Result<Option<String>> {
    let entries = match std::fs::read_dir(inbox) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut paths = Vec::new();
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_file() && path.extension().is_some_and(|ext| ext == "url") {
            paths.push(path);
        }
    }
    paths.sort_unstable();

    let backoff_map = IPC_BACKOFF.get_or_init(|| Mutex::new(HashMap::new()));
    let now = Instant::now();
    // Prune backoff entries for files that no longer exist.
    {
        let mut guard = backoff_map.lock();
        guard.retain(|p, _| paths.contains(p));
    }

    for path in paths {
        if backoff_map
            .lock()
            .get(&path)
            .is_some_and(|&(retry_at, _)| retry_at > now)
        {
            continue;
        }

        let read_res = (|| -> std::io::Result<Vec<u8>> {
            let mut bytes = Vec::new();
            std::fs::File::open(&path)?
                .take((MAX_URL_BYTES + 1) as u64)
                .read_to_end(&mut bytes)?;
            std::fs::remove_file(&path)?;
            Ok(bytes)
        })();

        match read_res {
            Ok(bytes) => {
                backoff_map.lock().remove(&path);
                if let Ok(url) = String::from_utf8(bytes)
                    && is_soundcloud_url(&url)
                {
                    return Ok(Some(url));
                }
            }
            Err(err) => {
                let mut guard = backoff_map.lock();
                let tries = guard
                    .get(&path)
                    .map(|(_, n)| n.saturating_add(1))
                    .unwrap_or(1);
                let delay_secs = match tries {
                    1 => 2,
                    2 => 5,
                    3 => 15,
                    _ => 60,
                };
                guard.insert(path.clone(), (now + Duration::from_secs(delay_secs), tries.min(4)));
                tracing::debug!("IPC link entry temporarily unavailable (retry in {delay_secs}s): {err}");
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn locked_or_unreadable_first_entry_does_not_block_next_url() {
        let tmp = std::env::temp_dir().join(format!(
            "rustsound-ipc-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        // Create a directory named with `.url` (unreadable as file) AND a locked file on Windows,
        // plus a valid second `.url` file sorted after it.
        let bad_file = tmp.join("00000000000000000000000000000001-locked.url");
        std::fs::write(&bad_file, b"https://soundcloud.com/artist/locked").unwrap();
        // Hold an exclusive share-mode=0 handle on Windows so opening/deleting fails!
        #[cfg(windows)]
        let _lock_guard = {
            use std::os::windows::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(&bad_file)
                .unwrap()
        };

        let good_file = tmp.join("00000000000000000000000000000002-good.url");
        std::fs::write(&good_file, b"https://soundcloud.com/artist/good-track").unwrap();

        let got = take_soundcloud_url_from(&tmp).unwrap();
        assert_eq!(
            got.as_deref(),
            Some("https://soundcloud.com/artist/good-track"),
            "second valid URL must still be processed when the first is locked"
        );
        assert!(bad_file.exists(), "locked first file should remain for deferred retry");

        #[cfg(windows)]
        drop(_lock_guard);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_ipc_parser_accepts_focus_and_strict_soundcloud_urls() {
        assert_eq!(parse_linux_ipc_line("FOCUS\n"), Some(IpcCommand::Focus));
        assert_eq!(
            parse_linux_ipc_line("URL https://soundcloud.com/artist/track\n"),
            Some(IpcCommand::OpenUrl(
                "https://soundcloud.com/artist/track".to_string()
            ))
        );
        assert!(parse_linux_ipc_line("URL https://evil.example/track\n").is_none());
        assert!(parse_linux_ipc_line("EXEC rm -rf /\n").is_none());
    }
}
