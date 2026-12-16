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
        .context("Папка локальных данных Windows недоступна")?
        .join("Rustsound")
        .join("link-inbox"))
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
}
