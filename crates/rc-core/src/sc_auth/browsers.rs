//! Discovery and Job-Object lifecycle management for installed Chromium and Gecko browsers.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Chromium,
    Gecko,
}

/// Public browser entry exposed to the UI so the user can see or switch the login browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserChoice {
    pub id: String,
    pub display_name: String,
    pub engine: Engine,
    pub is_default: bool,
    pub exe: PathBuf,
}

#[cfg(target_os = "windows")]
pub(crate) use win::{Browser, BrowserProcess, BrowserState, installed_browsers};
#[cfg(target_os = "linux")]
pub(crate) use linux::{Browser, BrowserProcess, BrowserState, installed_browsers};

pub fn installed_browser_choices() -> Vec<BrowserChoice> {
    #[cfg(target_os = "windows")]
    {
        let default_exe = win::default_browser();
        win::installed_browsers()
            .into_iter()
            .map(|b| {
                let is_default = default_exe
                    .as_ref()
                    .is_some_and(|def| def.as_os_str().eq_ignore_ascii_case(&b.exe));
                let id = b.exe.to_string_lossy().to_ascii_lowercase();
                let display_name = friendly_browser_name(&b.exe, b.engine);
                BrowserChoice {
                    id,
                    display_name,
                    engine: b.engine,
                    is_default,
                    exe: b.exe,
                }
            })
            .collect()
    }
    #[cfg(target_os = "linux")]
    {
        let default_exe = linux::default_browser();
        linux::installed_browsers()
            .into_iter()
            .map(|b| {
                let is_default = default_exe
                    .as_ref()
                    .is_some_and(|def| def == &b.exe);
                let id = b.exe.to_string_lossy().into_owned();
                let display_name = friendly_browser_name(&b.exe, b.engine);
                BrowserChoice {
                    id,
                    display_name,
                    engine: b.engine,
                    is_default,
                    exe: b.exe,
                }
            })
            .collect()
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Vec::new()
    }
}

pub fn has_supported_login_browser() -> bool {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *FOUND.get_or_init(|| !installed_browsers().is_empty())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        false
    }
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn friendly_browser_name(exe: &Path, engine: Engine) -> String {
    let path_lc = exe.to_string_lossy().to_ascii_lowercase();
    if path_lc.contains("chrome") && (path_lc.contains("google") || path_lc.contains("google-chrome")) {
        "Google Chrome".into()
    } else if path_lc.contains("msedge")
        || path_lc.contains("microsoft-edge")
        || path_lc.contains("com.microsoft.edge")
    {
        "Microsoft Edge".into()
    } else if path_lc.contains("yandex") {
        "Yandex Browser".into()
    } else if path_lc.contains("opera gx") {
        "Opera GX".into()
    } else if path_lc.contains("opera") {
        "Opera".into()
    } else if path_lc.contains("brave") {
        "Brave".into()
    } else if path_lc.contains("vivaldi") {
        "Vivaldi".into()
    } else if path_lc.contains("librewolf") {
        "LibreWolf".into()
    } else if path_lc.contains("waterfox") {
        "Waterfox".into()
    } else if path_lc.contains("floorp") {
        "Floorp".into()
    } else if path_lc.contains("zen") {
        "Zen Browser".into()
    } else if path_lc.contains("firefox-esr") {
        "Mozilla Firefox ESR".into()
    } else if path_lc.contains("firefox") {
        "Mozilla Firefox".into()
    } else if path_lc.contains("chromium") {
        "Chromium".into()
    } else {
        let stem = exe
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        if stem.is_empty() {
            match engine {
                Engine::Chromium => "Chromium".into(),
                Engine::Gecko => "Firefox".into(),
            }
        } else {
            stem
        }
    }
}

/// Attempts to derive a realistic Gecko `User-Agent` from `application.ini` next to the browser binary.
pub(crate) fn detect_gecko_user_agent(exe: &Path) -> Option<String> {
    let resolved = std::fs::canonicalize(exe).unwrap_or_else(|_| exe.to_path_buf());
    let ini = resolved.parent()?.join("application.ini");
    let text = std::fs::read_to_string(ini)
        .or_else(|_| {
            // Debian/Kali/Arch wrapper scripts in /usr/bin/firefox live outside /usr/lib/firefox.
            let name = exe
                .file_name()
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?
                .to_string_lossy();
            for lib in [
                format!("/usr/lib/{name}/application.ini"),
                "/usr/lib/firefox/application.ini".to_string(),
                "/usr/lib/firefox-esr/application.ini".to_string(),
                "/usr/lib64/firefox/application.ini".to_string(),
            ] {
                if let Ok(s) = std::fs::read_to_string(lib) {
                    return Ok(s);
                }
            }
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        })
        .ok()?;
    let version = text.lines().find_map(|line| {
        let trimmed = line.trim();
        let val = trimmed.strip_prefix("Version=")?.trim();
        (!val.is_empty() && val.len() <= 32).then_some(val)
    })?;
    let major = version.split('.').next()?.parse::<u32>().ok()?;
    #[cfg(target_os = "linux")]
    {
        let arch = if cfg!(target_arch = "aarch64") {
            "aarch64"
        } else {
            "x86_64"
        };
        Some(format!(
            "Mozilla/5.0 (X11; Linux {arch}; rv:{major}.0) Gecko/20100101 Firefox/{major}.0"
        ))
    }
    #[cfg(not(target_os = "linux"))]
    {
        Some(format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:{major}.0) Gecko/20100101 Firefox/{major}.0"
        ))
    }
}

/// Derives a realistic up-to-date `User-Agent` for a locally installed browser
/// (used as fallback when a legacy saved session in SQLite has `user_agent = None`).
pub fn detect_installed_browser_ua(preferred_browser_id: Option<&str>) -> Option<String> {
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = preferred_browser_id;
        None
    }
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    {
        let mut browsers = installed_browsers();
        if browsers.is_empty() {
            return None;
        }
        if let Some(pref) = preferred_browser_id
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        {
            browsers.sort_by_key(|b| {
                b.exe.to_string_lossy().to_ascii_lowercase() != pref
            });
        }
        for browser in browsers {
            if let Some(ua) = detect_browser_ua_from_exe(&browser.exe, browser.engine) {
                return Some(ua);
            }
        }
        None
    }
}

#[cfg(target_os = "linux")]
fn detect_browser_ua_from_exe(exe: &Path, engine: Engine) -> Option<String> {
    if engine == Engine::Gecko {
        return detect_gecko_user_agent(exe);
    }
    let out = std::process::Command::new(exe)
        .arg("--version")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let major = text
        .split_whitespace()
        .find_map(|tok| tok.split('.').next()?.parse::<u32>().ok().filter(|v| (100..=250).contains(v)))?;
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    let path_lc = exe.to_string_lossy().to_ascii_lowercase();
    if path_lc.contains("edge") {
        Some(format!(
            "Mozilla/5.0 (X11; Linux {arch}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36 Edg/{major}.0.0.0"
        ))
    } else {
        Some(format!(
            "Mozilla/5.0 (X11; Linux {arch}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
        ))
    }
}

#[cfg(target_os = "windows")]
fn detect_browser_ua_from_exe(exe: &Path, engine: Engine) -> Option<String> {
    if engine == Engine::Gecko {
        return detect_gecko_user_agent(exe);
    }
    let dir = exe.parent()?;
    let path_lc = exe.to_string_lossy().to_ascii_lowercase();
    // Opera/Yandex use product version folders that don't equal the Chromium milestone.
    if path_lc.contains("opera") || path_lc.contains("yandex") {
        return None;
    }
    let mut best_major: Option<u32> = None;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let mut parts = name.split('.');
            if let (Some(maj), Some(min), Some(_build)) = (parts.next(), parts.next(), parts.next())
                && min.chars().all(|c| c.is_ascii_digit())
                && let Ok(major) = maj.parse::<u32>()
                && (100..=250).contains(&major)
            {
                best_major = Some(best_major.map_or(major, |prev| prev.max(major)));
            }
        }
    }
    let major = best_major?;
    if path_lc.contains("msedge") {
        Some(format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36 Edg/{major}.0.0.0"
        ))
    } else {
        Some(format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0 Safari/537.36"
        ))
    }
}

#[cfg(target_os = "windows")]
mod win {
    use super::Engine;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE,
    };
    use windows_sys::core::BOOL;

    const HKEY_CLASSES_ROOT: isize = -2147483648_i32 as isize;
    const HKEY_CURRENT_USER: isize = -2147483647_i32 as isize;
    const HKEY_LOCAL_MACHINE: isize = -2147483646_i32 as isize;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            key: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut std::ffi::c_void,
            data_len: *mut u32,
        ) -> i32;
        fn RegOpenKeyExW(
            key: isize,
            subkey: *const u16,
            options: u32,
            access: u32,
            result: *mut isize,
        ) -> i32;
        fn RegEnumKeyExW(
            key: isize,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write: *mut std::ffi::c_void,
        ) -> i32;
        fn RegCloseKey(key: isize) -> i32;
    }

    #[derive(Debug, Clone)]
    pub(crate) struct Browser {
        pub(crate) exe: PathBuf,
        pub(crate) engine: Engine,
    }

    impl Browser {
        pub(crate) fn from_exe(exe: PathBuf) -> Option<Self> {
            if !exe.is_absolute() || !exe.is_file() {
                return None;
            }
            let dir = exe.parent()?;
            let is_chromium = |d: &Path| d.join("icudtl.dat").is_file();
            let engine = if dir.join("xul.dll").is_file() {
                Engine::Gecko
            } else if is_chromium(dir) || version_dirs(dir).any(|d| is_chromium(&d)) {
                Engine::Chromium
            } else {
                return None;
            };
            Some(Self { exe, engine })
        }

        pub(crate) fn name(&self) -> String {
            super::friendly_browser_name(&self.exe, self.engine)
        }
    }

    fn version_dirs(dir: &Path) -> impl Iterator<Item = PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(|c: char| c.is_ascii_digit())
            })
            .map(|entry| entry.path())
    }

    pub(crate) fn installed_browsers() -> Vec<Browser> {
        static CACHE: std::sync::Mutex<Option<(Instant, Vec<Browser>)>> =
            std::sync::Mutex::new(None);
        const TTL: Duration = Duration::from_secs(15);
        if let Ok(guard) = CACHE.lock()
            && let Some((ts, ref list)) = *guard
            && ts.elapsed() < TTL
        {
            return list.clone();
        }
        let mut browsers: Vec<Browser> = Vec::new();
        for exe in default_browser()
            .into_iter()
            .chain(registered_browsers())
            .chain(common_locations())
        {
            let is_known = browsers
                .iter()
                .any(|known| known.exe.as_os_str().eq_ignore_ascii_case(&exe));
            if !is_known && let Some(browser) = Browser::from_exe(exe) {
                browsers.push(browser);
            }
        }
        if let Ok(mut guard) = CACHE.lock() {
            *guard = Some((Instant::now(), browsers.clone()));
        }
        browsers
    }

    pub(crate) fn default_browser() -> Option<PathBuf> {
        let prog_id = read_registry_string(
            HKEY_CURRENT_USER,
            r"Software\Microsoft\Windows\Shell\Associations\UrlAssociations\https\UserChoice",
            "ProgId",
        )?;
        let command = format!(r"{prog_id}\shell\open\command");
        executable_from_command(&read_registry_string(HKEY_CLASSES_ROOT, &command, "")?)
    }

    fn registered_browsers() -> Vec<PathBuf> {
        const CLIENTS: &str = r"SOFTWARE\Clients\StartMenuInternet";
        let mut found = Vec::new();
        for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
            for name in registry_subkeys(root, CLIENTS) {
                let command = format!(r"{CLIENTS}\{name}\shell\open\command");
                found.extend(
                    read_registry_string(root, &command, "")
                        .and_then(|command| executable_from_command(&command)),
                );
            }
        }
        found
    }

    fn common_locations() -> Vec<PathBuf> {
        const PATHS: [&str; 9] = [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"Mozilla Firefox\firefox.exe",
            r"Yandex\YandexBrowser\Application\browser.exe",
            r"Programs\Opera\opera.exe",
            r"Programs\Opera GX\opera.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
            r"Vivaldi\Application\vivaldi.exe",
            r"Chromium\Application\chrome.exe",
        ];
        install_roots()
            .iter()
            .flat_map(|root| PATHS.iter().map(move |path| root.join(path)))
            .collect()
    }

    fn install_roots() -> Vec<PathBuf> {
        ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
            .iter()
            .filter_map(|name| std::env::var_os(name).map(PathBuf::from))
            .collect()
    }

    #[allow(dead_code)]
    pub(crate) fn chromium_data_dir(exe: &Path, local_app_data: &Path) -> Option<PathBuf> {
        let mut dir = exe.parent()?;
        if dir.file_name()?.eq_ignore_ascii_case("Application") {
            dir = dir.parent()?;
        }
        let product = install_roots()
            .iter()
            .find_map(|root| dir.strip_prefix(root).ok().map(Path::to_path_buf))?;
        (!product.as_os_str().is_empty()).then(|| local_app_data.join(product).join("User Data"))
    }

    fn executable_from_command(command: &str) -> Option<PathBuf> {
        let command = command.trim_start();
        let executable = if let Some(quoted) = command.strip_prefix('"') {
            quoted.split_once('"')?.0
        } else {
            let end = command.to_ascii_lowercase().find(".exe")? + 4;
            &command[..end]
        };
        (!executable.is_empty()).then(|| PathBuf::from(executable))
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    fn read_registry_string(root: isize, subkey: &str, value_name: &str) -> Option<String> {
        const RRF_RT_REG_SZ: u32 = 0x0000_0002 | 0x0000_0004;
        let subkey = wide(subkey);
        let value_name = wide(value_name);
        let read = |data: *mut std::ffi::c_void, bytes_len: &mut u32| unsafe {
            RegGetValueW(
                root,
                subkey.as_ptr(),
                value_name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                data,
                bytes_len,
            )
        };
        let mut bytes_len = 0;
        if read(std::ptr::null_mut(), &mut bytes_len) != 0 || !(2..=8192).contains(&bytes_len) {
            return None;
        }
        let mut buffer = vec![0u16; (bytes_len as usize).div_ceil(2)];
        if read(buffer.as_mut_ptr().cast(), &mut bytes_len) != 0 {
            return None;
        }
        let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
        let text = String::from_utf16_lossy(&buffer[..end]);
        (!text.trim().is_empty()).then_some(text)
    }

    fn registry_subkeys(root: isize, path: &str) -> Vec<String> {
        const KEY_READ: u32 = 0x0002_0019;
        let mut key = 0;
        if unsafe { RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut key) } != 0 {
            return Vec::new();
        }
        let mut names = Vec::new();
        loop {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let status = unsafe {
                RegEnumKeyExW(
                    key,
                    names.len() as u32,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if status != 0 {
                break;
            }
            names.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        unsafe {
            RegCloseKey(key);
        }
        names
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum BrowserState {
        Starting,
        Open,
        Closed,
    }

    /// Running browser process owned by a Windows Job Object (`KILL_ON_JOB_CLOSE`).
    pub(crate) struct BrowserProcess {
        child: Child,
        job: Option<OwnedHandle>,
        window_seen: bool,
        window_lost: Option<Instant>,
    }

    impl BrowserProcess {
        pub(crate) fn start(command: &mut Command) -> std::io::Result<Self> {
            let child = command.spawn()?;
            Ok(Self {
                job: Self::new_job(&child),
                child,
                window_seen: false,
                window_lost: None,
            })
        }

        fn new_job(child: &Child) -> Option<OwnedHandle> {
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    return None;
                }
                let job = OwnedHandle::from_raw_handle(job);
                let is_ready = SetInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) != 0
                    && AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) != 0;
                is_ready.then_some(job)
            }
        }

        fn process_ids(&mut self) -> Vec<u32> {
            #[repr(C)]
            struct ProcessList {
                assigned: u32,
                listed: u32,
                ids: [usize; 512],
            }
            let Some(job) = &self.job else {
                return match self.child.try_wait() {
                    Ok(Some(_)) => Vec::new(),
                    _ => vec![self.child.id()],
                };
            };
            let mut list = ProcessList {
                assigned: 0,
                listed: 0,
                ids: [0; 512],
            };
            unsafe {
                QueryInformationJobObject(
                    job.as_raw_handle(),
                    JobObjectBasicProcessIdList,
                    (&raw mut list).cast(),
                    size_of::<ProcessList>() as u32,
                    std::ptr::null_mut(),
                );
            }
            let listed = (list.listed as usize).min(list.ids.len());
            list.ids[..listed].iter().map(|&id| id as u32).collect()
        }

        fn windows(&mut self) -> Vec<HWND> {
            struct Search {
                process_ids: Vec<u32>,
                found: Vec<HWND>,
            }
            unsafe extern "system" fn visit(window: HWND, search: LPARAM) -> BOOL {
                let search = unsafe { &mut *(search as *mut Search) };
                let mut process_id = 0;
                unsafe { GetWindowThreadProcessId(window, &mut process_id) };
                if search.process_ids.contains(&process_id)
                    && unsafe { IsWindowVisible(window) } != 0
                {
                    search.found.push(window);
                }
                1
            }
            let mut search = Search {
                process_ids: self.process_ids(),
                found: Vec::new(),
            };
            if !search.process_ids.is_empty() {
                unsafe { EnumWindows(Some(visit), &raw mut search as LPARAM) };
            }
            search.found
        }

        pub(crate) fn state(&mut self) -> BrowserState {
            if !self.windows().is_empty() {
                self.window_seen = true;
                self.window_lost = None;
                return BrowserState::Open;
            }
            if self.exited() {
                return BrowserState::Closed;
            }
            if !self.window_seen {
                return BrowserState::Starting;
            }
            let lost = *self.window_lost.get_or_insert_with(Instant::now);
            if lost.elapsed() < Duration::from_secs(3) {
                BrowserState::Open
            } else {
                BrowserState::Closed
            }
        }

        pub(crate) fn exited(&mut self) -> bool {
            self.process_ids().is_empty()
        }

        pub(crate) fn ask_to_close(&mut self) {
            for window in self.windows() {
                unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
            }
        }
    }

    impl Drop for BrowserProcess {
        fn drop(&mut self) {
            drop(self.job.take());
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn engines_are_recognized_by_their_own_files() {
            let root =
                std::env::temp_dir().join(format!("rustsound-sc-auth-engines-{}", std::process::id()));
            let cases = [
                (
                    r"Chrome\chrome.exe",
                    r"Chrome\143.0.7499.40\icudtl.dat",
                    Some(Engine::Chromium),
                ),
                (
                    r"Portable\fork.exe",
                    r"Portable\icudtl.dat",
                    Some(Engine::Chromium),
                ),
                (r"Zen\zen.exe", r"Zen\xul.dll", Some(Engine::Gecko)),
                (r"IE\iexplore.exe", r"IE\ieproxy.dll", None),
            ];
            for (exe, marker, engine) in cases {
                for file in [exe, marker] {
                    let path = root.join(file);
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, b"").unwrap();
                }
                assert_eq!(Browser::from_exe(root.join(exe)).map(|b| b.engine), engine, "{exe}");
            }
            std::fs::remove_dir_all(&root).unwrap();
        }

        #[test]
        fn registered_command_gives_the_executable() {
            assert_eq!(
                executable_from_command(r#""C:\Apps\My Browser\browser.exe" --single "%1""#),
                Some(PathBuf::from(r"C:\Apps\My Browser\browser.exe"))
            );
            assert_eq!(
                executable_from_command(r"C:\Apps\Browser\browser.exe --url %1"),
                Some(PathBuf::from(r"C:\Apps\Browser\browser.exe"))
            );
            assert!(executable_from_command(r#""unterminated"#).is_none());
        }

        #[test]
        fn detects_gecko_user_agent_from_application_ini() {
            let root =
                std::env::temp_dir().join(format!("rustsound-gecko-ua-{}", std::process::id()));
            std::fs::create_dir_all(&root).unwrap();
            let exe = root.join("firefox.exe");
            std::fs::write(&exe, b"").unwrap();
            std::fs::write(root.join("application.ini"), "[App]\nVersion=139.0.4\n").unwrap();
            let ua = super::super::detect_gecko_user_agent(&exe);
            assert_eq!(
                ua.as_deref(),
                Some("Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:139.0) Gecko/20100101 Firefox/139.0")
            );
            std::fs::remove_dir_all(&root).unwrap();
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::Engine;
    use std::os::unix::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    #[derive(Debug, Clone)]
    pub(crate) struct Browser {
        pub(crate) exe: PathBuf,
        pub(crate) engine: Engine,
    }

    impl Browser {
        pub(crate) fn from_candidate(exe: PathBuf) -> Option<Self> {
            if !exe.is_absolute() || !exe.is_file() {
                return None;
            }
            let engine = engine_for_path(&exe)?;
            Some(Self { exe, engine })
        }

        pub(crate) fn name(&self) -> String {
            super::friendly_browser_name(&self.exe, self.engine)
        }
    }

    fn engine_for_path(exe: &Path) -> Option<Engine> {
        let name = exe
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        let canonical = std::fs::canonicalize(exe)
            .unwrap_or_else(|_| exe.to_path_buf())
            .to_string_lossy()
            .to_ascii_lowercase();
        for hay in [name.as_str(), canonical.as_str()] {
            if hay.contains("firefox")
                || hay.contains("librewolf")
                || hay.contains("waterfox")
                || hay.contains("floorp")
                || hay.contains("zen-browser")
                || hay.contains("zen_browser")
                || hay.ends_with("/zen")
            {
                return Some(Engine::Gecko);
            }
            if hay.contains("google-chrome")
                || hay.contains("com.google.chrome")
                || hay.contains("chromium")
                || hay.contains("brave")
                || hay.contains("vivaldi")
                || hay.contains("microsoft-edge")
                || hay.contains("com.microsoft.edge")
                || hay.contains("msedge")
                || hay.contains("yandex-browser")
                || hay.contains("ru.yandex.browser")
                || hay.contains("opera")
                || hay == "chrome"
            {
                return Some(Engine::Chromium);
            }
        }
        None
    }

    pub(crate) fn installed_browsers() -> Vec<Browser> {
        static CACHE: std::sync::Mutex<Option<(Instant, Vec<Browser>)>> =
            std::sync::Mutex::new(None);
        const TTL: Duration = Duration::from_secs(15);
        if let Ok(guard) = CACHE.lock()
            && let Some((ts, ref list)) = *guard
            && ts.elapsed() < TTL
        {
            return list.clone();
        }
        let mut browsers: Vec<Browser> = Vec::new();
        for exe in default_browser()
            .into_iter()
            .chain(common_linux_locations())
        {
            let is_known = browsers.iter().any(|known| known.exe == exe);
            if !is_known && let Some(browser) = Browser::from_candidate(exe) {
                browsers.push(browser);
            }
        }
        if let Ok(mut guard) = CACHE.lock() {
            *guard = Some((Instant::now(), browsers.clone()));
        }
        browsers
    }

    pub(crate) fn default_browser() -> Option<PathBuf> {
        let desktop_id = Command::new("xdg-settings")
            .args(["get", "default-web-browser"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| s.ends_with(".desktop"))
            .or_else(|| {
                Command::new("xdg-mime")
                    .args(["query", "default", "x-scheme-handler/https"])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
                    .filter(|s| s.ends_with(".desktop"))
            })?;
        resolve_desktop_exec(&desktop_id)
    }

    fn resolve_desktop_exec(desktop_id: &str) -> Option<PathBuf> {
        // Reject path traversal in desktop file IDs.
        if desktop_id.contains('/') || desktop_id.contains("..") {
            return None;
        }
        let mut dirs = Vec::new();
        if let Some(data_home) = dirs::data_dir() {
            dirs.push(data_home.join("applications"));
        }
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local/share/applications"));
            dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
        }
        dirs.push(PathBuf::from("/usr/local/share/applications"));
        dirs.push(PathBuf::from("/usr/share/applications"));
        dirs.push(PathBuf::from("/var/lib/flatpak/exports/share/applications"));

        for dir in dirs {
            let path = dir.join(desktop_id);
            if let Ok(content) = std::fs::read_to_string(&path)
                && let Some(exe) = parse_desktop_exec(&content)
            {
                if exe.is_absolute() && exe.is_file() {
                    return Some(exe);
                }
                if let Some(found) = find_in_path(&exe.to_string_lossy()) {
                    return Some(found);
                }
            }
        }
        None
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum ParsedDesktopExec {
        Direct(PathBuf),
        Flatpak {
            app_id: String,
            command: Option<String>,
        },
        Snap {
            snap: String,
        },
    }

    fn tokenize_exec(val: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut cur = String::new();
        let mut in_token = false;
        let mut quote: Option<char> = None;
        let mut chars = val.chars().peekable();
        while let Some(c) = chars.next() {
            match quote {
                Some('"') => {
                    if c == '\\' {
                        if let Some(next) = chars.next() {
                            cur.push(next);
                        }
                    } else if c == '"' {
                        quote = None;
                    } else {
                        cur.push(c);
                    }
                }
                Some('\'') => {
                    if c == '\'' {
                        quote = None;
                    } else {
                        cur.push(c);
                    }
                }
                Some(_) => unreachable!(),
                None => {
                    if c.is_whitespace() {
                        if in_token {
                            tokens.push(std::mem::take(&mut cur));
                            in_token = false;
                        }
                    } else if c == '"' || c == '\'' {
                        quote = Some(c);
                        in_token = true;
                    } else if c == '\\' {
                        if let Some(next) = chars.next() {
                            cur.push(next);
                            in_token = true;
                        }
                    } else {
                        cur.push(c);
                        in_token = true;
                    }
                }
            }
        }
        if in_token {
            tokens.push(cur);
        }
        tokens
    }

    fn is_env_assignment(tok: &str) -> bool {
        let Some((name, _)) = tok.split_once('=') else {
            return false;
        };
        !name.is_empty()
            && !name.starts_with(|c: char| c.is_ascii_digit())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    }

    fn basename_of(tok: &str) -> &str {
        tok.rsplit('/').next().unwrap_or(tok)
    }

    fn parse_exec_tokens(tokens: &[String]) -> Option<ParsedDesktopExec> {
        let mut idx = 0usize;
        // Skip one or more `env [flags...] [KEY=VAL...]` wrappers.
        loop {
            let first = tokens.get(idx)?.as_str();
            if basename_of(first) == "env" {
                idx += 1;
                while let Some(tok) = tokens.get(idx) {
                    if tok == "--" {
                        idx += 1;
                        break;
                    } else if tok == "-u" || tok == "-C" || tok == "--unset" || tok == "--chdir" {
                        idx += 2;
                    } else if tok.starts_with("-u") && tok.len() > 2
                        || tok.starts_with("--unset=")
                        || tok.starts_with("--chdir=")
                        || tok == "-i"
                        || tok == "-0"
                        || tok == "--ignore-environment"
                        || tok == "--null"
                    {
                        idx += 1;
                    } else if is_env_assignment(tok) {
                        idx += 1;
                    } else {
                        break;
                    }
                }
                continue;
            }
            if is_env_assignment(first) {
                idx += 1;
                continue;
            }
            break;
        }

        let cmd = tokens.get(idx)?.as_str();
        let base = basename_of(cmd);
        if base == "flatpak" && tokens.get(idx + 1).map(String::as_str) == Some("run") {
            let mut command = None;
            let mut app_id = None;
            let mut i = idx + 2;
            while let Some(arg) = tokens.get(i) {
                if arg == "--" {
                    if let Some(next) = tokens.get(i + 1)
                        && !next.starts_with('%')
                        && next != "@@u"
                        && next != "@@"
                    {
                        app_id = Some(next.clone());
                    }
                    break;
                } else if let Some(val) = arg.strip_prefix("--command=") {
                    if !val.is_empty() {
                        command = Some(val.to_string());
                    }
                } else if arg == "--command" {
                    if let Some(val) = tokens.get(i + 1) {
                        command = Some(val.clone());
                    }
                    i += 1;
                } else if matches!(
                    arg.as_str(),
                    "--branch"
                        | "--arch"
                        | "--env"
                        | "--filesystem"
                        | "--nofilesystem"
                        | "--talk-name"
                        | "--own-name"
                        | "--system-talk-name"
                        | "--system-own-name"
                        | "--socket"
                        | "--nosocket"
                        | "--device"
                        | "--nodevice"
                        | "--share"
                        | "--unshare"
                        | "--persist"
                        | "--cwd"
                        | "--commit"
                        | "--runtime"
                        | "--runtime-version"
                        | "--runtime-commit"
                        | "--installation"
                        | "--usb"
                        | "--no-usb"
                        | "--usb-list-file"
                        | "--app-path"
                        | "--usr-path"
                        | "--add-policy"
                        | "--remove-policy"
                ) {
                    // Skip the value token of space-separated Flatpak options.
                    i += 1;
                } else if arg.starts_with('-') {
                    // Skip `--key=value` and boolean Flatpak options (`--file-forwarding`, etc.).
                } else if !arg.starts_with('%') && arg != "@@u" && arg != "@@" {
                    app_id = Some(arg.clone());
                    break;
                }
                i += 1;
            }
            let app_id = app_id?;
            if app_id.contains('/') || app_id.contains("..") {
                return None;
            }
            return Some(ParsedDesktopExec::Flatpak { app_id, command });
        }

        if base == "snap" && tokens.get(idx + 1).map(String::as_str) == Some("run") {
            let mut i = idx + 2;
            while let Some(arg) = tokens.get(i) {
                if arg == "--" {
                    i += 1;
                    break;
                } else if arg == "--strace" || arg == "--timer" {
                    i += 2;
                } else if arg.starts_with('-') {
                    i += 1;
                } else {
                    break;
                }
            }
            let snap = tokens.get(i)?;
            if snap.is_empty() || snap.starts_with('%') || snap.contains('/') || snap.contains("..")
            {
                return None;
            }
            return Some(ParsedDesktopExec::Snap { snap: snap.clone() });
        }

        if !cmd.is_empty() && !cmd.starts_with('%') {
            return Some(ParsedDesktopExec::Direct(PathBuf::from(cmd)));
        }
        None
    }

    pub(crate) fn parse_desktop_exec_spec(content: &str) -> Option<ParsedDesktopExec> {
        let mut in_entry = false;
        for raw in content.lines() {
            let line = raw.trim();
            if line.starts_with('[') && line.ends_with(']') {
                in_entry = line == "[Desktop Entry]";
                continue;
            }
            if !in_entry {
                continue;
            }
            let Some(val) = line.strip_prefix("Exec=") else {
                continue;
            };
            let tokens = tokenize_exec(val.trim());
            if let Some(parsed) = parse_exec_tokens(&tokens) {
                return Some(parsed);
            }
        }
        None
    }

    fn flatpak_export_dirs() -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        if let Some(home) = dirs::home_dir() {
            dirs.push(home.join(".local/share/flatpak/exports/bin"));
        }
        dirs.push(PathBuf::from("/var/lib/flatpak/exports/bin"));
        dirs
    }

    fn resolve_flatpak_export(app_id: &str, _command: Option<&str>) -> PathBuf {
        for dir in flatpak_export_dirs() {
            let cand = dir.join(app_id);
            if cand.is_file() {
                return cand;
            }
        }
        PathBuf::from("/var/lib/flatpak/exports/bin").join(app_id)
    }

    pub(crate) fn parse_desktop_exec(content: &str) -> Option<PathBuf> {
        match parse_desktop_exec_spec(content)? {
            ParsedDesktopExec::Direct(p) => Some(p),
            ParsedDesktopExec::Flatpak { app_id, command } => {
                Some(resolve_flatpak_export(&app_id, command.as_deref()))
            }
            ParsedDesktopExec::Snap { snap } => {
                let primary = PathBuf::from("/snap/bin").join(&snap);
                if primary.is_file() {
                    return Some(primary);
                }
                if let Some((base, _)) = snap.split_once('.') {
                    let alt = PathBuf::from("/snap/bin").join(base);
                    if alt.is_file() {
                        return Some(alt);
                    }
                }
                find_in_path(&snap).or(Some(primary))
            }
        }
    }

    fn find_in_path(name: &str) -> Option<PathBuf> {
        let path_env = std::env::var_os("PATH")?;
        for dir in std::env::split_paths(&path_env) {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
        None
    }

    fn common_linux_locations() -> Vec<PathBuf> {
        const NAMES: [&str; 18] = [
            "google-chrome",
            "google-chrome-stable",
            "chromium",
            "chromium-browser",
            "brave-browser",
            "brave",
            "vivaldi",
            "vivaldi-stable",
            "microsoft-edge",
            "microsoft-edge-stable",
            "yandex-browser",
            "opera",
            "firefox",
            "firefox-esr",
            "librewolf",
            "waterfox",
            "floorp",
            "zen-browser",
        ];
        let mut out = Vec::new();
        for name in NAMES {
            if let Some(p) = find_in_path(name) {
                out.push(p);
            }
            for base in ["/usr/bin", "/usr/local/bin", "/snap/bin"] {
                let p = Path::new(base).join(name);
                if p.is_file() {
                    out.push(p);
                }
            }
        }
        for fixed in [
            "/opt/google/chrome/chrome",
            "/opt/brave.com/brave/brave",
            "/opt/vivaldi/vivaldi",
            "/opt/microsoft/msedge/msedge",
            "/opt/yandex/browser/yandex-browser",
            "/opt/zen/zen",
        ] {
            let p = PathBuf::from(fixed);
            if p.is_file() {
                out.push(p);
            }
        }
        for dir in flatpak_export_dirs() {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() && engine_for_path(&p).is_some() {
                        out.push(p);
                    }
                }
            }
        }
        out
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum BrowserState {
        Starting,
        Open,
        Closed,
    }

    /// Running browser process isolated in its own POSIX process group with `PR_SET_PDEATHSIG`
    /// so closing Rustsound never leaves orphan browser login processes behind.
    pub(crate) struct BrowserProcess {
        child: Child,
        pgid: i32,
        started_at: Instant,
    }

    impl BrowserProcess {
        pub(crate) fn start(command: &mut Command) -> std::io::Result<Self> {
            let parent_pid = std::process::id() as libc::pid_t;
            command.process_group(0);
            unsafe {
                command.pre_exec(move || {
                    libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM as libc::c_ulong);
                    if libc::getppid() != parent_pid {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
            let child = command.spawn()?;
            let pgid = child.id() as i32;
            Ok(Self {
                child,
                pgid,
                started_at: Instant::now(),
            })
        }

        pub(crate) fn state(&mut self) -> BrowserState {
            if self.exited() {
                return BrowserState::Closed;
            }
            if self.started_at.elapsed() < Duration::from_secs(2) {
                BrowserState::Starting
            } else {
                BrowserState::Open
            }
        }

        pub(crate) fn exited(&mut self) -> bool {
            matches!(self.child.try_wait(), Ok(Some(_)))
        }

        pub(crate) fn ask_to_close(&mut self) {
            if self.pgid > 0 {
                unsafe {
                    libc::killpg(self.pgid, libc::SIGTERM);
                }
            }
        }
    }

    impl Drop for BrowserProcess {
        fn drop(&mut self) {
            if self.pgid > 0 {
                unsafe {
                    libc::killpg(self.pgid, libc::SIGTERM);
                }
                for _ in 0..10 {
                    if self.exited() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                unsafe {
                    libc::killpg(self.pgid, libc::SIGKILL);
                }
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_desktop_exec_entry() {
            let desktop = "\
[Desktop Entry]
Name=Firefox ESR
Exec=/usr/lib/firefox-esr/firefox-esr %u
[Desktop Action new-window]
Exec=firefox-esr --new-window
";
            assert_eq!(
                parse_desktop_exec(desktop),
                Some(PathBuf::from("/usr/lib/firefox-esr/firefox-esr"))
            );
            let quoted = "[Desktop Entry]\nExec=\"/opt/google/chrome/chrome\" %U\n";
            assert_eq!(
                parse_desktop_exec(quoted),
                Some(PathBuf::from("/opt/google/chrome/chrome"))
            );

            let env_wrapped = "[Desktop Entry]\nExec=/usr/bin/env -u LD_PRELOAD FOO=\"a b\" /usr/bin/chromium --new-window %U\n";
            assert_eq!(
                parse_desktop_exec_spec(env_wrapped),
                Some(ParsedDesktopExec::Direct(PathBuf::from("/usr/bin/chromium")))
            );

            let flatpak = "[Desktop Entry]\nExec=/usr/bin/flatpak run --branch=stable --arch=x86_64 --command=firefox --file-forwarding org.mozilla.firefox @@u %u @@\n";
            assert_eq!(
                parse_desktop_exec_spec(flatpak),
                Some(ParsedDesktopExec::Flatpak {
                    app_id: "org.mozilla.firefox".into(),
                    command: Some("firefox".into()),
                })
            );

            let flatpak_bad = "[Desktop Entry]\nExec=flatpak run ../escape\n";
            assert_eq!(parse_desktop_exec_spec(flatpak_bad), None);

            let flatpak_spaced = "[Desktop Entry]\nExec=env MOZ_ENABLE_WAYLAND=1 flatpak run --branch stable --arch x86_64 --env FOO=bar com.google.Chrome @@u %u @@\n";
            assert_eq!(
                parse_desktop_exec_spec(flatpak_spaced),
                Some(ParsedDesktopExec::Flatpak {
                    app_id: "com.google.Chrome".into(),
                    command: None,
                })
            );

            let snap = "[Desktop Entry]\nExec=snap run --timer=0 chromium %U\n";
            assert_eq!(
                parse_desktop_exec_spec(snap),
                Some(ParsedDesktopExec::Snap {
                    snap: "chromium".into(),
                })
            );
        }

        #[test]
        fn recognizes_chromium_and_gecko_linux_names() {
            assert_eq!(engine_for_path(Path::new("/usr/bin/firefox-esr")), Some(Engine::Gecko));
            assert_eq!(engine_for_path(Path::new("/usr/bin/librewolf")), Some(Engine::Gecko));
            assert_eq!(engine_for_path(Path::new("/var/lib/flatpak/exports/bin/app.zen_browser.zen")), Some(Engine::Gecko));
            assert_eq!(engine_for_path(Path::new("/var/lib/flatpak/exports/bin/com.google.Chrome")), Some(Engine::Chromium));
            assert_eq!(engine_for_path(Path::new("/var/lib/flatpak/exports/bin/com.microsoft.Edge")), Some(Engine::Chromium));
            assert_eq!(engine_for_path(Path::new("/var/lib/flatpak/exports/bin/ru.yandex.Browser")), Some(Engine::Chromium));
            assert_eq!(engine_for_path(Path::new("/usr/bin/brave-browser")), Some(Engine::Chromium));
            assert_eq!(engine_for_path(Path::new("/usr/bin/chromium")), Some(Engine::Chromium));
            assert_eq!(engine_for_path(Path::new("/usr/bin/ls")), None);
        }
    }
}
