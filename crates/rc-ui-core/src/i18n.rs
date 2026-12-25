use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

const EN_TOML: &str = include_str!("../assets/lang/en.toml");
const RU_TOML: &str = include_str!("../assets/lang/ru.toml");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LanguageSetting {
    #[default]
    Auto,
    English,
    Russian,
    Custom(String),
}

struct I18nState {
    setting: LanguageSetting,
    resolved_code: String,
    fallback_en: HashMap<String, String>,
    active: HashMap<String, String>,
}

static I18N: OnceLock<RwLock<I18nState>> = OnceLock::new();

fn parse_simple_toml(src: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim().to_string();
        let mut val = v.trim();
        if val.starts_with('"') && val.ends_with('"') && val.len() >= 2 {
            val = &val[1..val.len() - 1];
        }
        let unescaped = val.replace("\\\"", "\"").replace("\\n", "\n");
        if !key.is_empty() {
            map.insert(key, unescaped);
        }
    }
    map
}

/// Detects the OS user display locale (`ru*` -> `"ru"`, otherwise `"en"`).
pub fn detect_system_locale_code() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
        let mut buf = [0u16; 85];
        let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
        if len > 1 {
            let s = String::from_utf16_lossy(&buf[..(len as usize - 1)]).to_ascii_lowercase();
            if s.starts_with("ru") {
                return "ru";
            }
        }
    }
    #[cfg(unix)]
    {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(var) {
                let lc = val.trim().to_ascii_lowercase();
                if lc.starts_with("ru") {
                    return "ru";
                }
                if !lc.is_empty() && lc != "c" && lc != "posix" {
                    return "en";
                }
            }
        }
    }
    "en"
}

fn state_lock() -> &'static RwLock<I18nState> {
    I18N.get_or_init(|| {
        let en = parse_simple_toml(EN_TOML);
        let code = detect_system_locale_code().to_string();
        let active = if code == "ru" {
            parse_simple_toml(RU_TOML)
        } else {
            en.clone()
        };
        RwLock::new(I18nState {
            setting: LanguageSetting::Auto,
            resolved_code: code,
            fallback_en: en,
            active,
        })
    })
}

pub fn init_language(setting: LanguageSetting, custom_lang_dir: Option<&Path>) {
    let lock = state_lock();
    let mut st = lock.write();
    st.setting = setting.clone();
    match setting {
        LanguageSetting::Auto => {
            let code = detect_system_locale_code();
            st.resolved_code = code.to_string();
            st.active = if code == "ru" {
                parse_simple_toml(RU_TOML)
            } else {
                st.fallback_en.clone()
            };
        }
        LanguageSetting::English => {
            st.resolved_code = "en".to_string();
            st.active = st.fallback_en.clone();
        }
        LanguageSetting::Russian => {
            st.resolved_code = "ru".to_string();
            st.active = parse_simple_toml(RU_TOML);
        }
        LanguageSetting::Custom(ref name) => {
            st.resolved_code = name.clone();
            let loaded = custom_lang_dir
                .map(|dir| dir.join(format!("{name}.toml")))
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|txt| parse_simple_toml(&txt));
            st.active = loaded.unwrap_or_else(|| st.fallback_en.clone());
        }
    }
}

pub fn list_custom_languages(lang_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(lang_dir) {
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) == Some("toml")
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                && stem != "en"
                && stem != "ru"
            {
                out.push(stem.to_string());
            }
        }
    }
    out.sort();
    out
}

pub fn active_lang_code() -> String {
    state_lock().read().resolved_code.clone()
}

pub fn is_russian() -> bool {
    state_lock().read().resolved_code == "ru"
}

/// Translates a key into the active language (falls back to English, then key name).
pub fn tr(key: &str) -> String {
    let st = state_lock().read();
    if let Some(val) = st.active.get(key) {
        return val.clone();
    }
    if let Some(val) = st.fallback_en.get(key) {
        return val.clone();
    }
    key.to_string()
}

/// Convenience bilingual inline helper for dynamic strings not yet moved to TOML keys:
/// returns `ru` when Russian is active, otherwise `en` (English default).
pub fn loc<'a>(en: &'a str, ru: &'a str) -> &'a str {
    if is_russian() { ru } else { en }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn en_and_ru_toml_have_identical_keys() {
        let en = parse_simple_toml(EN_TOML);
        let ru = parse_simple_toml(RU_TOML);
        assert!(en.len() > 60, "en.toml should contain full UI dictionary");
        for k in en.keys() {
            assert!(ru.contains_key(k), "Missing Russian translation for key: {k}");
        }
        for k in ru.keys() {
            assert!(en.contains_key(k), "Extra Russian key missing in English: {k}");
        }
        for required in [
            "nav.zen",
            "lyrics.no_track",
            "lyrics.not_found",
            "lyrics.instrumental",
        ] {
            assert!(en.contains_key(required), "Missing required EN key: {required}");
            assert!(ru.contains_key(required), "Missing required RU key: {required}");
        }
    }
}
