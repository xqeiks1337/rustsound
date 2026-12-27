//! Optional elevated packet-level `zapret2` (`winws2` / `nfqws2`) helper orchestration.
//!
//! `rustsound.exe` itself MUST stay non-elevated so Explorer drag-and-drop (UIPI), normal
//! autostart, Discord RPC, and browser CDP sign-in continue to work cleanly. When a user
//! explicitly opts into packet-level DPI bypass (`WinDivert` on Windows / `NFQUEUE` on Linux),
//! this module validates the user-supplied binary (including optional SHA-256 pinning), writes a
//! strictly scoped SoundCloud `--hostlist`, and launches only the helper with elevation.

use crate::config::{Zapret2HelperConfig, Zapret2Preset};
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::io::Read;
use std::path::{Path, PathBuf};

pub const SCHTASK_NAME: &str = "Rustsound-DPI-Helper";

const SOUNDCLOUD_HOSTLIST: &[&str] = &[
    "soundcloud.com",
    "www.soundcloud.com",
    "m.soundcloud.com",
    "on.soundcloud.com",
    "secure.soundcloud.com",
    "api-v2.soundcloud.com",
    "api-auth.soundcloud.com",
    "sndcdn.com",
    "sc-static.net",
    "soundcloud.cloud",
    "captcha-delivery.com",
    "datadome.co",
];

const OAUTH_PROVIDER_HOSTLIST: &[&str] = &[
    "accounts.google.com",
    "oauth2.googleapis.com",
    "appleid.apple.com",
];

/// Generates the domain allowlist passed to `--hostlist` so packet manipulation only touches SoundCloud.
pub fn build_hostlist(include_oauth_providers: bool) -> String {
    let mut out = String::new();
    for host in SOUNDCLOUD_HOSTLIST {
        out.push_str(host);
        out.push('\n');
    }
    if include_oauth_providers {
        for host in OAUTH_PROVIDER_HOSTLIST {
            out.push_str(host);
            out.push('\n');
        }
    }
    out
}

/// Writes the scoped hostlist atomically to `dir/rustsound-zapret2-hostlist.txt`.
pub fn write_hostlist(dir: &Path, include_oauth_providers: bool) -> Result<PathBuf> {
    std::fs::create_dir_all(dir)
        .with_context(|| format!("Не удалось создать каталог hostlist: {}", dir.display()))?;
    let path = dir.join("rustsound-zapret2-hostlist.txt");
    let tmp = dir.join("rustsound-zapret2-hostlist.txt.tmp");
    std::fs::write(&tmp, build_hostlist(include_oauth_providers))?;
    std::fs::rename(&tmp, &path)?;
    Ok(path)
}

/// Builds curated `winws2` / `nfqws2` arguments targeting HTTPS/443 TLS ClientHello for SoundCloud hosts.
pub fn build_zapret2_args(
    preset: Zapret2Preset,
    hostlist_path: &Path,
    lua_dir: Option<&Path>,
) -> Vec<String> {
    let mut args = Vec::new();
    #[cfg(not(windows))]
    args.push("--qnum=200".to_string());
    if let Some(dir) = lua_dir {
        args.push(format!("--lua-init=@{}", dir.join("zapret-lib.lua").display()));
        args.push(format!(
            "--lua-init=@{}",
            dir.join("zapret-antidpi.lua").display()
        ));
    }
    args.push("--filter-tcp=443".to_string());
    args.push("--filter-l7=tls".to_string());
    args.push("--payload=tls_client_hello".to_string());
    args.push(format!("--hostlist={}", hostlist_path.display()));
    args.push(format!("--lua-desync={}", preset.lua_desync_arg()));
    args
}

/// Validates that the configured helper binary exists, is a regular file, and matches any pinned SHA-256.
pub fn validate_helper_binary(cfg: &Zapret2HelperConfig) -> Result<PathBuf> {
    let raw = cfg
        .binary_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Не указан путь к winws2.exe / nfqws2"))?;
    let path = PathBuf::from(raw);
    ensure!(
        path.is_file(),
        "Файл помощника не найден: {}",
        path.display()
    );
    if let Some(expected) = cfg
        .pinned_sha256
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
    {
        ensure!(
            expected.len() == 64 && expected.bytes().all(|b| b.is_ascii_hexdigit()),
            "Некорректный SHA-256 (ожидается 64 hex-символа)"
        );
        let actual = sha256_file_hex(&path)?;
        ensure!(
            actual == expected,
            "SHA-256 файла помощника не совпадает (ожидался {expected}, получен {actual})"
        );
    }
    Ok(path)
}

/// Computes the exact `schtasks` CLI arguments to create a logon task running the helper elevated
/// without prompting UAC on every Windows sign-in.
pub fn build_schtask_create_args(binary_path: &Path, helper_args: &[String]) -> Vec<String> {
    let quoted_bin = format!("\"{}\"", binary_path.display());
    let joined_args = helper_args
        .iter()
        .map(|a| {
            if a.contains(' ') {
                format!("\"{a}\"")
            } else {
                a.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    let tr = if joined_args.is_empty() {
        quoted_bin
    } else {
        format!("{quoted_bin} {joined_args}")
    };
    vec![
        "/Create".into(),
        "/F".into(),
        "/RL".into(),
        "HIGHEST".into(),
        "/SC".into(),
        "ONLOGON".into(),
        "/TN".into(),
        SCHTASK_NAME.into(),
        "/TR".into(),
        tr,
    ]
}

/// Computes the `schtasks` CLI arguments to remove the optional autostart task.
pub fn build_schtask_delete_args() -> Vec<String> {
    vec![
        "/Delete".into(),
        "/F".into(),
        "/TN".into(),
        SCHTASK_NAME.into(),
    ]
}

/// Escapes a single argument for Windows `CommandLineToArgvW` (e.g. `ShellExecuteW` parameters).
#[cfg(any(windows, test))]
fn quote_windows_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(ch);
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

/// Starts the helper binary using Windows UAC (`runas`) without elevating `rustsound.exe`.
#[cfg(windows)]
pub fn launch_helper_elevated(
    cfg: &Zapret2HelperConfig,
    state_dir: &Path,
    include_oauth_providers: bool,
) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let bin = validate_helper_binary(cfg)?;
    let hostlist = write_hostlist(state_dir, include_oauth_providers)?;
    let lua_dir = bin.parent().map(|p| p.join("lua")).filter(|p| p.is_dir());
    let args = build_zapret2_args(cfg.preset, &hostlist, lua_dir.as_deref());
    let params = args
        .iter()
        .map(|a| quote_windows_arg(a))
        .collect::<Vec<_>>()
        .join(" ");

    let verb_w: Vec<u16> = "runas\0".encode_utf16().collect();
    let file_w: Vec<u16> = bin
        .to_string_lossy()
        .encode_utf16()
        .chain([0])
        .collect();
    let params_w: Vec<u16> = params.encode_utf16().chain([0]).collect();
    let dir_w: Vec<u16> = bin
        .parent()
        .unwrap_or(state_dir)
        .to_string_lossy()
        .encode_utf16()
        .chain([0])
        .collect();

    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb_w.as_ptr(),
            file_w.as_ptr(),
            params_w.as_ptr(),
            dir_w.as_ptr(),
            SW_HIDE,
        )
    } as isize;
    if rc <= 32 {
        bail!("Не удалось запустить помощник (код ShellExecute {rc}; возможно, UAC отклонён)");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn launch_helper_elevated(
    cfg: &Zapret2HelperConfig,
    state_dir: &Path,
    include_oauth_providers: bool,
) -> Result<()> {
    let bin = validate_helper_binary(cfg)?;
    let has_pkexec = std::process::Command::new("sh")
        .args(["-c", "command -v pkexec >/dev/null 2>&1"])
        .status()
        .is_ok_and(|s| s.success());
    ensure!(
        has_pkexec,
        "Не найден pkexec (polkit). Установи polkit, чтобы запускать nfqws2."
    );
    let hostlist = write_hostlist(state_dir, include_oauth_providers)?;
    let lua_dir = bin.parent().map(|p| p.join("lua")).filter(|p| p.is_dir());
    let args = build_zapret2_args(cfg.preset, &hostlist, lua_dir.as_deref());
    let _child = std::process::Command::new("pkexec")
        .arg(&bin)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .context("Не удалось запустить pkexec для nfqws2")?;
    Ok(())
}

/// Checks if `winws2.exe` / `nfqws2` is currently running.
pub fn is_helper_running() -> bool {
    #[cfg(windows)]
    {
        let out = std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq winws2.exe", "/NH"])
            .output();
        out.is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout)
                .to_ascii_lowercase()
                .contains("winws2.exe")
        })
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("pgrep")
            .args(["-x", "nfqws2"])
            .status()
            .is_ok_and(|s| s.success())
    }
}

/// Requests graceful/elevated termination of the optional helper process.
#[cfg(windows)]
pub fn stop_helper() -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    if !is_helper_running() {
        return Ok(());
    }
    let verb_w: Vec<u16> = "runas\0".encode_utf16().collect();
    let file_w: Vec<u16> = "taskkill.exe\0".encode_utf16().collect();
    let params_w: Vec<u16> = "/F /IM winws2.exe\0".encode_utf16().collect();
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb_w.as_ptr(),
            file_w.as_ptr(),
            params_w.as_ptr(),
            std::ptr::null(),
            SW_HIDE,
        )
    } as isize;
    if rc <= 32 {
        bail!("Не удалось остановить winws2.exe (код {rc})");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn stop_helper() -> Result<()> {
    if !is_helper_running() {
        return Ok(());
    }
    let _ = std::process::Command::new("pkexec")
        .args(["pkill", "-x", "nfqws2"])
        .status();
    Ok(())
}

/// Registers or removes the Windows logon scheduled task for the elevated helper.
#[cfg(windows)]
pub fn set_autostart_task(
    enable: bool,
    cfg: &Zapret2HelperConfig,
    state_dir: &Path,
    include_oauth_providers: bool,
) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_HIDE;
    let params = if enable {
        let bin = validate_helper_binary(cfg)?;
        let hostlist = write_hostlist(state_dir, include_oauth_providers)?;
        let lua_dir = bin.parent().map(|p| p.join("lua")).filter(|p| p.is_dir());
        let args = build_zapret2_args(cfg.preset, &hostlist, lua_dir.as_deref());
        build_schtask_create_args(&bin, &args)
            .iter()
            .map(|a| quote_windows_arg(a))
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        build_schtask_delete_args()
            .iter()
            .map(|a| quote_windows_arg(a))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let verb_w: Vec<u16> = "runas\0".encode_utf16().collect();
    let file_w: Vec<u16> = "schtasks.exe\0".encode_utf16().collect();
    let params_w: Vec<u16> = params.encode_utf16().chain([0]).collect();
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb_w.as_ptr(),
            file_w.as_ptr(),
            params_w.as_ptr(),
            std::ptr::null(),
            SW_HIDE,
        )
    } as isize;
    if rc <= 32 {
        bail!("Не удалось обновить задачу Планировщика Windows (код {rc})");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set_autostart_task(
    _enable: bool,
    _cfg: &Zapret2HelperConfig,
    _state_dir: &Path,
    _include_oauth_providers: bool,
) -> Result<()> {
    bail!("Автозапуск через Планировщик доступен только в Windows")
}

/// Computes lowercase hex SHA-256 of a file using zero external dependencies.
pub fn sha256_file_hex(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("Не удалось открыть файл {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

// Compact FIPS 180-4 SHA-256 implementation (matches rc-installer::sha256 without adding deps).
struct Sha256 {
    h: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_len: u64,
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

impl Sha256 {
    fn new() -> Self {
        Self {
            h: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
                0x5be0cd19,
            ],
            buf: [0; 64],
            buf_len: 0,
            total_len: 0,
        }
    }

    fn update(&mut self, mut input: &[u8]) {
        self.total_len = self.total_len.wrapping_add(input.len() as u64);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(input.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&input[..take]);
            self.buf_len += take;
            input = &input[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        while input.len() >= 64 {
            let mut block = [0u8; 64];
            block.copy_from_slice(&input[..64]);
            self.compress(&block);
            input = &input[64..];
        }
        if !input.is_empty() {
            self.buf[..input.len()].copy_from_slice(input);
            self.buf_len = input.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let bit_len = self.total_len.wrapping_mul(8);
        self.update(&[0x80]);
        if self.buf_len > 56 {
            let zeros = [0u8; 64];
            let rem = 64 - self.buf_len;
            self.update(&zeros[..rem]);
        }
        let pad_zeros = 56 - self.buf_len;
        if pad_zeros > 0 {
            let zeros = [0u8; 56];
            self.update(&zeros[..pad_zeros]);
        }
        self.update(&bit_len.to_be_bytes());
        let mut out = String::with_capacity(64);
        for w in self.h {
            out.push_str(&format!("{w:08x}"));
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0u32; 64];
        for (i, word) in w[..16].iter_mut().enumerate() {
            *word = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        self.h[0] = self.h[0].wrapping_add(a);
        self.h[1] = self.h[1].wrapping_add(b);
        self.h[2] = self.h[2].wrapping_add(c);
        self.h[3] = self.h[3].wrapping_add(d);
        self.h[4] = self.h[4].wrapping_add(e);
        self.h[5] = self.h[5].wrapping_add(f);
        self.h[6] = self.h[6].wrapping_add(g);
        self.h[7] = self.h[7].wrapping_add(h);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hostlist_scopes_strictly_to_soundcloud_unless_oauth_opted_in() {
        let base = build_hostlist(false);
        assert!(base.contains("soundcloud.com"));
        assert!(base.contains("sndcdn.com"));
        assert!(!base.contains("accounts.google.com"));

        let with_oauth = build_hostlist(true);
        assert!(with_oauth.contains("accounts.google.com"));
        assert!(with_oauth.contains("appleid.apple.com"));
    }

    #[test]
    fn builds_zapret2_args_and_schtask_command() {
        let args = build_zapret2_args(
            Zapret2Preset::MultiDisorder,
            Path::new(r"C:\Program Data\hostlist.txt"),
            Some(Path::new(r"C:\zapret2\lua")),
        );
        assert!(args.iter().any(|a| a.contains("zapret-antidpi.lua")));
        assert!(args.iter().any(|a| a == "--lua-desync=multidisorder:pos=1,midsld"));
        let task = build_schtask_create_args(Path::new(r"C:\zapret2\winws2.exe"), &args);
        assert!(task.contains(&"HIGHEST".to_string()));
        assert!(task.contains(&SCHTASK_NAME.to_string()));
        let quoted_tr = quote_windows_arg(task.last().unwrap());
        assert!(quoted_tr.starts_with('"') && quoted_tr.ends_with('"'));
        assert!(quoted_tr.contains("\\\"C:\\zapret2\\winws2.exe\\\""));
    }

    #[test]
    fn sha256_matches_standard_abc_vector() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            h.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
