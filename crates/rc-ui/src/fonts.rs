use egui::{Color32, Context, FontData, FontDefinitions, FontFamily, FontId, RichText};
use parking_lot::Mutex;
pub use rc_ui_core::theme::FontPreset;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

const INTER_REGULAR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-Regular.ttf"));
const INTER_MEDIUM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-Medium.ttf"));
const INTER_SEMIBOLD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-SemiBold.ttf"));
const INTER_BOLD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-Bold.ttf"));

const MANROPE_REGULAR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Manrope-Regular.ttf"));
const MANROPE_SEMIBOLD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Manrope-SemiBold.ttf"));
const MANROPE_BOLD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Manrope-Bold.ttf"));

const ONEST_REGULAR: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Onest-Regular.ttf"));
const ONEST_SEMIBOLD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Onest-SemiBold.ttf"));
const ONEST_BOLD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Onest-Bold.ttf"));

type FontCacheKey = (FontPreset, Option<String>);
static FONT_DEFS_CACHE: OnceLock<Mutex<HashMap<FontCacheKey, FontDefinitions>>> = OnceLock::new();
static WIN_FONT_CACHE: OnceLock<Mutex<HashMap<String, Option<Arc<FontData>>>>> = OnceLock::new();

fn cached_static_font(bytes: &'static [u8]) -> Option<Arc<FontData>> {
    if bytes.is_empty() {
        return None;
    }
    Some(Arc::new(FontData::from_static(bytes)))
}

fn windows_font_cached(name: &str) -> Option<Arc<FontData>> {
    let cache = WIN_FONT_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(found) = cache.lock().get(name).cloned() {
        return found;
    }
    let loaded = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .and_then(|root| std::fs::read(root.join("Fonts").join(name)).ok())
        .filter(|b| is_valid_font_bytes(b))
        .map(|b| Arc::new(FontData::from_owned(b)));
    cache.lock().insert(name.to_string(), loaded.clone());
    loaded
}

fn windows_font_weights(
    regular: &str,
    heavier: &str,
    bold: &str,
) -> Option<[Arc<FontData>; 4]> {
    let reg = windows_font_cached(regular)?;
    let med = windows_font_cached(heavier).unwrap_or_else(|| Arc::clone(&reg));
    let semi = Arc::clone(&med);
    let bld = windows_font_cached(bold).unwrap_or_else(|| Arc::clone(&semi));
    Some([reg, med, semi, bld])
}

fn build_font_definitions(preset: FontPreset, custom_path: Option<&str>) -> FontDefinitions {
    let mut defs = FontDefinitions::default();

    let weights: Option<[Arc<FontData>; 4]> = match preset {
        FontPreset::Inter => cached_static_font(INTER_REGULAR).and_then(|reg| {
            Some([
                reg,
                cached_static_font(INTER_MEDIUM)?,
                cached_static_font(INTER_SEMIBOLD)?,
                cached_static_font(INTER_BOLD)?,
            ])
        }),
        FontPreset::Manrope => cached_static_font(MANROPE_REGULAR).and_then(|reg| {
            let semi = cached_static_font(MANROPE_SEMIBOLD)?;
            Some([reg, Arc::clone(&semi), semi, cached_static_font(MANROPE_BOLD)?])
        }),
        FontPreset::Onest => cached_static_font(ONEST_REGULAR).and_then(|reg| {
            let semi = cached_static_font(ONEST_SEMIBOLD)?;
            Some([reg, Arc::clone(&semi), semi, cached_static_font(ONEST_BOLD)?])
        }),
        FontPreset::SegoeUi => windows_font_weights("segoeui.ttf", "segoeuisb.ttf", "segoeuib.ttf"),
        FontPreset::Bahnschrift => {
            windows_font_weights("bahnschrift.ttf", "bahnschrift.ttf", "bahnschrift.ttf")
        }
        FontPreset::Calibri => windows_font_weights("calibri.ttf", "calibrib.ttf", "calibrib.ttf"),
        FontPreset::Consolas => windows_font_weights("consola.ttf", "consolab.ttf", "consolab.ttf"),
        FontPreset::CustomTtf => custom_path
            .and_then(|p| std::fs::read(p).ok())
            .filter(|b| is_valid_font_bytes(b))
            .map(|b| {
                let f = Arc::new(FontData::from_owned(b));
                [Arc::clone(&f), Arc::clone(&f), Arc::clone(&f), f]
            })
            .or_else(|| {
                cached_static_font(INTER_REGULAR).and_then(|reg| {
                    Some([
                        reg,
                        cached_static_font(INTER_MEDIUM)?,
                        cached_static_font(INTER_SEMIBOLD)?,
                        cached_static_font(INTER_BOLD)?,
                    ])
                })
            }),
    };

    // Fallback to Windows Segoe UI or default egui proportional families when optional assets are absent.
    let Some([reg, med, semi, bold]) =
        weights.or_else(|| windows_font_weights("segoeui.ttf", "segoeuisb.ttf", "segoeuib.ttf"))
    else {
        let fallback = defs
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        for name in ["medium", "semibold", "bold"] {
            defs.families
                .insert(FontFamily::Name(name.into()), fallback.clone());
        }
        return defs;
    };

    defs.font_data.insert("rc_regular".into(), reg);
    defs.font_data.insert("rc_medium".into(), med);
    defs.font_data.insert("rc_semibold".into(), semi);
    defs.font_data.insert("rc_bold".into(), bold);

    if let Some(fam) = defs.families.get_mut(&FontFamily::Proportional) {
        fam.insert(0, "rc_regular".into());
    }
    defs.families.insert(
        FontFamily::Name("medium".into()),
        vec!["rc_medium".into(), "rc_regular".into()],
    );
    defs.families.insert(
        FontFamily::Name("semibold".into()),
        vec!["rc_semibold".into(), "rc_regular".into()],
    );
    defs.families.insert(
        FontFamily::Name("bold".into()),
        vec!["rc_bold".into(), "rc_regular".into()],
    );
    defs
}

/// Устанавливает полноценную 4-весовую типографику (`Proportional`=Regular, `medium`, `semibold`, `bold`)
/// с zero-copy кэшированием `FontData::from_static` / `FontDefinitions`.
pub fn install_fonts(ctx: &Context, preset: FontPreset, custom_path: Option<&str>) {
    let key = (preset, custom_path.map(str::to_owned));
    let cache = FONT_DEFS_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let defs = {
        let mut guard = cache.lock();
        if let Some(existing) = guard.get(&key) {
            existing.clone()
        } else {
            let built = build_font_definitions(preset, custom_path);
            if guard.len() >= 12 {
                guard.clear();
            }
            guard.insert(key, built.clone());
            built
        }
    };
    ctx.set_fonts(defs);
}

#[inline]
pub fn font_regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

#[inline]
pub fn font_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("medium".into()))
}

#[inline]
pub fn font_semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

#[inline]
pub fn font_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn txt_bold(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(font_bold(size)).color(color)
}

pub fn txt_semi(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(font_semibold(size)).color(color)
}

pub fn txt_med(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(font_medium(size)).color(color)
}

pub fn txt_reg(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(font_regular(size)).color(color)
}

/// Validates TrueType / OpenType magic header and reasonable size so corrupt files
/// never panic inside epaint/ab_glyph during theme switching.
pub fn is_valid_font_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 1024 || bytes.len() > 32 * 1024 * 1024 {
        return false;
    }
    matches!(
        &bytes[..4],
        b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"ttcf"
    )
}
