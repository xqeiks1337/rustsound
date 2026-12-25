//! Signed GitHub release updates. The release repository and trust key are build-time
//! constants; a database setting or an unsigned server response cannot change them.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use rc_net::NetClient;
use ring::{
    digest,
    rand::{SecureRandom, SystemRandom},
    signature,
};
use serde::{Deserialize, Serialize};
use std::{
    io::Read,
    path::{Path, PathBuf},
};

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
const REPO: &str = match option_env!("RUSTSOUND_RELEASE_REPO") {
    Some(s) => s,
    None => "",
};
const KEY: &str = match option_env!("RUSTSOUND_UPDATE_PUBLIC_KEY") {
    Some(s) => s,
    None => "",
};
const MAX_MANIFEST: usize = 64 * 1024;
const MAX_SETUP: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdateConfig {
    #[serde(default = "default_true")]
    pub auto_check: bool,
}
fn default_true() -> bool {
    true
}
impl Default for UpdateConfig {
    fn default() -> Self {
        Self { auto_check: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManifestPayload {
    pub format: u32,
    pub version: String,
    pub target: String,
    pub download_url: String,
    pub sha256: String,
    pub size: u64,
    pub changelog: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignedEnvelope {
    pub payload: String,
    pub signature: String,
}

// Only the signature verifier can construct this value.
#[derive(Debug, Clone)]
pub struct UpdateManifest(ManifestPayload);
impl UpdateManifest {
    pub fn version(&self) -> &str {
        &self.0.version
    }
    pub fn changelog(&self) -> &[String] {
        &self.0.changelog
    }
}

pub fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let valid = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.len() <= 100
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    matches!((parts.next(), parts.next(), parts.next()), (Some(a), Some(b), None) if valid(a) && valid(b))
}
fn trusted_key() -> Result<Vec<u8>> {
    ensure!(
        valid_repo(REPO),
        "Репозиторий обновлений не настроен в сборке"
    );
    let key = STANDARD
        .decode(KEY)
        .context("Некорректный публичный ключ обновлений")?;
    ensure!(key.len() == 32, "Публичный ключ обновлений не настроен");
    Ok(key)
}
pub fn current_target() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "windows-x86_64"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "linux-x86_64"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "linux-aarch64"
    } else {
        ""
    }
}

pub fn current_update_target() -> &'static str {
    #[cfg(target_os = "linux")]
    {
        if matches!(detect_linux_install_kind(), LinuxInstallKind::PortableTar(_)) {
            return if cfg!(target_arch = "aarch64") {
                "linux-aarch64-tar"
            } else {
                "linux-x86_64-tar"
            };
        }
    }
    current_target()
}

/// How Rustsound was installed on Linux (determines whether atomic self-update is allowed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinuxInstallKind {
    AppImage(PathBuf),
    PortableTar(PathBuf),
    Deb,
    Pacman,
    Rpm,
    SystemOther,
}

/// What the UI should do when a newer signed release is found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateApplyResult {
    /// Installer launched or binary atomically replaced; app should restart/exit.
    SelfUpdated,
    /// Package-manager installation: notify user with changelog and command.
    ExternalPackageManager {
        manager: &'static str,
        command: String,
        release_url: String,
    },
}

#[cfg(target_os = "linux")]
pub fn detect_linux_install_kind() -> LinuxInstallKind {
    let exe = std::env::current_exe().ok();
    let appimage_env = std::env::var_os("APPIMAGE").map(PathBuf::from);
    detect_linux_install_kind_for(exe.as_deref(), appimage_env.as_deref())
}

#[cfg(any(target_os = "linux", test))]
fn is_system_managed_path(p: &Path) -> bool {
    p.starts_with("/usr") || p.starts_with("/opt") || p.starts_with("/var") || p.starts_with("/nix")
}

#[cfg(any(target_os = "linux", test))]
fn detect_linux_install_kind_for(exe: Option<&Path>, appimage_env: Option<&Path>) -> LinuxInstallKind {
    if let Some(ai) = appimage_env
        && ai.is_absolute()
        && ai.is_file()
        && !is_system_managed_path(ai)
    {
        return LinuxInstallKind::AppImage(ai.to_path_buf());
    }
    if let Some(exe_path) = exe {
        if !is_system_managed_path(exe_path) {
            return LinuxInstallKind::PortableTar(exe_path.to_path_buf());
        }
        // Check explicit package markers written by packaging scripts first.
        if Path::new("/usr/share/rustsound/.pkg-deb").exists() {
            return LinuxInstallKind::Deb;
        }
        if Path::new("/usr/share/rustsound/.pkg-pacman").exists() {
            return LinuxInstallKind::Pacman;
        }
        if Path::new("/usr/share/rustsound/.pkg-rpm").exists() {
            return LinuxInstallKind::Rpm;
        }
        // Fallback: ask native package manager (best effort, never fails).
        #[cfg(target_os = "linux")]
        {
            if std::process::Command::new("dpkg")
                .args(["-S", &exe_path.to_string_lossy()])
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return LinuxInstallKind::Deb;
            }
            if std::process::Command::new("pacman")
                .args(["-Qo", &exe_path.to_string_lossy()])
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return LinuxInstallKind::Pacman;
            }
            if std::process::Command::new("rpm")
                .args(["-qf", &exe_path.to_string_lossy()])
                .output()
                .is_ok_and(|o| o.status.success())
            {
                return LinuxInstallKind::Rpm;
            }
        }
    }
    LinuxInstallKind::SystemOther
}

pub fn updates_configured() -> bool {
    trusted_key().is_ok() && !current_target().is_empty()
}
pub fn release_manifest_url() -> String {
    if updates_configured() {
        let target = current_update_target();
        if target == "windows-x86_64" {
            format!("https://github.com/{REPO}/releases/latest/download/latest.json")
        } else {
            format!("https://github.com/{REPO}/releases/latest/download/latest-{target}.json")
        }
    } else {
        String::new()
    }
}
fn parse_version(s: &str) -> Result<semver::Version> {
    Ok(semver::Version::parse(s.strip_prefix('v').unwrap_or(s))?)
}
pub fn is_newer_version(current: &str, remote: &str) -> bool {
    match (parse_version(current), parse_version(remote)) {
        (Ok(c), Ok(r)) => r.cmp_precedence(&c).is_gt(),
        _ => false,
    }
}
pub fn asset_url(repo: &str, version: &str) -> Result<String> {
    asset_url_for_target(repo, version, "windows-x86_64")
}
pub fn asset_url_for_target(repo: &str, version: &str, target: &str) -> Result<String> {
    ensure!(valid_repo(repo), "Неверный GitHub owner/repo");
    let v = semver::Version::parse(version)?;
    ensure!(
        v.build.is_empty(),
        "Build metadata is not supported in release tags"
    );
    let asset = match target {
        "windows-x86_64" => "Rustsound-Setup.exe".to_string(),
        "linux-x86_64" => format!("rustsound-{version}-x86_64.AppImage"),
        "linux-aarch64" => format!("rustsound-{version}-aarch64.AppImage"),
        "linux-x86_64-tar" => format!("rustsound-{version}-x86_64.tar.gz"),
        "linux-aarch64-tar" => format!("rustsound-{version}-aarch64.tar.gz"),
        _ => bail!("Неподдерживаемая платформа обновлений: {target}"),
    };
    Ok(format!(
        "https://github.com/{repo}/releases/download/v{version}/{asset}"
    ))
}
#[cfg(test)]
fn verify_envelope(raw: &[u8], repo: &str, key: &[u8]) -> Result<UpdateManifest> {
    verify_envelope_for_target(raw, repo, key, "windows-x86_64")
}
fn verify_envelope_for_target(
    raw: &[u8],
    repo: &str,
    key: &[u8],
    expected_target: &str,
) -> Result<UpdateManifest> {
    ensure!(raw.len() <= MAX_MANIFEST, "Манифест слишком большой");
    let env: SignedEnvelope = serde_json::from_slice(raw)?;
    let payload = STANDARD.decode(env.payload)?;
    let sig = STANDARD.decode(env.signature)?;
    signature::UnparsedPublicKey::new(&signature::ED25519, key)
        .verify(&payload, &sig)
        .map_err(|_| anyhow::anyhow!("Подпись обновления недействительна"))?;
    let manifest: ManifestPayload = serde_json::from_slice(&payload)?;
    ensure!(
        manifest.format == 1 && manifest.target == expected_target,
        "Несовместимый формат обновления"
    );
    ensure!(
        manifest.size > 0 && manifest.size <= MAX_SETUP,
        "Недопустимый размер обновления"
    );
    ensure!(
        manifest.sha256.len() == 64 && manifest.sha256.bytes().all(|b| b.is_ascii_hexdigit()),
        "Неверный SHA-256"
    );
    ensure!(
        manifest.download_url == asset_url_for_target(repo, &manifest.version, expected_target)?,
        "Недоверенный адрес установщика"
    );
    ensure!(
        manifest.changelog.len() <= 50 && manifest.changelog.iter().all(|s| s.len() <= 2048),
        "Слишком длинное описание обновления"
    );
    Ok(UpdateManifest(manifest))
}

pub async fn check_for_update(net: &NetClient) -> Result<Option<UpdateManifest>> {
    ensure!(
        updates_configured(),
        "Обновления не настроены в этой сборке"
    );
    let key = trusted_key()?;
    let resp = net
        .get_bytes(&release_manifest_url(), &[])
        .await
        .map_err(|_| anyhow::anyhow!("Не удалось подключиться к GitHub"))?;
    if !resp.status.is_success() {
        bail!(
            "GitHub HTTP {} (проверь наличие стабильного релиза)",
            resp.status
        );
    }
    let manifest = verify_envelope_for_target(&resp.body, REPO, &key, current_update_target())?;
    // latest is the stable channel; never automatically suggest a prerelease.
    let version = parse_version(manifest.version())?;
    ensure!(
        version.pre.is_empty(),
        "Предварительный релиз не входит в стабильный канал"
    );
    Ok(is_newer_version(CURRENT_VERSION, manifest.version()).then_some(manifest))
}

pub fn file_hash(mut file: &std::fs::File) -> Result<String> {
    let mut ctx = digest::Context::new(&digest::SHA256);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        ctx.update(&buf[..n]);
    }
    Ok(hex(ctx.finish().as_ref()))
}
fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("")
}

#[cfg(target_os = "windows")]
struct TempUpdate {
    dir: PathBuf,
    keep: bool,
}
#[cfg(target_os = "windows")]
impl Drop for TempUpdate {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(self.dir.join("Rustsound-Setup.exe"));
            let _ = std::fs::remove_dir(&self.dir);
        }
    }
}

/// Download and validate before launching the interactive installer. No unsigned
/// bytes may be executed. Setup asks for final consent, then waits for app exit.
#[cfg(target_os = "windows")]
pub async fn download_and_launch_update(
    net: &NetClient,
    update: UpdateManifest,
    on_progress: impl FnMut(u64, u64) + Send,
) -> Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    ensure!(updates_configured(), "Обновления отключены");
    ensure!(
        is_newer_version(CURRENT_VERSION, update.version()),
        "Обновление устарело"
    );
    let exe = std::env::current_exe()?;
    ensure!(
        exe.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("rustsound.exe")),
        "Неизвестный исполняемый файл"
    );
    let install_dir = exe
        .parent()
        .context("Папка приложения не найдена")?
        .to_path_buf();
    let mut nonce = [0u8; 16];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| anyhow::anyhow!("Не удалось получить случайные данные"))?;
    let dir = std::env::temp_dir().join(format!("Rustsound-Update-{}", hex(&nonce)));
    std::fs::create_dir(&dir)?;
    let mut temp = TempUpdate { dir, keep: false };
    let dest = temp.dir.join("Rustsound-Setup.exe");
    let payload = update.0;
    net.download_to_file(&payload.download_url, &dest, on_progress)
        .await
        .map_err(|_| anyhow::anyhow!("Скачивание установщика не завершено"))?;
    tokio::task::spawn_blocking(move || -> Result<()> {
        // Deny writes/deletes while verifying and starting the exact file.
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(1)
            .open(&dest)?;
        ensure!(
            file.metadata()?.len() == payload.size,
            "Размер установщика не совпадает"
        );
        ensure!(
            file_hash(&file)?.eq_ignore_ascii_case(&payload.sha256),
            "SHA-256 установщика не совпадает"
        );
        let dir_arg = format!("--dir={}", install_dir.display());
        std::process::Command::new(&dest)
            .arg("--update-existing")
            .arg(dir_arg)
            .spawn()
            .context("Не удалось запустить проверенный Setup")?;
        drop(file);
        temp.keep = true; // Windows locks the running Setup; TEMP may be cleaned later.
        drop(temp);
        Ok(())
    })
    .await??;
    Ok(())
}

#[cfg(target_os = "linux")]
pub async fn download_and_launch_update(
    net: &NetClient,
    update: UpdateManifest,
    on_progress: impl FnMut(u64, u64) + Send,
) -> Result<()> {
    match download_and_apply_linux_update(net, update, on_progress).await? {
        UpdateApplyResult::SelfUpdated => Ok(()),
        UpdateApplyResult::ExternalPackageManager { command, .. } => {
            bail!("Обновите Rustsound через пакетный менеджер:\n{command}")
        }
    }
}

#[cfg(any(target_os = "linux", test))]
fn read_exact_or_eof(r: &mut impl Read, buf: &mut [u8]) -> Result<bool> {
    let mut read = 0usize;
    while read < buf.len() {
        let n = r.read(&mut buf[read..])?;
        if n == 0 {
            if read == 0 {
                return Ok(false);
            }
            bail!("Неожиданный конец tar-архива");
        }
        read += n;
    }
    Ok(true)
}

#[cfg(any(target_os = "linux", test))]
fn parse_tar_octal(field: &[u8]) -> Result<u64> {
    let trimmed = field
        .split(|&b| b == 0)
        .next()
        .unwrap_or(&[])
        .trim_ascii();
    if trimmed.is_empty() {
        return Ok(0);
    }
    let s = std::str::from_utf8(trimmed).context("Некорректное числовое поле tar-заголовка")?;
    u64::from_str_radix(s, 8).context("Некорректное восьмеричное поле tar-заголовка")
}

#[cfg(any(target_os = "linux", test))]
fn verify_tar_checksum(hdr: &[u8; 512]) -> bool {
    let Ok(expected) = parse_tar_octal(&hdr[148..156]) else {
        return false;
    };
    let mut sum: u64 = 0;
    for (i, &b) in hdr.iter().enumerate() {
        if (148..156).contains(&i) {
            sum += b' ' as u64;
        } else {
            sum += b as u64;
        }
    }
    sum == expected
}

#[cfg(any(target_os = "linux", test))]
fn cstr_field(bytes: &[u8]) -> Result<String> {
    let slice = bytes.split(|&b| b == 0).next().unwrap_or(&[]);
    Ok(std::str::from_utf8(slice)
        .context("Не-UTF-8 имя файла в tar-архиве")?
        .to_string())
}

#[cfg(any(target_os = "linux", test))]
fn validate_tar_entry_path(raw: &str, is_dir: bool) -> Result<Vec<String>> {
    ensure!(
        !raw.is_empty() && raw.len() <= 4096,
        "Недопустимая длина пути в tar-архиве"
    );
    ensure!(
        !raw.contains('\0') && !raw.contains('\\'),
        "Недопустимый символ в пути tar-архива"
    );
    ensure!(!raw.starts_with('/'), "Абсолютный путь в tar-архиве запрещён");
    // Reject Windows drive-style prefixes (`C:...`).
    let bytes = raw.as_bytes();
    ensure!(
        !(bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'),
        "Недопустимый префикс пути в tar-архиве"
    );

    let trimmed = if is_dir {
        raw.trim_end_matches('/')
    } else {
        raw
    };
    if trimmed.is_empty() || trimmed == "." {
        ensure!(is_dir, "Пустой путь файла в tar-архиве");
        return Ok(Vec::new());
    }
    let mut parts = Vec::new();
    for (idx, comp) in trimmed.split('/').enumerate() {
        if idx == 0 && comp == "." {
            continue;
        }
        ensure!(
            !comp.is_empty() && comp != "." && comp != "..",
            "Обход каталогов или пустой сегмент в tar-архиве"
        );
        parts.push(comp.to_string());
    }
    Ok(parts)
}

#[cfg(any(target_os = "linux", test))]
fn skip_tar_bytes(r: &mut impl Read, mut count: u64) -> Result<()> {
    let mut buf = [0u8; 8192];
    while count > 0 {
        let to_read = buf.len().min(count as usize);
        let n = r.read(&mut buf[..to_read])?;
        ensure!(n > 0, "Неожиданный конец данных в tar-архиве");
        count -= n as u64;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", test))]
fn parse_pax_records(data: &[u8]) -> Result<(Option<String>, Option<u64>)> {
    let mut path_override = None;
    let mut size_override = None;
    let mut rest = data;
    while !rest.is_empty() {
        let sp = rest
            .iter()
            .position(|&b| b == b' ')
            .context("Некорректная запись PAX")?;
        let len_str = std::str::from_utf8(&rest[..sp]).context("Некорректная длина записи PAX")?;
        let rec_len: usize = len_str.parse().context("Некорректная длина записи PAX")?;
        ensure!(
            rec_len > sp + 1 && rec_len <= rest.len(),
            "Выход за границы записи PAX"
        );
        let record = &rest[sp + 1..rec_len];
        let body = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(eq) = body.iter().position(|&b| b == b'=') {
            let key = &body[..eq];
            let val = &body[eq + 1..];
            if key == b"path" {
                let p = std::str::from_utf8(val).context("Не-UTF-8 PAX path")?;
                ensure!(p.len() <= 4096, "Слишком длинный PAX path");
                path_override = Some(p.to_string());
            } else if key == b"size" {
                let s = std::str::from_utf8(val).context("Не-UTF-8 PAX size")?;
                let parsed: u64 = s.parse().context("Некорректный PAX size")?;
                size_override = Some(parsed);
            }
        }
        rest = &rest[rec_len..];
    }
    Ok((path_override, size_override))
}

/// Safely extracts the single `rustsound` executable from a verified `.tar.gz` archive.
/// Rejects path traversal, absolute paths, symlinks, hardlinks, devices/FIFOs, missing or
/// duplicate `rustsound` binaries, mixed top-level roots, oversized streams, and non-ELF payloads.
#[cfg(any(target_os = "linux", test))]
fn extract_single_binary_from_tar_gz(
    archive_path: &Path,
    dest_bin: &Path,
    max_binary_bytes: u64,
    require_elf: bool,
) -> Result<()> {
    use std::io::Write;

    const MAX_OTHER_FILE_BYTES: u64 = 64 * 1024 * 1024;
    const MAX_ARCHIVE_UNCOMPRESSED: u64 = MAX_SETUP + 64 * 1024 * 1024;
    const MAX_META_BYTES: u64 = 64 * 1024;

    let archive = std::fs::File::open(archive_path)?;
    let gz = flate2::read::GzDecoder::new(archive);
    let mut reader = gz.take(MAX_ARCHIVE_UNCOMPRESSED + 1);

    let mut pending_long_name: Option<String> = None;
    let mut pending_pax_path: Option<String> = None;
    let mut pending_pax_size: Option<u64> = None;
    let mut top_dir: Option<Option<String>> = None; // None = undecided, Some(None) = flat, Some(Some(dir)) = single root dir
    let mut found_binary = false;

    let mut hdr = [0u8; 512];
    loop {
        if !read_exact_or_eof(&mut reader, &mut hdr)? {
            break;
        }
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        ensure!(verify_tar_checksum(&hdr), "Неверная контрольная сумма tar-заголовка");

        let header_size = parse_tar_octal(&hdr[124..136])?;
        let typeflag = hdr[156];
        let pad = (512 - (header_size % 512)) % 512;

        if typeflag == b'L' {
            ensure!(
                header_size > 0 && header_size <= 4096 + 1,
                "Слишком длинное GNU-имя в tar-архиве"
            );
            let mut buf = vec![0u8; header_size as usize];
            ensure!(read_exact_or_eof(&mut reader, &mut buf)?, "Неожиданный конец GNU longname");
            skip_tar_bytes(&mut reader, pad)?;
            let name = std::str::from_utf8(buf.split(|&b| b == 0).next().unwrap_or(&[]))
                .context("Не-UTF-8 GNU longname")?;
            pending_long_name = Some(name.to_string());
            continue;
        }
        if typeflag == b'x' || typeflag == b'g' {
            ensure!(header_size <= MAX_META_BYTES, "Слишком большой PAX-заголовок");
            let mut buf = vec![0u8; header_size as usize];
            if header_size > 0 {
                ensure!(read_exact_or_eof(&mut reader, &mut buf)?, "Неожиданный конец PAX-заголовка");
            }
            skip_tar_bytes(&mut reader, pad)?;
            if typeflag == b'x' {
                let (p, s) = parse_pax_records(&buf)?;
                if p.is_some() {
                    pending_pax_path = p;
                }
                if s.is_some() {
                    pending_pax_size = s;
                }
            }
            continue;
        }

        let size = pending_pax_size.take().unwrap_or(header_size);
        let size_pad = (512 - (size % 512)) % 512;
        let name = if let Some(p) = pending_pax_path.take() {
            pending_long_name = None;
            p
        } else if let Some(l) = pending_long_name.take() {
            l
        } else {
            let base = cstr_field(&hdr[0..100])?;
            let is_ustar = &hdr[257..262] == b"ustar";
            let prefix = if is_ustar {
                cstr_field(&hdr[345..500])?
            } else {
                String::new()
            };
            if prefix.is_empty() {
                base
            } else {
                format!("{prefix}/{base}")
            }
        };

        ensure!(
            !matches!(typeflag, b'1' | b'2' | b'3' | b'4' | b'6'),
            "Архив обновления содержит небезопасную ссылку или спецфайл"
        );
        ensure!(
            matches!(typeflag, 0 | b'0' | b'5'),
            "Архив обновления содержит неподдерживаемый тип записи ({typeflag})"
        );

        let is_dir = typeflag == b'5';
        let comps = validate_tar_entry_path(&name, is_dir)?;
        if is_dir {
            ensure!(size == 0, "Каталог в tar-архиве имеет ненулевой размер");
            if let Some(first) = comps.first() {
                match &top_dir {
                    None => top_dir = Some(Some(first.clone())),
                    Some(Some(expected)) => {
                        ensure!(expected == first, "Неоднозначная корневая папка в tar-архиве");
                    }
                    Some(None) => bail!("Смешаны плоские файлы и подкаталоги в tar-архиве"),
                }
            }
            continue;
        }

        ensure!(!comps.is_empty(), "Файл без имени в tar-архиве");
        let is_binary_entry = match comps.as_slice() {
            [file] => {
                match &top_dir {
                    None => top_dir = Some(None),
                    Some(None) => {}
                    Some(Some(_)) => bail!("Смешаны плоские файлы и подкаталоги в tar-архиве"),
                }
                file == "rustsound"
            }
            [dir, rest @ ..] => {
                match &top_dir {
                    None => top_dir = Some(Some(dir.clone())),
                    Some(Some(expected)) => {
                        ensure!(expected == dir, "Неоднозначная корневая папка в tar-архиве");
                    }
                    Some(None) => bail!("Смешаны плоские файлы и подкаталоги в tar-архиве"),
                }
                rest.len() == 1 && rest[0] == "rustsound"
            }
            [] => false,
        };

        if is_binary_entry {
            ensure!(!found_binary, "Архив содержит несколько бинарников rustsound");
            ensure!(
                size > 0 && size <= max_binary_bytes,
                "Недопустимый размер бинарника rustsound в архиве"
            );
            let mut out = {
                let mut opts = std::fs::OpenOptions::new();
                opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                opts.open(dest_bin)?
            };
            let mut remaining = size;
            let mut first_four = [0u8; 4];
            let mut got_four = 0usize;
            let mut buf = [0u8; 64 * 1024];
            while remaining > 0 {
                let to_read = buf.len().min(remaining as usize);
                let n = reader.read(&mut buf[..to_read])?;
                ensure!(n > 0, "Неожиданный конец бинарника в tar-архиве");
                if got_four < 4 {
                    let take_n = (4 - got_four).min(n);
                    first_four[got_four..got_four + take_n].copy_from_slice(&buf[..take_n]);
                    got_four += take_n;
                }
                out.write_all(&buf[..n])?;
                remaining -= n as u64;
            }
            if require_elf {
                ensure!(
                    got_four == 4 && &first_four == b"\x7fELF",
                    "Извлечённый файл rustsound не является ELF-бинарником"
                );
            }
            out.sync_all()?;
            found_binary = true;
        } else {
            ensure!(
                size <= MAX_OTHER_FILE_BYTES,
                "Слишком большой вспомогательный файл в tar-архиве"
            );
            skip_tar_bytes(&mut reader, size)?;
        }
        skip_tar_bytes(&mut reader, size_pad)?;
    }

    ensure!(
        reader.limit() > 0,
        "Распакованный tar.gz превышает допустимый лимит"
    );
    ensure!(
        found_binary,
        "В архиве обновления не найден исполняемый файл rustsound"
    );
    Ok(())
}

#[cfg(target_os = "linux")]
fn backup_and_atomic_replace(target_path: &Path, staged_bin: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;

    std::fs::set_permissions(staged_bin, std::fs::Permissions::from_mode(0o755))?;
    let backup = match target_path.file_name() {
        Some(name) => {
            let mut backup_name = name.to_os_string();
            backup_name.push(".old");
            target_path.with_file_name(backup_name)
        }
        None => target_path.with_extension("old"),
    };
    let _ = std::fs::remove_file(&backup);
    if std::fs::hard_link(target_path, &backup).is_err() {
        let _ = std::fs::copy(target_path, &backup);
    }
    if let Err(err) = std::fs::rename(staged_bin, target_path) {
        let _ = std::fs::remove_file(staged_bin);
        return Err(err).context("Не удалось атомарно заменить бинарник");
    }
    Ok(())
}

/// Applies a verified signed update on Linux:
/// - `AppImage` / `PortableTar`: downloads to a sibling temp file, verifies SHA-256 & size,
///   marks `0755`, backs up `.old`, and atomically renames into place (for `PortableTar`,
///   extracts only the validated single `rustsound` ELF binary from `.tar.gz`).
/// - `Deb` / `Pacman` / `Rpm`: returns the package-manager command instead of touching `/usr`.
#[cfg(target_os = "linux")]
pub async fn download_and_apply_linux_update(
    net: &NetClient,
    update: UpdateManifest,
    on_progress: impl FnMut(u64, u64) + Send,
) -> Result<UpdateApplyResult> {
    ensure!(updates_configured(), "Обновления отключены");
    ensure!(
        is_newer_version(CURRENT_VERSION, update.version()),
        "Обновление устарело"
    );
    let kind = detect_linux_install_kind();
    let release_url = format!("https://github.com/{REPO}/releases/tag/v{}", update.version());
    match kind {
        LinuxInstallKind::Deb => {
            return Ok(UpdateApplyResult::ExternalPackageManager {
                manager: "apt / dpkg",
                command: "sudo apt update && sudo apt install --only-upgrade rustsound".into(),
                release_url,
            });
        }
        LinuxInstallKind::Pacman => {
            return Ok(UpdateApplyResult::ExternalPackageManager {
                manager: "pacman / AUR",
                command: "paru -Syu rustsound-bin  # или yay -Syu rustsound-bin".into(),
                release_url,
            });
        }
        LinuxInstallKind::Rpm => {
            return Ok(UpdateApplyResult::ExternalPackageManager {
                manager: "dnf / rpm",
                command: "sudo dnf upgrade rustsound".into(),
                release_url,
            });
        }
        LinuxInstallKind::SystemOther => {
            return Ok(UpdateApplyResult::ExternalPackageManager {
                manager: "package manager",
                command: format!("Откройте страницу релиза: {release_url}"),
                release_url,
            });
        }
        LinuxInstallKind::PortableTar(target_path) => {
            ensure!(
                !is_system_managed_path(&target_path),
                "Отказ перезаписывать системный путь {}",
                target_path.display()
            );
            let expected_target = if cfg!(target_arch = "aarch64") {
                "linux-aarch64-tar"
            } else {
                "linux-x86_64-tar"
            };
            ensure!(
                update.0.target == expected_target,
                "Манифест обновления не предназначен для PortableTar ({expected_target})"
            );
            let parent = target_path
                .parent()
                .context("Каталог rustsound не найден")?
                .to_path_buf();
            let mut nonce = [0u8; 16];
            SystemRandom::new()
                .fill(&mut nonce)
                .map_err(|_| anyhow::anyhow!("Не удалось получить случайные данные"))?;
            let nonce_hex = hex(&nonce);
            let tmp_archive = parent.join(format!(".rustsound-update-{nonce_hex}.tar.gz.tmp"));
            let tmp_bin = parent.join(format!(".rustsound-update-{nonce_hex}.bin.tmp"));
            let payload = update.0;
            if let Err(err) = net
                .download_to_file(&payload.download_url, &tmp_archive, on_progress)
                .await
            {
                let _ = std::fs::remove_file(&tmp_archive);
                return Err(err).context("Скачивание tar.gz не завершено");
            }
            let target_clone = target_path.clone();
            let apply_res = tokio::task::spawn_blocking(move || -> Result<()> {
                let res = (|| -> Result<()> {
                    let file = std::fs::File::open(&tmp_archive)?;
                    ensure!(
                        file.metadata()?.len() == payload.size,
                        "Размер архива tar.gz не совпадает"
                    );
                    ensure!(
                        file_hash(&file)?.eq_ignore_ascii_case(&payload.sha256),
                        "SHA-256 архива tar.gz не совпадает"
                    );
                    drop(file);
                    extract_single_binary_from_tar_gz(&tmp_archive, &tmp_bin, MAX_SETUP, true)?;
                    let _ = std::fs::remove_file(&tmp_archive);
                    backup_and_atomic_replace(&target_clone, &tmp_bin)?;
                    Ok(())
                })();
                if res.is_err() {
                    let _ = std::fs::remove_file(&tmp_archive);
                    let _ = std::fs::remove_file(&tmp_bin);
                }
                res
            })
            .await;
            match apply_res {
                Ok(Ok(())) => {
                    let _ = std::process::Command::new(&target_path)
                        .arg("--post-update")
                        .spawn();
                    Ok(UpdateApplyResult::SelfUpdated)
                }
                Ok(Err(e)) => Err(e),
                Err(e) => Err(e.into()),
            }
        }
        LinuxInstallKind::AppImage(target_path) => {
            ensure!(
                !is_system_managed_path(&target_path),
                "Отказ перезаписывать системный путь {}",
                target_path.display()
            );
            let expected_target = current_target();
            ensure!(
                update.0.target == expected_target,
                "Манифест обновления не предназначен для AppImage ({expected_target})"
            );
            let parent = target_path
                .parent()
                .context("Каталог AppImage не найден")?
                .to_path_buf();
            let mut nonce = [0u8; 16];
            SystemRandom::new()
                .fill(&mut nonce)
                .map_err(|_| anyhow::anyhow!("Не удалось получить случайные данные"))?;
            let tmp_dest = parent.join(format!(".rustsound-update-{}.tmp", hex(&nonce)));
            let payload = update.0;
            if let Err(err) = net
                .download_to_file(&payload.download_url, &tmp_dest, on_progress)
                .await
            {
                let _ = std::fs::remove_file(&tmp_dest);
                return Err(err).context("Скачивание AppImage не завершено");
            }
            let target_clone = target_path.clone();
            let verify_res = tokio::task::spawn_blocking(move || -> Result<()> {
                let res = (|| -> Result<()> {
                    let file = std::fs::File::open(&tmp_dest)?;
                    ensure!(
                        file.metadata()?.len() == payload.size,
                        "Размер AppImage не совпадает"
                    );
                    ensure!(
                        file_hash(&file)?.eq_ignore_ascii_case(&payload.sha256),
                        "SHA-256 AppImage не совпадает"
                    );
                    drop(file);
                    backup_and_atomic_replace(&target_clone, &tmp_dest)?;
                    Ok(())
                })();
                if res.is_err() {
                    let _ = std::fs::remove_file(&tmp_dest);
                }
                res
            })
            .await;
            match verify_res {
                Ok(Ok(())) => {
                    let mut cmd = std::process::Command::new(&target_path);
                    cmd.arg("--post-update")
                        .env_remove("APPDIR")
                        .env_remove("OWD")
                        .env_remove("LD_LIBRARY_PATH");
                    let _ = cmd.spawn();
                    Ok(UpdateApplyResult::SelfUpdated)
                }
                Ok(Err(e)) => Err(e),
                Err(e) => Err(e.into()),
            }
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub async fn download_and_launch_update(
    _: &NetClient,
    _: UpdateManifest,
    _: impl FnMut(u64, u64) + Send,
) -> Result<()> {
    bail!("Обновление не поддерживается на этой платформе")
}

/// Setup keeps a previous EXE; only a successfully rendered app marks it healthy.
/// Recovery is performed by Setup --restore-previous, never by overwriting a running EXE.
pub fn mark_startup_ok(exe_dir: &Path) {
    let backup = exe_dir.join("rustsound.exe.setup-backup");
    if let Ok(meta) = std::fs::symlink_metadata(&backup) {
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return;
            }
        }
        if meta.is_file() {
            let _ = std::fs::remove_file(backup);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    #[test]
    fn version_order() {
        assert!(is_newer_version("0.2.0-rc.1", "0.2.0"));
        assert!(!is_newer_version("0.2.0", "0.2.0-rc.2"));
        assert!(!is_newer_version("0.2.0", "9.bad.1"));
        assert!(!is_newer_version("0.2.0", "0.2.0+build"));
        assert!(is_newer_version("0.1.9", "v0.2.0"));
    }
    #[test]
    fn signed_manifest_rejects_tampering_and_wrong_repo() {
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
        let m = ManifestPayload {
            format: 1,
            version: "0.2.0".into(),
            target: "windows-x86_64".into(),
            download_url: asset_url("owner/Rustsound", "0.2.0").unwrap(),
            sha256: "a".repeat(64),
            size: 10,
            changelog: vec![],
        };
        let payload = serde_json::to_vec(&m).unwrap();
        let mut env = SignedEnvelope {
            payload: STANDARD.encode(&payload),
            signature: STANDARD.encode(pair.sign(&payload).as_ref()),
        };
        let raw = serde_json::to_vec(&env).unwrap();
        assert!(verify_envelope(&raw, "owner/Rustsound", pair.public_key().as_ref()).is_ok());
        assert!(verify_envelope(&raw, "other/Rustsound", pair.public_key().as_ref()).is_err());
        assert!(verify_envelope(&raw, "owner/Rustsound", &[0; 32]).is_err());
        let mut m = m;
        m.size += 1;
        env.payload = STANDARD.encode(serde_json::to_vec(&m).unwrap());
        assert!(
            verify_envelope(
                &serde_json::to_vec(&env).unwrap(),
                "owner/Rustsound",
                pair.public_key().as_ref()
            )
            .is_err()
        );
    }
    #[test]
    fn known_sha256_vector() {
        assert_eq!(
            hex(digest::digest(&digest::SHA256, b"abc").as_ref()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
    #[test]
    fn bad_repo_rejected() {
        for s in ["", "../a", "a/b/c", "a/b?x", "a//b", "a/b%20"] {
            assert!(!valid_repo(s));
        }
    }
    #[test]
    fn linux_targets_verify_and_classify_install_paths() {
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(doc.as_ref()).unwrap();
        for target in [
            "linux-x86_64",
            "linux-aarch64",
            "linux-x86_64-tar",
            "linux-aarch64-tar",
        ] {
            let m = ManifestPayload {
                format: 1,
                version: "1.2.4".into(),
                target: target.into(),
                download_url: asset_url_for_target("owner/Rustsound", "1.2.4", target).unwrap(),
                sha256: "b".repeat(64),
                size: 1234,
                changelog: vec!["Linux support".into()],
            };
            let payload = serde_json::to_vec(&m).unwrap();
            let env = SignedEnvelope {
                payload: STANDARD.encode(&payload),
                signature: STANDARD.encode(pair.sign(&payload).as_ref()),
            };
            let raw = serde_json::to_vec(&env).unwrap();
            assert!(
                verify_envelope_for_target(&raw, "owner/Rustsound", pair.public_key().as_ref(), target)
                    .is_ok()
            );
            assert!(
                verify_envelope_for_target(
                    &raw,
                    "owner/Rustsound",
                    pair.public_key().as_ref(),
                    "windows-x86_64"
                )
                .is_err()
            );
        }
        assert!(is_system_managed_path(Path::new("/usr/bin/rustsound")));
        assert!(is_system_managed_path(Path::new("/opt/rustsound/rustsound")));
        assert!(is_system_managed_path(Path::new("/var/lib/rustsound/rustsound")));
        assert!(is_system_managed_path(Path::new("/nix/store/abc-rustsound/bin/rustsound")));
        assert!(!is_system_managed_path(Path::new("/home/user/.local/share/rustsound/rustsound")));
        assert_eq!(
            detect_linux_install_kind_for(Some(Path::new("/home/user/.local/share/rustsound/rustsound")), None),
            LinuxInstallKind::PortableTar(PathBuf::from("/home/user/.local/share/rustsound/rustsound"))
        );
    }

    fn write_pax_record(key: &str, val: &str) -> Vec<u8> {
        let body = format!(" {key}={val}\n");
        let mut total = body.len() + 1;
        loop {
            let s = format!("{total}{body}");
            if s.len() == total {
                return s.into_bytes();
            }
            total = s.len();
        }
    }

    fn write_tar_gz_fixture(path: &Path, entries: &[(&str, u8, &[u8])]) {
        use std::io::Write;
        let file = std::fs::File::create(path).unwrap();
        let mut enc = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        for &(name, typeflag, data) in entries {
            let mut hdr = [0u8; 512];
            let nb = name.as_bytes();
            hdr[..nb.len()].copy_from_slice(nb);
            hdr[100..108].copy_from_slice(b"0000755\0");
            hdr[108..116].copy_from_slice(b"0000000\0");
            hdr[116..124].copy_from_slice(b"0000000\0");
            let size_oct = format!("{:011o}\0", data.len());
            hdr[124..136].copy_from_slice(size_oct.as_bytes());
            hdr[136..148].copy_from_slice(b"00000000000\0");
            hdr[148..156].copy_from_slice(b"        ");
            hdr[156] = typeflag;
            hdr[257..263].copy_from_slice(b"ustar\0");
            hdr[263..265].copy_from_slice(b"00");
            let sum: u64 = hdr.iter().map(|&b| b as u64).sum();
            let cksum = format!("{sum:06o}\0 ");
            hdr[148..156].copy_from_slice(cksum.as_bytes());
            enc.write_all(&hdr).unwrap();
            if !data.is_empty() {
                enc.write_all(data).unwrap();
                let pad = (512 - (data.len() % 512)) % 512;
                if pad > 0 {
                    enc.write_all(&vec![0u8; pad]).unwrap();
                }
            }
        }
        enc.write_all(&[0u8; 1024]).unwrap();
        enc.finish().unwrap();
    }

    #[test]
    fn portable_tar_extractor_accepts_valid_and_rejects_attacks() {
        let dir = std::env::temp_dir().join(format!("rustsound-tar-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let elf_payload = b"\x7fELF-mock-rustsound-binary";

        // 1. Valid archive matching build-packages.sh layout
        let good = dir.join("good.tar.gz");
        let out_good = dir.join("out_good");
        write_tar_gz_fixture(
            &good,
            &[
                ("rustsound-1.2.4-x86_64/", b'5', b""),
                ("rustsound-1.2.4-x86_64/rustsound", b'0', elf_payload),
                ("rustsound-1.2.4-x86_64/LICENSE", b'0', b"GPL"),
            ],
        );
        extract_single_binary_from_tar_gz(&good, &out_good, 1024 * 1024, true).unwrap();
        assert_eq!(std::fs::read(&out_good).unwrap(), elf_payload);

        // 2. Path traversal rejected
        let trav = dir.join("trav.tar.gz");
        let out_trav = dir.join("out_trav");
        write_tar_gz_fixture(
            &trav,
            &[
                ("rustsound-1.2.4-x86_64/../evil", b'0', elf_payload),
                ("rustsound-1.2.4-x86_64/rustsound", b'0', elf_payload),
            ],
        );
        assert!(extract_single_binary_from_tar_gz(&trav, &out_trav, 1024 * 1024, true).is_err());

        // 3. Symlink escape rejected
        let sym = dir.join("sym.tar.gz");
        let out_sym = dir.join("out_sym");
        write_tar_gz_fixture(
            &sym,
            &[
                ("rustsound-1.2.4-x86_64/link", b'2', b""),
                ("rustsound-1.2.4-x86_64/rustsound", b'0', elf_payload),
            ],
        );
        assert!(extract_single_binary_from_tar_gz(&sym, &out_sym, 1024 * 1024, true).is_err());

        // 4. Hardlink rejected
        let hlink = dir.join("hlink.tar.gz");
        let out_hlink = dir.join("out_hlink");
        write_tar_gz_fixture(&hlink, &[("rustsound-1.2.4-x86_64/h", b'1', b"")]);
        assert!(extract_single_binary_from_tar_gz(&hlink, &out_hlink, 1024 * 1024, true).is_err());

        // 5. Missing binary rejected
        let missing = dir.join("missing.tar.gz");
        let out_missing = dir.join("out_missing");
        write_tar_gz_fixture(&missing, &[("rustsound-1.2.4-x86_64/LICENSE", b'0', b"GPL")]);
        assert!(extract_single_binary_from_tar_gz(&missing, &out_missing, 1024 * 1024, true).is_err());

        // 6. Duplicate binary entries rejected
        let dup = dir.join("dup.tar.gz");
        let out_dup = dir.join("out_dup");
        write_tar_gz_fixture(
            &dup,
            &[
                ("rustsound-1.2.4-x86_64/rustsound", b'0', elf_payload),
                ("rustsound-1.2.4-x86_64/rustsound", b'0', elf_payload),
            ],
        );
        assert!(extract_single_binary_from_tar_gz(&dup, &out_dup, 1024 * 1024, true).is_err());

        // 7. Non-ELF binary rejected when require_elf = true
        let bad_elf = dir.join("bad_elf.tar.gz");
        let out_bad_elf = dir.join("out_bad_elf");
        write_tar_gz_fixture(&bad_elf, &[("rustsound", b'0', b"#!/bin/sh\necho nope\n")]);
        assert!(extract_single_binary_from_tar_gz(&bad_elf, &out_bad_elf, 1024 * 1024, true).is_err());

        // 8. Flat single valid binary accepted
        let flat = dir.join("flat.tar.gz");
        let out_flat = dir.join("out_flat");
        write_tar_gz_fixture(&flat, &[("rustsound", b'0', elf_payload)]);
        extract_single_binary_from_tar_gz(&flat, &out_flat, 1024 * 1024, true).unwrap();
        assert_eq!(std::fs::read(&out_flat).unwrap(), elf_payload);

        // 9. Mixed top-level dirs rejected
        let mixed = dir.join("mixed.tar.gz");
        let out_mixed = dir.join("out_mixed");
        write_tar_gz_fixture(
            &mixed,
            &[
                ("a/rustsound", b'0', elf_payload),
                ("b/LICENSE", b'0', b"GPL"),
            ],
        );
        assert!(extract_single_binary_from_tar_gz(&mixed, &out_mixed, 1024 * 1024, true).is_err());

        // 10. Absolute path, backslash, and drive-prefix rejected
        for (i, bad_name) in ["/usr/bin/rustsound", "pkg\\rustsound", "C:rustsound"]
            .iter()
            .enumerate()
        {
            let p = dir.join(format!("badpath_{i}.tar.gz"));
            let o = dir.join(format!("out_badpath_{i}"));
            write_tar_gz_fixture(&p, &[(bad_name, b'0', elf_payload)]);
            assert!(
                extract_single_binary_from_tar_gz(&p, &o, 1024 * 1024, true).is_err(),
                "expected reject for {bad_name}"
            );
        }

        // 11. GNU longname ('L') accepted for safe path and rejected for traversal
        let mut long_name_ok = format!("{}/rustsound\0", "a".repeat(120));
        let gnu_ok = dir.join("gnu_ok.tar.gz");
        let out_gnu_ok = dir.join("out_gnu_ok");
        write_tar_gz_fixture(
            &gnu_ok,
            &[
                ("././@LongLink", b'L', long_name_ok.as_bytes()),
                ("placeholder", b'0', elf_payload),
            ],
        );
        extract_single_binary_from_tar_gz(&gnu_ok, &out_gnu_ok, 1024 * 1024, true).unwrap();
        assert_eq!(std::fs::read(&out_gnu_ok).unwrap(), elf_payload);

        long_name_ok = format!("{}/../rustsound\0", "a".repeat(120));
        let gnu_bad = dir.join("gnu_bad.tar.gz");
        let out_gnu_bad = dir.join("out_gnu_bad");
        write_tar_gz_fixture(
            &gnu_bad,
            &[
                ("././@LongLink", b'L', long_name_ok.as_bytes()),
                ("placeholder", b'0', elf_payload),
            ],
        );
        assert!(extract_single_binary_from_tar_gz(&gnu_bad, &out_gnu_bad, 1024 * 1024, true).is_err());

        // 12. PAX ('x' + 'g') headers supported; malicious PAX path/size rejected
        let mut pax_ok_rec = write_pax_record("path", "rustsound-1.2.4-x86_64/rustsound");
        pax_ok_rec.extend(write_pax_record("size", &elf_payload.len().to_string()));
        let pax_g = write_pax_record("comment", "global-header");
        let pax_ok = dir.join("pax_ok.tar.gz");
        let out_pax_ok = dir.join("out_pax_ok");
        write_tar_gz_fixture(
            &pax_ok,
            &[
                ("pax_global", b'g', &pax_g),
                ("PaxHeaders/rustsound", b'x', &pax_ok_rec),
                ("ignored", b'0', elf_payload),
            ],
        );
        extract_single_binary_from_tar_gz(&pax_ok, &out_pax_ok, 1024 * 1024, true).unwrap();
        assert_eq!(std::fs::read(&out_pax_ok).unwrap(), elf_payload);

        let pax_trav = write_pax_record("path", "pkg/../../escape");
        let pax_bad = dir.join("pax_bad.tar.gz");
        let out_pax_bad = dir.join("out_pax_bad");
        write_tar_gz_fixture(
            &pax_bad,
            &[
                ("PaxHeaders/rustsound", b'x', &pax_trav),
                ("ignored", b'0', elf_payload),
            ],
        );
        assert!(extract_single_binary_from_tar_gz(&pax_bad, &out_pax_bad, 1024 * 1024, true).is_err());

        // 13. Oversized binary rejected against max_binary_bytes
        let over = dir.join("over.tar.gz");
        let out_over = dir.join("out_over");
        write_tar_gz_fixture(&over, &[("rustsound", b'0', elf_payload)]);
        assert!(extract_single_binary_from_tar_gz(&over, &out_over, 8, true).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
