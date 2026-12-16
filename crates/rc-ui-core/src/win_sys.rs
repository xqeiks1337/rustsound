//! UI-agnostic Windows system helpers shared by both egui and GPUI frontends
//! (monitor refresh rate, Windows version string, native Win32 Registry autostart).

#[cfg(target_os = "windows")]
pub fn monitor_refresh_hz(hwnd: isize) -> u32 {
    use windows_sys::Win32::Graphics::Gdi::{
        DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW, GetMonitorInfoW,
        MONITOR_DEFAULTTOPRIMARY, MONITORINFOEXW, MonitorFromWindow,
    };
    unsafe {
        let mut dm: DEVMODEW = std::mem::zeroed();
        dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
        if hwnd != 0 {
            let hmon = MonitorFromWindow(hwnd as _, MONITOR_DEFAULTTOPRIMARY);
            if !hmon.is_null() {
                let mut info: MONITORINFOEXW = std::mem::zeroed();
                info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
                if GetMonitorInfoW(hmon, &mut info.monitorInfo as *mut _ as *mut _) != 0
                    && EnumDisplaySettingsW(
                        info.szDevice.as_ptr(),
                        ENUM_CURRENT_SETTINGS,
                        &mut dm,
                    ) != 0
                    && dm.dmDisplayFrequency > 1
                {
                    return dm.dmDisplayFrequency.clamp(30, 360);
                }
            }
        }
        if EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) != 0
            && dm.dmDisplayFrequency > 1
        {
            return dm.dmDisplayFrequency.clamp(30, 360);
        }
    }
    60
}

#[cfg(not(target_os = "windows"))]
pub fn monitor_refresh_hz(_hwnd: isize) -> u32 {
    60
}

#[cfg(target_os = "windows")]
pub fn windows_version_string() -> String {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    #[repr(C)]
    struct RtlOsVersionInfoW {
        dw_os_version_info_size: u32,
        dw_major_version: u32,
        dw_minor_version: u32,
        dw_build_number: u32,
        dw_platform_id: u32,
        sz_csd_version: [u16; 128],
    }
    type RtlGetVersionFn = unsafe extern "system" fn(*mut RtlOsVersionInfoW) -> i32;
    unsafe {
        let ntdll: Vec<u16> = "ntdll.dll\0".encode_utf16().collect();
        let hmod = GetModuleHandleW(ntdll.as_ptr());
        if !hmod.is_null()
            && let Some(proc_fn) = GetProcAddress(hmod, c"RtlGetVersion".as_ptr().cast())
        {
            let rtl_get_version: RtlGetVersionFn = std::mem::transmute(proc_fn);
            let mut info: RtlOsVersionInfoW = std::mem::zeroed();
            info.dw_os_version_info_size = std::mem::size_of::<RtlOsVersionInfoW>() as u32;
            if rtl_get_version(&mut info) == 0 {
                let win_name = if info.dw_major_version == 10 && info.dw_build_number >= 22000 {
                    "Windows 11"
                } else if info.dw_major_version == 10 {
                    "Windows 10"
                } else {
                    "Windows"
                };
                return format!(
                    "{win_name} ({}.{}.{})",
                    info.dw_major_version, info.dw_minor_version, info.dw_build_number
                );
            }
        }
    }
    "Windows (unknown build)".to_string()
}

#[cfg(not(target_os = "windows"))]
pub fn windows_version_string() -> String {
    std::env::consts::OS.to_string()
}

#[cfg(target_os = "windows")]
mod win_reg {
    pub const HKEY_CURRENT_USER: isize = -2147483647isize;
    pub const KEY_QUERY_VALUE: u32 = 0x0001;
    pub const KEY_SET_VALUE: u32 = 0x0002;
    pub const REG_SZ: u32 = 1;
    pub const ERROR_SUCCESS: i32 = 0;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        pub fn RegOpenKeyExW(
            hkey: isize,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> i32;
        pub fn RegQueryValueExW(
            hkey: isize,
            lp_value_name: *const u16,
            lp_reserved: *mut u32,
            lp_type: *mut u32,
            lp_data: *mut u8,
            lpcb_data: *mut u32,
        ) -> i32;
        pub fn RegSetValueExW(
            hkey: isize,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> i32;
        pub fn RegDeleteValueW(hkey: isize, lp_value_name: *const u16) -> i32;
        pub fn RegCloseKey(hkey: isize) -> i32;
    }

    pub fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
}

/// Checks `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Rustsound` via native Win32 Registry API
/// (zero synchronous `reg.exe` subprocess spawns).
#[cfg(target_os = "windows")]
pub fn is_windows_autostart_enabled() -> bool {
    let subkey = win_reg::to_wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = win_reg::to_wide("Rustsound");
    let mut hkey: isize = 0;
    unsafe {
        if win_reg::RegOpenKeyExW(
            win_reg::HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            win_reg::KEY_QUERY_VALUE,
            &mut hkey,
        ) != win_reg::ERROR_SUCCESS
        {
            return false;
        }
        let mut reg_type: u32 = 0;
        let mut size: u32 = 0;
        let status = win_reg::RegQueryValueExW(
            hkey,
            value_name.as_ptr(),
            std::ptr::null_mut(),
            &mut reg_type,
            std::ptr::null_mut(),
            &mut size,
        );
        win_reg::RegCloseKey(hkey);
        status == win_reg::ERROR_SUCCESS && size > 0
    }
}

#[cfg(not(target_os = "windows"))]
pub fn is_windows_autostart_enabled() -> bool {
    false
}

/// Enables or disables autostart via native Win32 Registry API (`advapi32`).
#[cfg(target_os = "windows")]
pub fn set_windows_autostart(enabled: bool, start_minimized: bool) -> bool {
    let subkey = win_reg::to_wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let value_name = win_reg::to_wide("Rustsound");
    let mut hkey: isize = 0;
    unsafe {
        if win_reg::RegOpenKeyExW(
            win_reg::HKEY_CURRENT_USER,
            subkey.as_ptr(),
            0,
            win_reg::KEY_SET_VALUE,
            &mut hkey,
        ) != win_reg::ERROR_SUCCESS
        {
            return false;
        }
        let ok = if enabled {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = if start_minimized {
                    format!("\"{}\" --minimized", exe.display())
                } else {
                    format!("\"{}\"", exe.display())
                };
                let wide_val = win_reg::to_wide(&cmd);
                let byte_len = (wide_val.len() * std::mem::size_of::<u16>()) as u32;
                win_reg::RegSetValueExW(
                    hkey,
                    value_name.as_ptr(),
                    0,
                    win_reg::REG_SZ,
                    wide_val.as_ptr().cast(),
                    byte_len,
                ) == win_reg::ERROR_SUCCESS
            } else {
                false
            }
        } else {
            let res = win_reg::RegDeleteValueW(hkey, value_name.as_ptr());
            res == win_reg::ERROR_SUCCESS || res == 2
        };
        win_reg::RegCloseKey(hkey);
        ok
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_windows_autostart(_enabled: bool, _start_minimized: bool) -> bool {
    false
}
