use crate::sha256::Sha256;
use anyhow::{Context, Result, bail};
use flate2::read::DeflateDecoder;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub const APP_NAME: &str = "Rustsound";
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const SETUP_BACKUP_NAME: &str = "rustsound.exe.setup-backup";
pub const UNINSTALL_REG_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Rustsound";
pub const LEGACY_UNINSTALL_REG_KEY: &str =
    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\RustCloud";
pub const RUN_REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const CLEANUP_HELPER_DIR: &str = "Rustsound-Cleanup";

#[derive(Debug, Clone)]
pub struct InstallReport {
    pub exe_path: PathBuf,
    pub sha256: String,
    pub warnings: Vec<String>,
}

pub fn setup_log(message: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(std::env::temp_dir().join("Rustsound-Setup.log"))
    {
        let _ = writeln!(f, "{:?}: {message}", std::time::SystemTime::now());
    }
}

fn strip_extended_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{unc}"))
    } else if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

fn normalize_path_key(path: &Path) -> String {
    let base = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let cleaned = strip_extended_prefix(&base);
    let mut text = cleaned.to_string_lossy().to_lowercase();
    while text.ends_with('\\') && text.len() > 3 {
        text.pop();
    }
    text
}

pub fn cleanup_stale_helpers() {
    let dir = std::env::temp_dir().join(CLEANUP_HELPER_DIR);
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return;
    };
    let current = std::env::current_exe().ok().map(|p| normalize_path_key(&p));
    for entry in entries.flatten() {
        let path = entry.path();
        if current.as_deref() == Some(normalize_path_key(&path).as_str()) {
            continue;
        }
        let is_helper = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| {
                let lower = n.to_ascii_lowercase();
                lower.starts_with("cleanup-") && lower.ends_with(".exe")
            });
        if is_helper {
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::remove_dir(&dir);
}

#[derive(Debug, Clone)]
pub struct InstallOptions {
    pub install_dir: PathBuf,
    pub portable: bool,
    pub desktop_shortcut: bool,
    pub start_menu_shortcut: bool,
    pub autostart: bool,
    pub initial_profile: Option<String>,
}

impl InstallOptions {
    pub fn default_standard() -> Self {
        let dir = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from(r"C:\Rustsound"))
            .join(APP_NAME);
        Self {
            install_dir: dir,
            portable: false,
            desktop_shortcut: true,
            start_menu_shortcut: true,
            autostart: false,
            initial_profile: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExistingInstall {
    pub dir: PathBuf,
    pub version: Option<String>,
    pub portable: bool,
}

pub fn detect_existing_install() -> Option<ExistingInstall> {
    // 1. Check Windows Uninstall registry keys (Rustsound, then legacy RustCloud)
    for key in [UNINSTALL_REG_KEY, LEGACY_UNINSTALL_REG_KEY] {
        if let Some(loc) = reg_query_value(key, "InstallLocation") {
            let p = PathBuf::from(loc.trim());
            if p.join("rustsound.exe").exists() || p.join("rustcloud.exe").exists() {
                let ver = reg_query_value(key, "DisplayVersion");
                let portable = p.join("portable.flag").exists();
                return Some(ExistingInstall {
                    dir: p,
                    version: ver,
                    portable,
                });
            }
        }
    }

    // 2. Fallback: check default %LOCALAPPDATA%\Rustsound
    let def = InstallOptions::default_standard().install_dir;
    if def.join("rustsound.exe").exists() || def.join("rustcloud.exe").exists() {
        let portable = def.join("portable.flag").exists();
        return Some(ExistingInstall {
            dir: def,
            version: None,
            portable,
        });
    }

    None
}

/// Preserve the existing installation's mode and its shortcuts during an in-app update.
pub fn existing_update_options(path: &Path) -> Result<InstallOptions> {
    let canonical = checked_install_dir(path)?;
    anyhow::ensure!(
        file_metadata(&canonical.join("rustsound.exe"))?.is_some_and(|m| m.is_file()),
        "Rustsound.exe не найден"
    );
    let portable = file_metadata(&canonical.join("portable.flag"))?.is_some_and(|m| m.is_file());
    let registered = [UNINSTALL_REG_KEY, LEGACY_UNINSTALL_REG_KEY]
        .into_iter()
        .any(|key| {
            reg_query_value(key, "InstallLocation")
                .and_then(|p| PathBuf::from(p).canonicalize().ok())
                .as_ref()
                == Some(&canonical)
        });
    anyhow::ensure!(
        portable || registered,
        "Не подтверждена установленная или Portable-версия. Используй обычный Setup вручную."
    );
    let existing_run = reg_query_value(RUN_REG_KEY, APP_NAME);
    let expected = format!("\"{}\" --minimized", path.join("rustsound.exe").display());
    let autostart = !portable
        && existing_run
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case(&expected));
    Ok(InstallOptions {
        install_dir: path.to_path_buf(),
        portable,
        desktop_shortcut: false,
        start_menu_shortcut: false,
        autostart,
        initial_profile: None,
    })
}

pub fn uninstall_target() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    if let Some(exe) = exe.filter(|path| {
        path.file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case("uninstall.exe"))
    }) {
        return exe.parent().map(Path::to_path_buf);
    }
    detect_existing_install().map(|install| install.dir)
}

fn reg_query_value(key: &str, value_name: &str) -> Option<String> {
    let out = hidden_cmd("reg")
        .args(["query", key, "/v", value_name])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(idx) = trimmed.find("REG_SZ") {
            let val = trimmed[idx + "REG_SZ".len()..].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

fn hidden_cmd(program: &str) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

// Installation, uninstall and recovery all modify the same per-user registry/files.
struct SetupOperationGuard(windows_sys::Win32::Foundation::HANDLE);
impl Drop for SetupOperationGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            let _ = windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}
fn lock_setup_operation() -> Result<SetupOperationGuard> {
    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = "Local\\Rustsound_SetupOperation_v1\0"
        .encode_utf16()
        .collect();
    let handle = unsafe { CreateMutexW(std::ptr::null(), 1, name.as_ptr()) };
    if handle.is_null() {
        return Err(std::io::Error::last_os_error())
            .context("Не удалось заблокировать операции Setup");
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = CloseHandle(handle);
        }
        bail!("Другая операция Rustsound Setup уже выполняется.");
    }
    Ok(SetupOperationGuard(handle))
}

fn run_with_deadline(cmd: &mut Command, name: &str) -> Result<std::process::ExitStatus> {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Не удалось запустить {name}"))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            bail!("{name}: Windows не ответила за 10 секунд");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn is_main_window(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    let mut title = [0u16; 16];
    let len = unsafe {
        windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW(
            hwnd,
            title.as_mut_ptr(),
            title.len() as i32,
        )
    };
    let title = String::from_utf16_lossy(&title[..len.max(0) as usize]);
    matches!(title.as_str(), "Rustsound" | "Rustcloud")
}

fn stop_running_rustsound(install_dir: &Path) -> Result<()> {
    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{
        CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LPARAM, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
        QueryFullProcessImageNameW, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
    };

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    let target_dir = normalize_path_key(install_dir);
    let self_pid = std::process::id();

    let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snap == INVALID_HANDLE_VALUE || snap.is_null() {
        return Err(std::io::Error::last_os_error())
            .context("[stage:stop_app] Не удалось получить список процессов Windows");
    }
    let _snap_guard = OwnedHandle(snap);

    let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
    entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;

    let mut matched: Vec<(u32, OwnedHandle)> = Vec::new();
    let mut has_entry = unsafe { Process32FirstW(snap, &mut entry) } != 0;
    while has_entry {
        let pid = entry.th32ProcessID;
        if pid != 0 && pid != self_pid {
            let nul = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let exe_name = OsString::from_wide(&entry.szExeFile[..nul])
                .to_string_lossy()
                .to_ascii_lowercase();
            if matches!(exe_name.as_str(), "rustsound.exe" | "rustcloud.exe") {
                let proc_handle = unsafe {
                    OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                        0,
                        pid,
                    )
                };
                if !proc_handle.is_null() {
                    let owned = OwnedHandle(proc_handle);
                    let mut buf = vec![0u16; 4096];
                    let mut len = buf.len() as u32;
                    let ok = unsafe {
                        QueryFullProcessImageNameW(owned.0, 0, buf.as_mut_ptr(), &mut len)
                    };
                    if ok != 0 && len > 0 {
                        let image_path = PathBuf::from(OsString::from_wide(&buf[..len as usize]));
                        if image_path
                            .parent()
                            .is_some_and(|p| normalize_path_key(p) == target_dir)
                        {
                            matched.push((pid, owned));
                        }
                    }
                }
            }
        }
        has_entry = unsafe { Process32NextW(snap, &mut entry) } != 0;
    }

    if matched.is_empty() {
        return Ok(());
    }

    setup_log(&format!(
        "[stage:stop_app] Found {} running Rustsound process(es) in {}",
        matched.len(),
        install_dir.display()
    ));

    let pid_set: HashSet<u32> = matched.iter().map(|(pid, _)| *pid).collect();

    unsafe extern "system" fn close_matching_windows(
        hwnd: windows_sys::Win32::Foundation::HWND,
        lparam: LPARAM,
    ) -> i32 {
        let pids = unsafe { &*(lparam as *const HashSet<u32>) };
        let mut wnd_pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, &mut wnd_pid);
        }
        // Only the main window may get WM_CLOSE. The process also owns hidden helper windows of
        // the event loop; closing those leaves the app running but unable to exit.
        if pids.contains(&wnd_pid) && is_main_window(hwnd) {
            unsafe {
                let _ = PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        1
    }

    unsafe {
        let _ = EnumWindows(
            Some(close_matching_windows),
            &pid_set as *const HashSet<u32> as LPARAM,
        );
    }

    // The app first saves its queue and position, which can take a few seconds on a busy disk.
    let deadline = Instant::now() + Duration::from_secs(10);
    for (pid, handle) in &matched {
        let remaining = deadline
            .saturating_duration_since(Instant::now())
            .as_millis()
            .min(u32::MAX as u128) as u32;
        let wait_res = unsafe { WaitForSingleObject(handle.0, remaining) };
        if wait_res != WAIT_OBJECT_0 {
            setup_log(&format!(
                "[stage:stop_app] Process PID {pid} did not exit within timeout"
            ));
            bail!("Закрой Rustsound в выбранной папке и повтори операцию.");
        }
    }
    Ok(())
}

/// Replaces an installed executable without relying on Unix rename-overwrite semantics.
/// On Windows, std::fs::rename fails when the destination already exists.
fn replace_file_with_backup(source: &Path, destination: &Path) -> Result<Option<PathBuf>> {
    let backup = destination.with_file_name(SETUP_BACKUP_NAME);
    if let Some(metadata) = file_metadata(&backup)? {
        anyhow::ensure!(metadata.is_file(), "Путь резервной копии занят специальным файлом.");
        // The last update may have failed to start. Keep its known-good
        // backup and atomically replace only the unconfirmed executable.
        move_replacing_file(source, destination)?;
        return Ok(Some(backup));
    }
    if !destination.exists() {
        return std::fs::rename(source, destination)
            .map(|()| None)
            .with_context(|| format!("Не удалось установить {}", destination.display()));
    }

    let mut backup_error = None;
    for attempt in 0..5 {
        match std::fs::rename(destination, &backup) {
            Ok(()) => {
                backup_error = None;
                break;
            }
            Err(error) => {
                backup_error = Some(error);
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
            }
        }
    }
    if let Some(error) = backup_error {
        return Err(error).with_context(|| {
            format!(
                "Не удалось освободить существующий файл {}",
                destination.display()
            )
        });
    }

    if let Err(replace_error) = std::fs::rename(source, destination) {
        return match std::fs::rename(&backup, destination) {
            Ok(()) => Err(replace_error)
                .with_context(|| "Не удалось заменить rustsound.exe; старая версия восстановлена"),
            Err(restore_error) => Err(anyhow::anyhow!(
                "Не удалось установить новую версию ({replace_error}) и восстановить старую ({restore_error}). Резервная копия: {}",
                backup.display()
            )),
        };
    }

    Ok(Some(backup))
}

pub fn restore_setup_backup(install_dir: &Path) -> Result<()> {
    let _operation = lock_setup_operation()?;
    let dir = checked_install_dir(install_dir)?;
    let backup = dir.join(SETUP_BACKUP_NAME);
    anyhow::ensure!(
        file_metadata(&backup)?.is_some_and(|meta| meta.is_file()),
        "Резервная копия Rustsound не найдена."
    );
    stop_running_rustsound(&dir)?;
    replace_with_backup(&backup, &dir.join("rustsound.exe"))
}

fn replace_with_backup(backup: &Path, destination: &Path) -> Result<()> {
    move_replacing_file(backup, destination).with_context(|| {
        format!("Не удалось восстановить Rustsound. Резервная копия: {}", backup.display())
    })
}

fn move_replacing_file(source: &Path, destination: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let src: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let dst: Vec<u16> = destination.as_os_str().encode_wide().chain([0]).collect();
    if unsafe {
        MoveFileExW(
            src.as_ptr(),
            dst.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error())
            .with_context(|| format!("Не удалось заменить {}", destination.display()));
    }
    Ok(())
}

pub fn run_install(
    opts: &InstallOptions,
    payload_compressed: &[u8],
    expected_sha256: &str,
    expected_raw_size: u64,
    mut on_progress: impl FnMut(f32, &str),
) -> Result<InstallReport> {
    let _operation = lock_setup_operation()?;
    setup_log(&format!(
        "[stage:prepare] target={} portable={} desktop_lnk={} start_menu_lnk={} autostart={}",
        opts.install_dir.display(),
        opts.portable,
        opts.desktop_shortcut,
        opts.start_menu_shortcut,
        opts.autostart
    ));
    if payload_compressed.is_empty() || expected_sha256.is_empty() {
        bail!(
            "[stage:prepare] В сборке установщика отсутствует встроенный rustsound.exe. Сначала соберите rc-app, а затем пересоберите установщик."
        );
    }
    on_progress(0.12, "Подготовка папки установки...");
    validate_install_path(&opts.install_dir)?;
    std::fs::create_dir_all(&opts.install_dir)
        .with_context(|| format!("[stage:prepare] Не удалось создать папку {}", opts.install_dir.display()))?;
    let install_dir = checked_install_dir(&opts.install_dir)?;

    let target_exe = opts.install_dir.join("rustsound.exe");
    for name in [
        "rustsound.exe",
        "rustcloud.exe",
        "uninstall.exe",
        "portable.flag",
        SETUP_BACKUP_NAME,
    ] {
        anyhow::ensure!(
            file_metadata(&install_dir.join(name))?.is_none_or(|entry| entry.is_file()),
            "[stage:prepare] Путь {} занят папкой или специальным файлом",
            name
        );
    }
    let tmp_exe = opts
        .install_dir
        .join(format!(".rustsound-{}.tmp", std::process::id()));
    struct RemoveOnDrop(PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    on_progress(0.18, "Распаковка rustsound.exe и проверка SHA-256...");
    setup_log("[stage:extract] Decompressing embedded rustsound.exe");
    let mut decoder = DeflateDecoder::new(payload_compressed);
    let mut out_file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_exe)
        .with_context(|| format!("[stage:extract] Не удалось создать {}", tmp_exe.display()))?;
    let _remove_temp = RemoveOnDrop(tmp_exe.clone());
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut written: u64 = 0;

    loop {
        let n = decoder
            .read(&mut buf)
            .context("[stage:extract] Ошибка распаковки payload")?;
        if n == 0 {
            break;
        }
        if written + n as u64 > expected_raw_size {
            bail!("[stage:extract] Распакованный файл превышает ожидаемый размер");
        }
        out_file
            .write_all(&buf[..n])
            .context("[stage:extract] Ошибка записи временного файла")?;
        hasher.update(&buf[..n]);
        written += n as u64;
        if expected_raw_size > 0 {
            let frac = (written as f32 / expected_raw_size as f32).clamp(0.0, 1.0);
            on_progress(
                0.18 + frac * 0.56,
                "Распаковка rustsound.exe и проверка SHA-256...",
            );
        }
    }
    out_file
        .sync_all()
        .context("[stage:extract] Не удалось сохранить распакованный файл")?;
    drop(out_file);

    let actual_sha = hasher.finalize_hex();
    if actual_sha != expected_sha256 || written != expected_raw_size {
        let _ = std::fs::remove_file(&tmp_exe);
        bail!(
            "[stage:extract] Ошибка целостности SHA-256!\nОжидалось: {expected_sha256}\nПолучено: {actual_sha}"
        );
    }

    // Replace safely on Windows: rename cannot overwrite an existing destination.
    on_progress(0.76, "Замена приложения в выбранной папке…");
    setup_log("[stage:write_exe] Installing verified rustsound.exe");
    if target_exe.exists() || opts.install_dir.join("rustcloud.exe").exists() {
        stop_running_rustsound(&install_dir)?;
    }
    let flag = opts.install_dir.join("portable.flag");
    let previous_flag = if file_metadata(&flag)?.is_some() {
        Some(std::fs::read(&flag)?)
    } else {
        None
    };
    let uninst_exe = opts.install_dir.join("uninstall.exe");
    let had_uninstaller = file_metadata(&uninst_exe)?.is_some();
    let had_uninstall_reg = reg_query_value(UNINSTALL_REG_KEY, "InstallLocation").is_some();

    let backup = replace_file_with_backup(&tmp_exe, &target_exe)
        .context("[stage:write_exe] Не удалось заменить rustsound.exe (возможно, файл занят)")?;

    let mut wrote_uninstaller = false;
    let mut wrote_uninstall_reg = false;
    let configured = (|| {
        if opts.portable {
            on_progress(0.82, "Настройка Portable-режима...");
            setup_log("[stage:portable] Writing portable.flag");
            std::fs::write(opts.install_dir.join("portable.flag"), "portable\n")
                .context("[stage:portable] Не удалось включить Portable-режим")?;
        } else {
            if let Err(error) = std::fs::remove_file(opts.install_dir.join("portable.flag"))
                && error.kind() != std::io::ErrorKind::NotFound
            {
                return Err(error).context("[stage:portable] Не удалось выключить Portable-режим");
            }
            on_progress(
                0.80,
                "Копирование деинсталлятора и регистрация в Windows...",
            );
            setup_log("[stage:uninstall_reg] Copying uninstaller and registering uninstall entry");
            let self_exe =
                std::env::current_exe().context("[stage:uninstall_reg] Не удалось найти установщик")?;
            if normalize_path_key(&self_exe) != normalize_path_key(&uninst_exe) {
                std::fs::copy(&self_exe, &uninst_exe).context(
                    "[stage:uninstall_reg] Не удалось записать деинсталлятор в выбранную папку",
                )?;
                wrote_uninstaller = true;
            }
            let _ = run_with_deadline(
                hidden_cmd("reg").args(["delete", LEGACY_UNINSTALL_REG_KEY, "/f"]),
                "Удаление старой записи установщика",
            );
            register_uninstall_entry(&opts.install_dir, &target_exe, &uninst_exe, written)
                .context("[stage:uninstall_reg] Не удалось зарегистрировать удаление в Windows")?;
            wrote_uninstall_reg = true;
        }

        if opts.autostart && !opts.portable {
            on_progress(0.86, "Добавление в автозапуск Windows...");
            setup_log("[stage:autostart] Adding HKCU Run entry");
            let cmd = format!("\"{}\" --minimized", target_exe.display());
            reg_add(RUN_REG_KEY, APP_NAME, "REG_SZ", &cmd)
                .context("[stage:autostart] Не удалось настроить автозапуск")?;
        } else {
            let value = format!("\"{}\" --minimized", target_exe.display());
            if reg_query_value(RUN_REG_KEY, APP_NAME)
                .as_deref()
                .is_some_and(|existing| existing.eq_ignore_ascii_case(&value))
            {
                reg_delete(RUN_REG_KEY, Some(APP_NAME))?;
            }
        }

        Ok::<_, anyhow::Error>(())
    })();
    if let Err(error) = configured {
        setup_log(&format!("[stage:rollback] Rolling back after error: {error:#}"));
        let exe_result = match backup.as_deref() {
            Some(backup) => replace_with_backup(backup, &target_exe),
            None => remove_owned_file(&target_exe),
        };
        let flag_result = match previous_flag {
            Some(bytes) => std::fs::write(&flag, bytes).map_err(anyhow::Error::from),
            None => remove_owned_file(&flag),
        };
        if wrote_uninstaller && !had_uninstaller {
            let _ = remove_owned_file(&uninst_exe);
        }
        if wrote_uninstall_reg && !had_uninstall_reg {
            let _ = reg_delete(UNINSTALL_REG_KEY, None);
        }
        exe_result?;
        flag_result?;
        return Err(error).context(
            "[stage:rollback] Файлы программы восстановлены. Подробности в %TEMP%\\Rustsound-Setup.log.",
        );
    }

    // Core installation & uninstall registration succeeded and are consistent.
    // Shortcut failures are reported cleanly as warnings without breaking the installation.
    let mut warnings = Vec::new();
    if opts.desktop_shortcut {
        on_progress(0.90, "Создание ярлыка на Рабочем столе...");
        setup_log("[stage:shortcut_desktop] Creating desktop shortcut via Shell COM");
        if let Some(desk) = dirs::desktop_dir() {
            if let Err(err) =
                create_shortcut(&desk.join("Rustsound.lnk"), &target_exe, &opts.install_dir)
            {
                let msg = format!("Ярлык на Рабочем столе не создан: {err:#}");
                setup_log(&format!("[stage:shortcut_desktop] WARN: {msg}"));
                warnings.push(msg);
            }
        } else {
            let msg = "Папка Рабочего стола не определена; ярлык пропущен.".to_string();
            setup_log(&format!("[stage:shortcut_desktop] WARN: {msg}"));
            warnings.push(msg);
        }
    }

    if opts.start_menu_shortcut && !opts.portable {
        on_progress(0.95, "Создание ярлыка в меню Пуск...");
        setup_log("[stage:shortcut_start_menu] Creating Start Menu shortcut via Shell COM");
        if let Some(roaming) = dirs::config_dir() {
            let sm_dir = roaming
                .join(r"Microsoft\Windows\Start Menu\Programs")
                .join(APP_NAME);
            let res = std::fs::create_dir_all(&sm_dir)
                .context("Не удалось создать папку ярлыка в меню Пуск")
                .and_then(|()| {
                    create_shortcut(
                        &sm_dir.join("Rustsound.lnk"),
                        &target_exe,
                        &opts.install_dir,
                    )
                });
            if let Err(err) = res {
                let msg = format!("Ярлык в меню Пуск не создан: {err:#}");
                setup_log(&format!("[stage:shortcut_start_menu] WARN: {msg}"));
                warnings.push(msg);
            }
        } else {
            let msg = "Папка меню Пуск не определена; ярлык пропущен.".to_string();
            setup_log(&format!("[stage:shortcut_start_menu] WARN: {msg}"));
            warnings.push(msg);
        }
    }

    let _ = remove_owned_file(&opts.install_dir.join("rustcloud.exe"));
    let _ = remove_owned_file(&opts.install_dir.join("first_profile.txt"));
    if let Some(ref prof) = opts.initial_profile {
        let clean = prof.trim().to_ascii_lowercase();
        if matches!(clean.as_str(), "classic" | "lite" | "ultra-lite") {
            let pf = opts.install_dir.join("first_profile.txt");
            if let Err(err) = std::fs::write(&pf, format!("{clean}\n")) {
                let msg = format!("Профиль первого запуска не сохранён: {err}");
                setup_log(&format!("[stage:profile] WARN: {msg}"));
                warnings.push(msg);
            } else {
                setup_log(&format!("[stage:profile] Saved first_profile.txt={clean}"));
            }
        }
    }
    setup_log(&format!(
        "[stage:complete] Installed {} (warnings={})",
        target_exe.display(),
        warnings.len()
    ));
    on_progress(1.0, "Установка завершена!");
    Ok(InstallReport {
        exe_path: target_exe,
        sha256: actual_sha,
        warnings,
    })
}

fn validate_install_path(path: &Path) -> Result<()> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        bail!("Выбери отдельную папку Rustsound с полным путём.");
    }
    for ancestor in path.ancestors() {
        if let Some(meta) = file_metadata(ancestor)?
            && !meta.is_dir()
        {
            bail!("Часть пути установки не является папкой.");
        }
    }
    Ok(())
}

fn checked_install_dir(path: &Path) -> Result<PathBuf> {
    validate_install_path(path)?;
    let dir = path
        .canonicalize()
        .context("Не удалось проверить папку установки")?;
    let protected = [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
        "USERPROFILE",
        "APPDATA",
        "LOCALAPPDATA",
    ];
    for name in protected {
        if let Some(root) =
            std::env::var_os(name).and_then(|path| PathBuf::from(path).canonicalize().ok())
        {
            let actual = dir.to_string_lossy().to_lowercase();
            let system = root.to_string_lossy().to_lowercase();
            if actual == system
                || (name == "SystemRoot" && actual.starts_with(&format!("{system}\\")))
            {
                bail!("Нельзя использовать системную папку для установки или удаления.");
            }
        }
    }
    Ok(dir)
}

fn file_metadata(path: &Path) -> Result<Option<std::fs::Metadata>> {
    use std::os::windows::fs::MetadataExt;
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_attributes() & 0x400 != 0 => {
            bail!(
                "Точка повторной обработки Windows в пути {}",
                path.display()
            );
        }
        Ok(meta) => Ok(Some(meta)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("Не удалось проверить {}", path.display())),
    }
}

fn remove_owned_file(path: &Path) -> Result<()> {
    if let Some(meta) = file_metadata(path)? {
        anyhow::ensure!(meta.is_file(), "Ожидался файл {}", path.display());
        std::fs::remove_file(path)
            .with_context(|| format!("Не удалось удалить {}", path.display()))?;
    }
    Ok(())
}

fn check_owned_tree(path: &Path) -> Result<()> {
    if file_metadata(path)?.is_some_and(|meta| meta.is_dir()) {
        for item in std::fs::read_dir(path)? {
            check_owned_tree(&item?.path())?;
        }
    }
    Ok(())
}

fn remove_owned_data(path: &Path) -> Result<()> {
    if file_metadata(path)?.is_none() {
        return Ok(());
    }
    let has_database = file_metadata(&path.join("rustsound.db"))?.is_some_and(|m| m.is_file())
        || file_metadata(&path.join("rustcloud.db"))?.is_some_and(|m| m.is_file());
    anyhow::ensure!(
        has_database,
        "Не найдена база Rustsound в {}. Папка сохранена.",
        path.display()
    );
    check_owned_tree(path)?;
    std::fs::remove_dir_all(path).with_context(|| format!("Не удалось удалить {}", path.display()))
}

fn remove_program_files(install_dir: &Path, remove_user_data: bool) -> Result<()> {
    if remove_user_data
        && file_metadata(&install_dir.join("portable.flag"))?.is_some_and(|m| m.is_file())
    {
        remove_owned_data(&install_dir.join("data"))?;
        remove_owned_file(&install_dir.join("portable.flag"))?;
    }
    for name in [
        "rustsound.exe",
        "rustcloud.exe",
        "first_profile.txt",
        SETUP_BACKUP_NAME,
    ] {
        remove_owned_file(&install_dir.join(name))?;
    }
    Ok(())
}

pub fn run_uninstall(
    install_dir: &Path,
    remove_user_data: bool,
    mut on_progress: impl FnMut(f32, &str),
) -> Result<()> {
    let _operation = lock_setup_operation()?;
    let install_dir = checked_install_dir(install_dir)?;
    let registered_here = [UNINSTALL_REG_KEY, LEGACY_UNINSTALL_REG_KEY]
        .into_iter()
        .filter(|key| {
            reg_query_value(key, "InstallLocation")
                .and_then(|path| PathBuf::from(path).canonicalize().ok())
                .is_some_and(|path| path == install_dir)
        })
        .collect::<Vec<_>>();
    let self_exe = std::env::current_exe()?.canonicalize()?;
    let uninstaller = install_dir.join("uninstall.exe");
    let owned_binary =
        ["rustsound.exe", "rustcloud.exe"]
            .into_iter()
            .try_fold(false, |found, name| {
                Ok::<_, anyhow::Error>(
                    file_metadata(&install_dir.join(name))?.is_some_and(|m| m.is_file()) || found,
                )
            })?;
    anyhow::ensure!(
        !registered_here.is_empty()
            || (owned_binary
                && (self_exe == uninstaller
                    || file_metadata(&install_dir.join("portable.flag"))?
                        .is_some_and(|m| m.is_file()))),
        "Выбранная папка не подтверждена как установка Rustsound"
    );
    on_progress(0.15, "Закрытие Rustsound...");
    stop_running_rustsound(&install_dir)?;

    on_progress(0.35, "Удаление файлов Rustsound...");
    let portable = file_metadata(&install_dir.join("portable.flag"))?.is_some();
    if remove_user_data
        && !portable
        && !registered_here.is_empty()
        && let Some(roaming) = dirs::config_dir()
    {
        for name in ["Rustsound", "RustCloud"] {
            let path = roaming.join(name);
            if path.exists() {
                validate_install_path(&path)?;
                remove_owned_data(&path)?;
            }
        }
    }
    remove_program_files(&install_dir, remove_user_data)?;
    if self_exe != uninstaller && !registered_here.is_empty() {
        remove_owned_file(&uninstaller)?;
    }
    on_progress(0.75, "Удаление ярлыков и автозапуска...");
    if let Some(value) = reg_query_value(RUN_REG_KEY, APP_NAME)
        && let Some(target) = value
            .trim()
            .strip_prefix('"')
            .and_then(|s| s.split_once('"'))
            .map(|(target, _)| target)
        && Path::new(target)
            .parent()
            .and_then(|path| path.canonicalize().ok())
            .as_ref()
            == Some(&install_dir)
    {
        reg_delete(RUN_REG_KEY, Some(APP_NAME))?;
    }
    let desktop = dirs::desktop_dir().map(|dir| dir.join("Rustsound.lnk"));
    let start_menu = dirs::config_dir()
        .map(|dir| dir.join(r"Microsoft\Windows\Start Menu\Programs\Rustsound\Rustsound.lnk"));
    for link in [desktop, start_menu].into_iter().flatten() {
        remove_shortcut_for_install(&link, &install_dir)?;
    }
    for key in registered_here {
        reg_delete(key, None)?;
    }
    if self_exe == uninstaller {
        schedule_uninstaller_cleanup(&uninstaller)?;
    }

    on_progress(1.0, "Rustsound удалён.");
    Ok(())
}

fn compute_file_sha256(path: &Path) -> Result<String> {
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path)
        .with_context(|| format!("Не удалось открыть {}", path.display()))?;
    let mut chunk = [0u8; 65536];
    loop {
        let n = file.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        hasher.update(&chunk[..n]);
    }
    Ok(hasher.finalize_hex())
}

fn schedule_uninstaller_cleanup(uninstaller: &Path) -> Result<()> {
    let expected_hash = compute_file_sha256(uninstaller)
        .context("[stage:self_cleanup] Не удалось проверить деинсталлятор")?;
    let helper_dir = std::env::temp_dir().join(CLEANUP_HELPER_DIR);
    std::fs::create_dir_all(&helper_dir)
        .context("[stage:self_cleanup] Не удалось создать временную папку помощника")?;
    let pid = std::process::id();
    let helper_exe = helper_dir.join(format!("cleanup-{pid}.exe"));
    std::fs::copy(uninstaller, &helper_exe)
        .context("[stage:self_cleanup] Не удалось подготовить нативный помощник удаления")?;
    hidden_cmd(&helper_exe.to_string_lossy())
        .args([
            "--cleanup-uninstaller".to_string(),
            format!("--pid={pid}"),
            format!("--target={}", uninstaller.display()),
            format!("--sha256={expected_hash}"),
        ])
        .spawn()
        .context("[stage:self_cleanup] Не удалось запустить нативный помощник удаления")?;
    setup_log(&format!(
        "[stage:self_cleanup] Spawned native helper {} for {}",
        helper_exe.display(),
        uninstaller.display()
    ));
    Ok(())
}

pub fn run_uninstaller_cleanup_helper(
    parent_pid: u32,
    target: &Path,
    expected_hash: &str,
) -> Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    if parent_pid != 0 {
        let handle = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, parent_pid) };
        if !handle.is_null() {
            unsafe {
                let _ = WaitForSingleObject(handle, 15_000);
                let _ = CloseHandle(handle);
            }
        }
    }

    let is_uninstall_exe = target
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("uninstall.exe"));
    anyhow::ensure!(
        is_uninstall_exe,
        "[stage:self_cleanup] Неожиданное имя файла для удаления"
    );
    let parent = target
        .parent()
        .ok_or_else(|| anyhow::anyhow!("[stage:self_cleanup] Отсутствует родительская папка"))?;
    let _checked_parent = checked_install_dir(parent)?;
    let Some(meta) = file_metadata(target)? else {
        setup_log("[stage:self_cleanup] Target already removed");
        return Ok(());
    };
    anyhow::ensure!(
        meta.is_file(),
        "[stage:self_cleanup] Цель не является обычным файлом"
    );
    let actual_hash = compute_file_sha256(target)?;
    anyhow::ensure!(
        actual_hash.eq_ignore_ascii_case(expected_hash),
        "[stage:self_cleanup] Контрольная сумма деинсталлятора изменилась; удаление отменено"
    );

    let mut last_err = None;
    for _ in 0..20 {
        match std::fs::remove_file(target) {
            Ok(()) => {
                last_err = None;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                last_err = None;
                break;
            }
            Err(e) => {
                last_err = Some(e);
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
        }
    }
    if let Some(err) = last_err {
        return Err(err).context("[stage:self_cleanup] Не удалось удалить uninstall.exe");
    }
    // Remove parent dir only if completely empty (never deletes user files).
    let _ = std::fs::remove_dir(parent);
    setup_log(&format!(
        "[stage:self_cleanup] Removed {}",
        target.display()
    ));
    Ok(())
}

fn reg_delete(key: &str, value: Option<&str>) -> Result<()> {
    let mut command = hidden_cmd("reg");
    command.args(["delete", key, "/f"]);
    if let Some(value) = value {
        command.args(["/v", value]);
    }
    anyhow::ensure!(
        run_with_deadline(&mut command, "Удаление записи реестра")?.success(),
        "Не удалось удалить запись реестра Rustsound"
    );
    Ok(())
}

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn init() -> Result<Self> {
        use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx,
        };
        let hr = unsafe {
            CoInitializeEx(
                None,
                COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
            )
        };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(anyhow::anyhow!(
                "CoInitializeEx failed (HRESULT 0x{:08x})",
                hr.0 as u32
            ))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe {
                windows::Win32::System::Com::CoUninitialize();
            }
        }
    }
}

fn to_wide_null(s: &std::ffi::OsStr) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.encode_wide().chain(std::iter::once(0)).collect()
}

pub(crate) fn read_shortcut_target(lnk_path: &Path) -> Result<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, SLGP_UNCPRIORITY, ShellLink};
    use windows::core::{Interface, PCWSTR};

    let _com = ComGuard::init().context("Инициализация Shell COM")?;
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .context("Не удалось создать CLSID_ShellLink")?;
    let persist: IPersistFile = link
        .cast()
        .context("Не удалось получить IPersistFile для ярлыка")?;
    let lnk_w = to_wide_null(strip_extended_prefix(lnk_path).as_os_str());
    unsafe {
        persist
            .Load(PCWSTR(lnk_w.as_ptr()), STGM_READ)
            .context("Не удалось загрузить файл ярлыка (.lnk)")?;
    }

    // Never call IShellLinkW::Resolve (no UI, no network search).
    let mut buf = vec![0u16; 4096];
    let mut find_data = WIN32_FIND_DATAW::default();
    unsafe {
        link.GetPath(&mut buf, &mut find_data, SLGP_RAWPATH.0 as u32)
            .context("Не удалось прочитать цель ярлыка")?;
    }
    let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if nul == 0 {
        unsafe {
            link.GetPath(&mut buf, &mut find_data, SLGP_UNCPRIORITY.0 as u32)
                .context("Не удалось прочитать цель ярлыка")?;
        }
    }
    let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(PathBuf::from(OsString::from_wide(&buf[..nul])))
}

fn remove_shortcut_for_install(link: &Path, install_dir: &Path) -> Result<()> {
    if file_metadata(link)?.is_none() {
        return Ok(());
    }
    let target = read_shortcut_target(link).context("Не удалось проверить ярлык Rustsound")?;
    if target
        .parent()
        .is_some_and(|parent| normalize_path_key(parent) == normalize_path_key(install_dir))
    {
        remove_owned_file(link)?;
        if let Some(parent) = link.parent()
            && parent
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case(APP_NAME))
        {
            let _ = std::fs::remove_dir(parent);
        }
    }
    Ok(())
}

fn register_uninstall_entry(
    install_dir: &Path,
    target_exe: &Path,
    uninst_exe: &Path,
    size_bytes: u64,
) -> Result<()> {
    let size_kb = (size_bytes / 1024).max(1).to_string();
    let uninst_cmd = format!("\"{}\" --uninstall", uninst_exe.display());
    reg_add(UNINSTALL_REG_KEY, "DisplayName", "REG_SZ", APP_NAME)?;
    reg_add(UNINSTALL_REG_KEY, "DisplayVersion", "REG_SZ", APP_VERSION)?;
    reg_add(UNINSTALL_REG_KEY, "Publisher", "REG_SZ", "RustSound")?;
    reg_add(
        UNINSTALL_REG_KEY,
        "InstallLocation",
        "REG_SZ",
        &install_dir.display().to_string(),
    )?;
    reg_add(
        UNINSTALL_REG_KEY,
        "DisplayIcon",
        "REG_SZ",
        &target_exe.display().to_string(),
    )?;
    reg_add(UNINSTALL_REG_KEY, "UninstallString", "REG_SZ", &uninst_cmd)?;
    reg_add(UNINSTALL_REG_KEY, "EstimatedSize", "REG_DWORD", &size_kb)?;
    reg_add(UNINSTALL_REG_KEY, "NoModify", "REG_DWORD", "1")?;
    reg_add(UNINSTALL_REG_KEY, "NoRepair", "REG_DWORD", "1")?;
    Ok(())
}

fn reg_add(key: &str, name: &str, reg_type: &str, val: &str) -> Result<()> {
    let status = run_with_deadline(
        hidden_cmd("reg").args(["add", key, "/v", name, "/t", reg_type, "/d", val, "/f"]),
        "Запись в реестр Windows",
    )?;
    if !status.success() {
        bail!("reg add failed for {name}");
    }
    Ok(())
}

pub(crate) fn create_shortcut(lnk_path: &Path, target_exe: &Path, work_dir: &Path) -> Result<()> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{Interface, PCWSTR};

    let _com = ComGuard::init().context("Инициализация Shell COM")?;
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .context("Не удалось создать CLSID_ShellLink")?;

    let clean_target = strip_extended_prefix(target_exe);
    let clean_work = strip_extended_prefix(work_dir);
    let clean_lnk = strip_extended_prefix(lnk_path);

    let target_w = to_wide_null(clean_target.as_os_str());
    let work_w = to_wide_null(clean_work.as_os_str());
    let desc_w: Vec<u16> = "Rustsound — Native SoundCloud Client\0"
        .encode_utf16()
        .collect();
    let lnk_w = to_wide_null(clean_lnk.as_os_str());

    unsafe {
        link.SetPath(PCWSTR(target_w.as_ptr()))
            .context("IShellLinkW::SetPath")?;
        link.SetWorkingDirectory(PCWSTR(work_w.as_ptr()))
            .context("IShellLinkW::SetWorkingDirectory")?;
        link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)
            .context("IShellLinkW::SetIconLocation")?;
        link.SetDescription(PCWSTR(desc_w.as_ptr()))
            .context("IShellLinkW::SetDescription")?;
    }

    let persist: IPersistFile = link
        .cast()
        .context("Не удалось получить IPersistFile для ярлыка")?;
    unsafe {
        persist
            .Save(PCWSTR(lnk_w.as_ptr()), true)
            .with_context(|| format!("IPersistFile::Save ({})", clean_lnk.display()))?;
    }
    Ok(())
}

pub fn launch_installed_app(exe_path: &Path) {
    let mut cmd = Command::new(exe_path);
    if let Some(dir) = exe_path.parent() {
        cmd.current_dir(dir);
    }
    let _ = cmd.spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_update_can_restore_the_previous_executable() {
        let tick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rustsound-update-fixture-{}-{tick}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        let dest = dir.join("rustsound.exe");
        let staged = dir.join("staged.exe");
        std::fs::write(&dest, b"old version").unwrap();
        std::fs::write(&staged, b"new version").unwrap();
        let backup = replace_file_with_backup(&staged, &dest).unwrap().unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"new version");
        assert_eq!(std::fs::read(&backup).unwrap(), b"old version");
        replace_with_backup(&backup, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"old version");
        assert!(!backup.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cleanup_preserves_unrelated_and_portable_files() {
        let tick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rustsound-setup-fixture-{}-{tick}",
            std::process::id()
        ));
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir(dir.join("data")).unwrap();
        std::fs::write(dir.join("data/rustsound.db"), b"fixture data").unwrap();
        std::fs::write(dir.join("portable.flag"), b"portable").unwrap();
        std::fs::write(dir.join("rustsound.exe"), b"fixture binary").unwrap();
        std::fs::write(dir.join("user.txt"), b"user file").unwrap();
        remove_program_files(&dir, false).unwrap();
        assert!(!dir.join("rustsound.exe").exists());
        assert_eq!(
            std::fs::read(dir.join("data/rustsound.db")).unwrap(),
            b"fixture data"
        );
        assert!(dir.join("portable.flag").exists());
        assert!(dir.join("user.txt").exists());
        remove_program_files(&dir, true).unwrap();
        assert!(!dir.join("data").exists());
        assert!(dir.join("user.txt").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn shell_com_shortcuts_handle_spaces_cyrillic_and_owner_check() {
        let tick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "Rustsound Тест Ярлыки {}-{tick}",
            std::process::id()
        ));
        let install_a = root.join("Установка А (пробелы и кириллица)");
        let install_b = root.join("Другая Папка Б");
        let lnk_dir = root.join("Ярлыки Рабочий Стол");
        std::fs::create_dir_all(&install_a).unwrap();
        std::fs::create_dir_all(&install_b).unwrap();
        std::fs::create_dir_all(&lnk_dir).unwrap();

        let exe_a = install_a.join("rustsound.exe");
        let exe_b = install_b.join("rustsound.exe");
        std::fs::write(&exe_a, b"MZ-a").unwrap();
        std::fs::write(&exe_b, b"MZ-b").unwrap();

        let lnk_a = lnk_dir.join("Rustsound.lnk");
        let lnk_b = lnk_dir.join("Other.lnk");
        create_shortcut(&lnk_a, &exe_a, &install_a).unwrap();
        create_shortcut(&lnk_b, &exe_b, &install_b).unwrap();

        let target_a = read_shortcut_target(&lnk_a).unwrap();
        assert_eq!(normalize_path_key(&target_a), normalize_path_key(&exe_a));

        // Removing for install_a must NOT delete lnk_b pointing to install_b.
        remove_shortcut_for_install(&lnk_b, &install_a).unwrap();
        assert!(lnk_b.exists(), "unrelated shortcut must be preserved");

        // Even after exe_a is already deleted (as happens during uninstall), lnk_a still matches install_a.
        std::fs::remove_file(&exe_a).unwrap();
        remove_shortcut_for_install(&lnk_a, &install_a).unwrap();
        assert!(!lnk_a.exists(), "owned shortcut must be deleted");

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn isolated_portable_install_reinstall_rollback_and_uninstall() {
        use flate2::Compression;
        use flate2::write::DeflateEncoder;

        let tick = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "Rustsound Изолированный Тест {}-{tick}",
            std::process::id()
        ));

        let payload_v1 = b"rustsound-v1-fixture-payload";
        let mut h1 = Sha256::new();
        h1.update(payload_v1);
        let sha1 = h1.finalize_hex();
        let mut enc1 = DeflateEncoder::new(Vec::new(), Compression::fast());
        enc1.write_all(payload_v1).unwrap();
        let comp1 = enc1.finish().unwrap();

        let opts = InstallOptions {
            install_dir: dir.clone(),
            portable: true,
            desktop_shortcut: false,
            start_menu_shortcut: false,
            autostart: false,
            initial_profile: Some("ultra-lite".to_string()),
        };
        let rep1 = run_install(&opts, &comp1, &sha1, payload_v1.len() as u64, |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&rep1.exe_path).unwrap(), payload_v1);
        assert!(dir.join("portable.flag").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("first_profile.txt")).unwrap().trim(),
            "ultra-lite"
        );
        assert!(rep1.warnings.is_empty());

        // Reinstall/update with v2 creates backup of v1
        let payload_v2 = b"rustsound-v2-updated-payload";
        let mut h2 = Sha256::new();
        h2.update(payload_v2);
        let sha2 = h2.finalize_hex();
        let mut enc2 = DeflateEncoder::new(Vec::new(), Compression::fast());
        enc2.write_all(payload_v2).unwrap();
        let comp2 = enc2.finish().unwrap();

        let opts_invalid = InstallOptions {
            initial_profile: Some("bogus".to_string()),
            ..opts.clone()
        };
        let rep2 = run_install(&opts_invalid, &comp2, &sha2, payload_v2.len() as u64, |_, _| {}).unwrap();
        assert!(!dir.join("first_profile.txt").exists());
        assert_eq!(std::fs::read(&rep2.exe_path).unwrap(), payload_v2);
        assert_eq!(std::fs::read(dir.join(SETUP_BACKUP_NAME)).unwrap(), payload_v1);

        // A new installer can replace v2 before a successful launch, while
        // keeping v1 available for recovery.
        let payload_v3 = b"rustsound-v3-retry-payload";
        let mut h3 = Sha256::new();
        h3.update(payload_v3);
        let mut enc3 = DeflateEncoder::new(Vec::new(), Compression::fast());
        enc3.write_all(payload_v3).unwrap();
        let comp3 = enc3.finish().unwrap();
        let rep3 = run_install(
            &opts, &comp3, &h3.finalize_hex(), payload_v3.len() as u64, |_, _| {},
        ).unwrap();
        assert_eq!(std::fs::read(&rep3.exe_path).unwrap(), payload_v3);
        assert_eq!(std::fs::read(dir.join(SETUP_BACKUP_NAME)).unwrap(), payload_v1);

        // Restore previous executable via restore_setup_backup
        restore_setup_backup(&dir).unwrap();
        assert_eq!(std::fs::read(&rep2.exe_path).unwrap(), payload_v1);
        assert!(!dir.join(SETUP_BACKUP_NAME).exists());

        // Create user file & portable data, uninstall keeping user data
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("data/rustsound.db"), b"db").unwrap();
        std::fs::write(dir.join("notes.txt"), b"keep").unwrap();
        run_uninstall(&dir, false, |_, _| {}).unwrap();
        assert!(!dir.join("rustsound.exe").exists());
        assert!(dir.join("data/rustsound.db").exists());
        assert!(dir.join("notes.txt").exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
