use parking_lot::{Condvar, Mutex};
use rc_core::Track;
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(target_os = "windows")]
struct IpcPipe(std::fs::File);
#[cfg(target_os = "linux")]
struct IpcPipe(std::os::unix::net::UnixStream);
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
struct IpcPipe;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum DiscordStatus {
    Disabled,
    Waiting,
    Ready,
    Active,
    Rejected,
}

pub const APPLICATION_ID: &str = "1581373599246192650";

struct State {
    enabled: bool,
    activity: Option<Value>,
    revision: u64,
    status: DiscordStatus,
    stop: bool,
}

pub struct DiscordRpc {
    shared: Arc<(Mutex<State>, Condvar)>,
}

impl DiscordRpc {
    pub fn new(enabled: bool) -> Self {
        let status = if enabled {
            DiscordStatus::Waiting
        } else {
            DiscordStatus::Disabled
        };
        let shared = Arc::new((
            Mutex::new(State {
                enabled,
                activity: None,
                revision: 1,
                status,
                stop: false,
            }),
            Condvar::new(),
        ));
        let task = shared.clone();
        let _ = std::thread::Builder::new()
            .name("rc-discord".into())
            .spawn(move || worker(task));
        Self { shared }
    }

    pub fn set_enabled(&self, enabled: bool) {
        let mut state = self.shared.0.lock();
        if state.enabled != enabled {
            state.enabled = enabled;
            state.status = if !enabled {
                DiscordStatus::Disabled
            } else {
                DiscordStatus::Waiting
            };
            state.revision = state.revision.wrapping_add(1);
            self.shared.1.notify_one();
        }
    }

    pub fn status(&self) -> DiscordStatus {
        self.shared.0.lock().status
    }

    pub fn update_track(&self, track: &Track, is_playing: bool, position_secs: f64) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let activity = track_activity(track, is_playing, position_secs, now);
        let mut state = self.shared.0.lock();
        state.activity = Some(activity);
        state.revision = state.revision.wrapping_add(1);
        self.shared.1.notify_one();
    }

    pub fn clear_activity(&self) {
        let mut state = self.shared.0.lock();
        if state.activity.take().is_some() {
            state.revision = state.revision.wrapping_add(1);
            self.shared.1.notify_one();
        }
    }
}

fn clamp_discord_field(raw: &str, max_chars: usize, fallback: &str) -> String {
    let trimmed = raw.trim();
    let mut out: String = if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(max_chars).collect()
    };
    while out.chars().count() < 2 {
        out.push('\u{200B}');
    }
    out
}

fn valid_discord_image_url(url: &str) -> bool {
    url.starts_with("https://") && url.len() <= 256 && !url.chars().any(char::is_whitespace)
}

fn valid_soundcloud_button_url(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && matches!(u.host_str(), Some("soundcloud.com" | "www.soundcloud.com" | "on.soundcloud.com"))
            && url.len() <= 512
    })
}

fn track_activity(track: &Track, playing: bool, position_secs: f64, now: u64) -> Value {
    let title = clamp_discord_field(&track.title, 120, "Rustsound");
    let artist = clamp_discord_field(track.user.display_name(), 96, "SoundCloud");
    let position = position_secs.max(0.0) as u64;
    let duration_secs = track.duration_ms() / 1000;

    let large_image = track
        .best_artwork_url()
        .filter(|u| valid_discord_image_url(u))
        .unwrap_or_else(|| "rustsound".to_string());
    let large_text = clamp_discord_field(&format!("{title} — {artist}"), 128, "Rustsound");

    let mut activity = json!({
        "type": 2,
        "details": title,
        "status_display_type": 2,
        "state": artist,
        "assets": {
            "large_image": large_image,
            "large_text": large_text,
            "small_image": "rustsound",
            "small_text": "Rustsound",
        }
    });

    if playing {
        let start = now.saturating_sub(position);
        if duration_secs > 0 {
            let end = start.saturating_add(duration_secs.max(position.saturating_add(1)));
            activity["timestamps"] = json!({"start": start, "end": end});
        } else {
            activity["timestamps"] = json!({"start": start});
        }
    } else {
        let paused_state = clamp_discord_field(
            &format!("{artist}  -  Paused {:02}:{:02}", position / 60, position % 60),
            120,
            "Paused",
        );
        activity["state"] = json!(paused_state);
    }

    if let Some(ref permalink) = track.permalink_url
        && valid_soundcloud_button_url(permalink)
    {
        activity["buttons"] = json!([{
            "label": "Слушать в SoundCloud",
            "url": permalink,
        }]);
    }
    activity
}

impl Drop for DiscordRpc {
    fn drop(&mut self) {
        self.shared.0.lock().stop = true;
        self.shared.1.notify_one();
    }
}

fn worker(shared: Arc<(Mutex<State>, Condvar)>) {
    let mut pipe: Option<IpcPipe> = None;
    let mut sent_revision = 0;
    loop {
        let (enabled, activity, revision, stop) = {
            let mut state = shared.0.lock();
            if state.revision == sent_revision && !state.stop {
                shared.1.wait_for(&mut state, Duration::from_secs(8));
            }
            (
                state.enabled,
                state.activity.clone(),
                state.revision,
                state.stop,
            )
        };
        let desired = enabled && !stop;
        if !desired && let Some(mut old) = pipe.take() {
            let _ = send_activity(&mut old, None, revision);
        }
        if stop {
            break;
        }
        if !desired {
            sent_revision = revision;
            continue;
        }

        let status = (|| {
            if pipe.is_none() {
                pipe = Some(connect(APPLICATION_ID)?);
                sent_revision = 0;
            }
            let connection = pipe.as_mut().expect("connected Discord pipe");
            if revision != sent_revision {
                send_activity(connection, activity.clone(), revision)?;
                sent_revision = revision;
            }
            Ok::<_, io::Error>(if activity.is_some() {
                DiscordStatus::Active
            } else {
                DiscordStatus::Ready
            })
        })()
        .unwrap_or_else(|error| {
            pipe = None;
            sent_revision = revision;
            if error.kind() == io::ErrorKind::PermissionDenied {
                DiscordStatus::Rejected
            } else {
                DiscordStatus::Waiting
            }
        });
        let mut state = shared.0.lock();
        if state.revision == revision && state.enabled && !state.stop {
            state.status = status;
        }
    }
}

#[cfg(target_os = "windows")]
fn connect(id: &str) -> io::Result<IpcPipe> {
    use std::fs::OpenOptions;
    for i in 0..10 {
        let path = format!(r"\\.\pipe\discord-ipc-{i}");
        if let Ok(file) = OpenOptions::new().read(true).write(true).open(path) {
            let mut pipe = IpcPipe(file);
            write_frame(&mut pipe, 0, &json!({"v": 1, "client_id": id}).to_string())?;
            wait_for_reply(&mut pipe, |value| value["evt"] == "READY")?;
            return Ok(pipe);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Discord IPC not present",
    ))
}

#[cfg(target_os = "linux")]
fn connect(id: &str) -> io::Result<IpcPipe> {
    use std::os::unix::net::UnixStream;
    let mut dirs = Vec::new();
    for key in ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"] {
        if let Some(val) = std::env::var_os(key) {
            let base = std::path::PathBuf::from(val);
            if key == "XDG_RUNTIME_DIR" {
                dirs.push(base.join("app/com.discordapp.Discord"));
                dirs.push(base.join("app/dev.vencord.Vesktop"));
                dirs.push(base.join("snap.discord"));
                dirs.push(base.join(".flatpak/dev.vencord.Vesktop/xdg-run"));
            }
            dirs.push(base);
        }
    }
    dirs.push(std::path::PathBuf::from("/tmp"));

    for dir in dirs {
        for i in 0..10 {
            let path = dir.join(format!("discord-ipc-{i}"));
            if path.exists()
                && let Ok(stream) = UnixStream::connect(&path)
            {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
                let mut pipe = IpcPipe(stream);
                write_frame(&mut pipe, 0, &json!({"v": 1, "client_id": id}).to_string())?;
                wait_for_reply(&mut pipe, |value| value["evt"] == "READY")?;
                return Ok(pipe);
            }
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "Discord IPC socket not present",
    ))
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn connect(_id: &str) -> io::Result<IpcPipe> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Discord IPC unsupported",
    ))
}

impl Read for IpcPipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            self.0.read(buf)
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            let _ = buf;
            Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
        }
    }
}

impl Write for IpcPipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            self.0.write(buf)
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            let _ = buf;
            Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            self.0.flush()
        }
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            Ok(())
        }
    }
}

fn send_activity(pipe: &mut IpcPipe, activity: Option<Value>, revision: u64) -> io::Result<()> {
    let nonce = format!("rustsound-{revision}");
    let payload = json!({
        "cmd": "SET_ACTIVITY",
        "args": {"pid": std::process::id(), "activity": activity},
        "nonce": nonce,
    });
    write_frame(pipe, 1, &payload.to_string())?;
    wait_for_reply(pipe, |value| {
        value["cmd"] == "SET_ACTIVITY" && value["nonce"] == nonce
    })
}

fn wait_for_reply(file: &mut IpcPipe, expected: impl Fn(&Value) -> bool) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        wait_for_bytes(file, 8, deadline)?;
        let mut header = [0; 8];
        file.read_exact(&mut header)?;
        let opcode = u32::from_le_bytes(header[..4].try_into().unwrap());
        let length = u32::from_le_bytes(header[4..].try_into().unwrap());
        if length > 65_536 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Discord IPC frame is too large",
            ));
        }
        wait_for_bytes(file, length, deadline)?;
        let mut data = vec![0; length as usize];
        file.read_exact(&mut data)?;
        if opcode == 3 {
            write_frame(file, 4, std::str::from_utf8(&data).unwrap_or("{}"))?;
            continue;
        }
        let value: Value = serde_json::from_slice(&data)?;
        if opcode == 2 {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "Discord closed the IPC pipe",
            ));
        }
        if value["evt"] == "ERROR" {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Discord rejected Rich Presence",
            ));
        }
        if expected(&value) {
            return Ok(());
        }
    }
}

#[cfg(target_os = "windows")]
fn wait_for_bytes(file: &IpcPipe, count: u32, deadline: Instant) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;
    while Instant::now() < deadline {
        let mut available = 0;
        if unsafe {
            PeekNamedPipe(
                file.0.as_raw_handle(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                &mut available,
                std::ptr::null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        if available >= count {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "Discord IPC reply timed out",
    ))
}

#[cfg(target_os = "linux")]
fn wait_for_bytes(file: &IpcPipe, _count: u32, deadline: Instant) -> io::Result<()> {
    use std::os::unix::io::AsRawFd;
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Discord IPC reply timed out",
            ));
        }
        let timeout_ms = deadline
            .duration_since(now)
            .as_millis()
            .min(i32::MAX as u128) as i32;
        let mut pfd = libc::pollfd {
            fd: file.0.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        if rc == 0 {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "Discord IPC reply timed out",
            ));
        }
        if (pfd.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL)) != 0
            && (pfd.revents & libc::POLLIN) == 0
        {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionReset,
                "Discord IPC socket closed",
            ));
        }
        return Ok(());
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn wait_for_bytes(_file: &IpcPipe, _count: u32, _deadline: Instant) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
}

fn write_frame(file: &mut IpcPipe, opcode: u32, payload: &str) -> io::Result<()> {
    let mut frame = Vec::with_capacity(8 + payload.len());
    frame.extend_from_slice(&opcode.to_le_bytes());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload.as_bytes());
    file.write_all(&frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn activity_uses_elapsed_position_after_seek_and_freezes_on_pause() {
        let track = Track {
            title: "Example track".into(),
            duration: 210_000,
            artwork_url: Some("https://i1.sndcdn.com/artworks-abc-large.jpg".into()),
            permalink_url: Some("https://soundcloud.com/artist/example-track".into()),
            ..Track::default()
        };
        let activity = track_activity(&track, true, 75.8, 1000);
        assert_eq!(activity["status_display_type"], 2);
        assert_eq!(activity["details"], "Example track");
        assert_eq!(activity["timestamps"], json!({"start": 925, "end": 1135}));
        assert_eq!(
            activity["assets"]["large_image"],
            "https://i1.sndcdn.com/artworks-abc-t500x500.jpg"
        );
        assert_eq!(activity["assets"]["small_image"], "rustsound");
        assert_eq!(
            activity["buttons"][0]["url"],
            "https://soundcloud.com/artist/example-track"
        );
        let paused = track_activity(&track, false, 75.8, 1010);
        assert!(paused.get("timestamps").is_none());
        assert!(paused["state"].as_str().unwrap().ends_with("01:15"));
    }

    #[test]
    fn activity_pads_short_fields_and_falls_back_when_no_artwork() {
        let track = Track {
            title: "A".into(),
            ..Track::default()
        };
        let activity = track_activity(&track, true, 0.0, 500);
        assert!(activity["details"].as_str().unwrap().chars().count() >= 2);
        assert!(activity["state"].as_str().unwrap().chars().count() >= 2);
        assert_eq!(activity["assets"]["large_image"], "rustsound");
        assert!(activity.get("buttons").is_none());
    }
}
