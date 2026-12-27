#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dwm_glass;
mod sha256;
mod win_install;

use eframe::egui_wgpu::{self, wgpu};
use egui::{
    Align, Align2, Color32, Context, CornerRadius, CursorIcon, FontData, FontDefinitions,
    FontFamily, FontId, Frame, Id, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use win_install::{
    APP_NAME, APP_VERSION, ExistingInstall, InstallOptions, cleanup_stale_helpers,
    detect_existing_install, launch_installed_app, restore_setup_backup, run_install,
    run_uninstall, run_uninstaller_cleanup_helper, setup_log, uninstall_target,
};

include!(concat!(env!("OUT_DIR"), "/payload_meta.rs"));
// A `static` avoids duplicating the embedded app bytes across call sites.
static PAYLOAD_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const LOGO_PNG: &[u8] = include_bytes!("../../rc-ui/assets/logo_hd.png");

// Embedded Onest font family (~265 KB total, crisp Cyrillic & Latin matching main app)
const ONEST_REG: &[u8] = include_bytes!("../../rc-ui/assets/fonts/Onest-Regular.ttf");
const ONEST_SEMI: &[u8] = include_bytes!("../../rc-ui/assets/fonts/Onest-SemiBold.ttf");
const ONEST_BOLD: &[u8] = include_bytes!("../../rc-ui/assets/fonts/Onest-Bold.ttf");

const WIN_W: f32 = 560.0;
const WIN_H: f32 = 440.0;
const CARD_W: f32 = 488.0;

// Unified corner radius scale (R_XS, R_SM, R_MD, R_LG)
const R_XS: u8 = 4;
const R_SM: u8 = 6;
const R_MD: u8 = 10;
const R_LG: u8 = 14;

// Calibrated OKLCH Precision Tooling / Obsidian Glass palette (verified via design-craft)
const CANVAS: Color32 = Color32::from_rgb(14, 17, 21);
const SURFACE: Color32 = Color32::from_rgb(21, 25, 29);
const RAISED: Color32 = Color32::from_rgb(30, 34, 38);
const BORDER_HAIR: Color32 = Color32::from_rgb(41, 45, 50);
const BORDER_SUBTLE: Color32 = Color32::from_rgb(52, 56, 62);
const TEXT_MAIN: Color32 = Color32::from_rgb(231, 234, 237);
const TEXT_SEC: Color32 = Color32::from_rgb(177, 181, 187);
const TEXT_MUTED: Color32 = Color32::from_rgb(143, 147, 153);

const ACCENT: Color32 = Color32::from_rgb(252, 89, 20);
const ACCENT_HOVER: Color32 = Color32::from_rgb(255, 124, 80);
const ACCENT_LITE: Color32 = Color32::from_rgb(91, 158, 255);
const ACCENT_ULTRA: Color32 = Color32::from_rgb(78, 194, 134);
const TEXT_ON_ACCENT: Color32 = Color32::from_rgb(17, 18, 20);

const GREEN: Color32 = Color32::from_rgb(90, 188, 122);
const WARNING: Color32 = Color32::from_rgb(229, 168, 58);
const DANGER: Color32 = Color32::from_rgb(242, 109, 105);

fn with_alpha(c: Color32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn lerp_c(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 + (b.r() as f32 - a.r() as f32) * t).round() as u8,
        (a.g() as f32 + (b.g() as f32 - a.g() as f32) * t).round() as u8,
        (a.b() as f32 + (b.b() as f32 - a.b() as f32) * t).round() as u8,
        (a.a() as f32 + (b.a() as f32 - a.a() as f32) * t).round() as u8,
    )
}

fn f_reg(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
fn f_semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
fn f_bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

fn txt_reg(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(f_reg(size)).color(color)
}
fn txt_semi(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(f_semi(size)).color(color)
}
fn txt_bold(s: impl Into<String>, size: f32, color: Color32) -> RichText {
    RichText::new(s).font(f_bold(size)).color(color)
}

fn install_embedded_fonts(ctx: &Context) {
    let mut defs = FontDefinitions::default();
    defs.font_data
        .insert("onest_reg".into(), Arc::new(FontData::from_static(ONEST_REG)));
    defs.font_data.insert(
        "onest_semi".into(),
        Arc::new(FontData::from_static(ONEST_SEMI)),
    );
    defs.font_data.insert(
        "onest_bold".into(),
        Arc::new(FontData::from_static(ONEST_BOLD)),
    );
    if let Some(fam) = defs.families.get_mut(&FontFamily::Proportional) {
        fam.insert(0, "onest_reg".into());
    }
    defs.families.insert(
        FontFamily::Name("semibold".into()),
        vec!["onest_semi".into(), "onest_reg".into()],
    );
    defs.families.insert(
        FontFamily::Name("bold".into()),
        vec!["onest_bold".into(), "onest_reg".into()],
    );
    ctx.set_fonts(defs);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PerfTier {
    Classic,
    Lite,
    UltraLite,
}

impl PerfTier {
    fn tag(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Lite => "lite",
            Self::UltraLite => "ultra-lite",
        }
    }
    fn title(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Lite => "Lite",
            Self::UltraLite => "Ultra-Lite",
        }
    }
    fn accent(self) -> Color32 {
        match self {
            Self::Classic => ACCENT,
            Self::Lite => ACCENT_LITE,
            Self::UltraLite => ACCENT_ULTRA,
        }
    }
    fn specs(self) -> &'static str {
        match self {
            Self::Classic => "60 FPS · 224 px",
            Self::Lite => "30 FPS · 160 px",
            Self::UltraLite => "20 FPS · 64 px",
        }
    }
    fn from_arg(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "classic" => Some(Self::Classic),
            "lite" => Some(Self::Lite),
            "ultra-lite" | "ultralite" | "ultra_lite" => Some(Self::UltraLite),
            _ => None,
        }
    }
}

fn detect_system_ram_gb() -> u64 {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(lp_buffer: *mut MemoryStatusEx) -> i32;
    }
    let mut st = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    if unsafe { GlobalMemoryStatusEx(&mut st) } != 0 {
        (st.ull_total_phys + (512 * 1024 * 1024)) / (1024 * 1024 * 1024)
    } else {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OptionsTab {
    Install,
    Profile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Welcome,
    InstalledMenu,
    Options,
    Installing,
    Done,
    UninstallConfirm,
    Uninstalling,
    UninstallDone,
}

#[derive(Default)]
struct WorkerState {
    progress: f32,
    status: String,
    finished: bool,
    installed_exe: Option<PathBuf>,
    verified_sha: Option<String>,
    warnings: Vec<String>,
    error: Option<String>,
}

struct InstallerApp {
    step: Step,
    options_tab: OptionsTab,
    display_progress: f32,
    started_at: Instant,
    done_at: Option<Instant>,
    existing: Option<ExistingInstall>,
    opts: InstallOptions,
    ram_gb: u64,
    recommended_tier: PerfTier,
    selected_tier: PerfTier,
    profile_explicitly_set: bool,
    launch_after: bool,
    remove_user_data: bool,
    uninstall_dir: PathBuf,
    came_from_installed_menu: bool,
    worker: Arc<Mutex<WorkerState>>,
    logo_img: Option<image::DynamicImage>,
    logo_cache: std::collections::HashMap<(u32, u32), TextureHandle>,
}

impl InstallerApp {
    fn new(cc: &eframe::CreationContext<'_>, uninstall_mode: bool) -> Self {
        setup_log(&format!(
            "[stage:ui_init] Initializing installer window (uninstall_mode={uninstall_mode})"
        ));
        dwm_glass::init_locked_glass_window(cc);
        install_embedded_fonts(&cc.egui_ctx);

        let existing = if uninstall_mode {
            None
        } else {
            detect_existing_install()
        };

        let ram_gb = detect_system_ram_gb();
        let recommended_tier = if ram_gb > 0 && ram_gb <= 4 {
            PerfTier::UltraLite
        } else if ram_gb > 0 && ram_gb <= 8 {
            PerfTier::Lite
        } else {
            PerfTier::Classic
        };

        let mut opts = InstallOptions::default_standard();
        if let Some(ref ex) = existing {
            opts.install_dir = ex.dir.clone();
            opts.portable = ex.portable;
            // Preserve existing user's profile unless explicitly changed in the Options tab.
            opts.initial_profile = None;
        } else {
            opts.initial_profile = Some(recommended_tier.tag().to_string());
        }

        let uninstall_dir = if uninstall_mode {
            uninstall_target().unwrap_or_else(|| opts.install_dir.clone())
        } else if let Some(ref ex) = existing {
            ex.dir.clone()
        } else {
            opts.install_dir.clone()
        };

        let step = if uninstall_mode {
            Step::UninstallConfirm
        } else if existing.is_some() {
            Step::InstalledMenu
        } else {
            Step::Welcome
        };

        Self {
            step,
            options_tab: OptionsTab::Install,
            display_progress: 0.0,
            started_at: Instant::now(),
            done_at: None,
            existing,
            opts,
            ram_gb,
            recommended_tier,
            selected_tier: recommended_tier,
            profile_explicitly_set: false,
            launch_after: true,
            remove_user_data: false,
            uninstall_dir,
            came_from_installed_menu: false,
            worker: Arc::new(Mutex::new(WorkerState::default())),
            logo_img: image::load_from_memory(LOGO_PNG).ok(),
            logo_cache: std::collections::HashMap::new(),
        }
    }

    fn draw_crisp_logo(&mut self, ui: &mut Ui, max_w: f32, max_h: f32) -> Rect {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(max_w, max_h), Sense::hover());
        self.paint_crisp_logo_in(ui, rect);
        rect
    }

    fn paint_crisp_logo_in(&mut self, ui: &mut Ui, rect: Rect) {
        let Some(ref img) = self.logo_img else {
            return;
        };
        let ppp = ui.ctx().pixels_per_point().max(1.0);
        let (sw, sh) = (img.width().max(1), img.height().max(1));
        let phys_w = (rect.width() * ppp).round().max(1.0);
        let phys_h = (rect.height() * ppp).round().max(1.0);
        let scale = (phys_w / sw as f32).min(phys_h / sh as f32);
        let tw = ((sw as f32 * scale).round() as u32).max(8);
        let th = ((sh as f32 * scale).round() as u32).max(6);

        let tex = self
            .logo_cache
            .entry((tw, th))
            .or_insert_with(|| {
                let resized = img
                    .resize_exact(tw, th, image::imageops::FilterType::Lanczos3)
                    .to_rgba8();
                let mut raw = resized.into_raw();
                for px in raw.as_chunks_mut::<4>().0 {
                    if px[3] > 0 {
                        px[0] = 255;
                        px[1] = 255;
                        px[2] = 255;
                    }
                }
                let ci = egui::ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &raw);
                ui.ctx()
                    .load_texture(format!("setup_logo_{tw}x{th}"), ci, TextureOptions::LINEAR)
            })
            .clone();

        let draw_w = tw as f32 / ppp;
        let draw_h = th as f32 / ppp;
        let c = rect.center();
        let min_x = ((c.x - draw_w * 0.5) * ppp).round() / ppp;
        let min_y = ((c.y - draw_h * 0.5) * ppp).round() / ppp;
        let fitted = Rect::from_min_size(Pos2::new(min_x, min_y), Vec2::new(draw_w, draw_h));
        ui.painter().image(
            tex.id(),
            fitted,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    fn draw_hero_logo(&mut self, ui: &mut Ui, height: f32, glow_color: Color32, pulse: f32) {
        let wrap = height * 1.65;
        let (outer, _) = ui.allocate_exact_size(Vec2::new(wrap, height * 1.18), Sense::hover());
        let c = outer.center();
        for (mul, alpha) in [(0.92_f32, 4u8), (0.76, 5), (0.62, 6), (0.48, 8), (0.36, 9)] {
            ui.painter()
                .circle_filled(c, height * mul * pulse, with_alpha(glow_color, alpha));
        }
        let logo_rect = Rect::from_center_size(c, Vec2::new(height * 1.48, height));
        self.paint_crisp_logo_in(ui, logo_rect);
    }

    fn start_install(&mut self) {
        self.display_progress = 0.04;
        self.done_at = None;
        self.step = Step::Installing;
        if self.existing.is_none() || self.profile_explicitly_set {
            self.opts.initial_profile = Some(self.selected_tier.tag().to_string());
        } else {
            self.opts.initial_profile = None;
        }
        let opts = self.opts.clone();
        let worker = self.worker.clone();
        *worker.lock().unwrap_or_else(|e| e.into_inner()) = WorkerState {
            progress: 0.04,
            status: "Подготовка к установке…".to_string(),
            ..Default::default()
        };
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_install(
                    &opts,
                    PAYLOAD_BYTES,
                    PAYLOAD_SHA256,
                    PAYLOAD_RAW_SIZE,
                    |p, msg| {
                        setup_log(&format!("[stage:progress] {:.0}% {msg}", p * 100.0));
                        let mut w = worker.lock().unwrap_or_else(|e| e.into_inner());
                        w.progress = p;
                        w.status = msg.to_string();
                    },
                )
            }));
            let mut w = worker.lock().unwrap_or_else(|e| e.into_inner());
            match outcome {
                Ok(Ok(report)) => {
                    w.progress = 1.0;
                    w.status = "Готово!".to_string();
                    w.installed_exe = Some(report.exe_path);
                    w.verified_sha = Some(report.sha256);
                    w.warnings = report.warnings;
                }
                Ok(Err(e)) => {
                    let msg = format!("{e:#}");
                    setup_log(&format!("[stage:error] GUI install failed: {msg}"));
                    w.error = Some(msg);
                }
                Err(panic_payload) => {
                    let msg = panic_payload
                        .downcast_ref::<&str>()
                        .map(|s| (*s).to_string())
                        .or_else(|| panic_payload.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "Неожиданная ошибка потока установки".to_string());
                    setup_log(&format!("[stage:panic] GUI install panicked: {msg}"));
                    w.error = Some(msg);
                }
            }
            w.finished = true;
        });
    }

    fn start_uninstall(&mut self) {
        self.display_progress = 0.05;
        self.done_at = None;
        self.step = Step::Uninstalling;
        let dir = self.uninstall_dir.clone();
        let rm_data = self.remove_user_data;
        let worker = self.worker.clone();
        *worker.lock().unwrap_or_else(|e| e.into_inner()) = WorkerState {
            progress: 0.05,
            status: "Удаление Rustsound…".to_string(),
            ..Default::default()
        };
        std::thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                run_uninstall(&dir, rm_data, |p, msg| {
                    setup_log(&format!("[stage:uninstall] {:.0}% {msg}", p * 100.0));
                    let mut w = worker.lock().unwrap_or_else(|e| e.into_inner());
                    w.progress = p;
                    w.status = msg.to_string();
                })
            }));
            let mut w = worker.lock().unwrap_or_else(|e| e.into_inner());
            match outcome {
                Ok(Ok(())) => {
                    w.progress = 1.0;
                }
                Ok(Err(e)) => {
                    let msg = format!("{e:#}");
                    setup_log(&format!("[stage:uninstall_error] {msg}"));
                    w.error = Some(msg);
                }
                Err(_) => {
                    setup_log("[stage:uninstall_panic] Unexpected uninstall panic");
                    w.error = Some("Неожиданная ошибка при удалении".to_string());
                }
            }
            w.finished = true;
        });
    }
}

impl eframe::App for InstallerApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, root_ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = root_ui.ctx().clone();

        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = Color32::TRANSPARENT;
        visuals.window_fill = Color32::TRANSPARENT;
        visuals.widgets.inactive.bg_fill = RAISED;
        visuals.widgets.inactive.weak_bg_fill = RAISED;
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(38, 43, 49);
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        ctx.set_visuals(visuals);
        ctx.all_styles_mut(|s| s.interaction.selectable_labels = false);

        // Obsidian Glass backdrop with subtle ambient top glow
        let full_rect = root_ui.max_rect();
        let painter = root_ui.painter();
        let win_cr = CornerRadius::same(R_LG);
        painter.rect_filled(full_rect, win_cr, CANVAS);

        let glow_accent = match self.step {
            Step::UninstallConfirm | Step::Uninstalling => DANGER,
            Step::Done | Step::UninstallDone => {
                if self
                    .worker
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .error
                    .is_some()
                {
                    DANGER
                } else {
                    GREEN
                }
            }
            Step::Options if self.options_tab == OptionsTab::Profile => self.selected_tier.accent(),
            _ => ACCENT,
        };
        let clipped = painter.with_clip_rect(full_rect);
        let orb_pos = Pos2::new(full_rect.center().x, full_rect.top() - 28.0);
        // Smooth 7-step radial falloff so there are zero visible concentric bands.
        for (rad, alpha) in [
            (310.0_f32, 2u8),
            (260.0, 3),
            (215.0, 4),
            (175.0, 4),
            (138.0, 5),
            (102.0, 5),
            (68.0, 6),
        ] {
            clipped.circle_filled(orb_pos, rad, with_alpha(glow_accent, alpha));
        }

        // 1px precision hairline outer border + subtle top bevel
        painter.rect_stroke(
            full_rect.shrink(0.5),
            win_cr,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
            StrokeKind::Inside,
        );
        clipped.rect_filled(
            Rect::from_min_max(
                Pos2::new(full_rect.left() + 48.0, full_rect.top() + 1.0),
                Pos2::new(full_rect.right() - 48.0, full_rect.top() + 2.0),
            ),
            0.0,
            Color32::from_rgba_unmultiplied(255, 255, 255, 18),
        );

        // Frameless minimalist titlebar
        egui::Panel::top("setup_titlebar")
            .exact_size(42.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.inner_margin(Margin::symmetric(16, 0)))
            .show(root_ui, |ui| {
                let top_rect = ui.max_rect();
                let drag = ui.interact(top_rect, Id::unique("setup_drag"), Sense::click_and_drag());
                let mut btn_hit = false;

                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    self.draw_crisp_logo(ui, 24.0, 16.0);
                    ui.label(txt_bold(format!("{APP_NAME} Setup"), 12.5, TEXT_MAIN));
                    Frame::new()
                        .fill(with_alpha(ACCENT, 26))
                        .stroke(Stroke::new(1.0, with_alpha(ACCENT, 80)))
                        .corner_radius(CornerRadius::same(R_SM))
                        .inner_margin(Margin::symmetric(6, 1))
                        .show(ui, |ui| {
                            ui.label(txt_semi(format!("v{APP_VERSION}"), 10.0, lerp_c(ACCENT, Color32::WHITE, 0.35)));
                        });

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        let close = title_icon_btn(
                            ui,
                            "setup_close",
                            true,
                            Color32::from_rgba_unmultiplied(220, 65, 75, 200),
                        );
                        btn_hit |= close.hovered() || close.clicked();
                        if close.clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        let min_btn = title_icon_btn(ui, "setup_min", false, RAISED);
                        btn_hit |= min_btn.hovered() || min_btn.clicked();
                        if min_btn.clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                        }
                    });
                });

                if !btn_hit && drag.drag_started_by(egui::PointerButton::Primary) {
                    ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }
            });

        egui::CentralPanel::default()
            .frame(Frame::NONE.inner_margin(Margin::symmetric(36, 4)))
            .show(root_ui, |ui| match self.step {
                Step::Welcome => self.ui_welcome(ui),
                Step::InstalledMenu => self.ui_installed_menu(ui),
                Step::Options => self.ui_options(ui),
                Step::Installing => self.ui_installing(ui),
                Step::Done => self.ui_done(ui, &ctx),
                Step::UninstallConfirm => self.ui_uninstall_confirm(ui),
                Step::Uninstalling => self.ui_uninstalling(ui),
                Step::UninstallDone => self.ui_uninstall_done(ui, &ctx),
            });

        if matches!(self.step, Step::Installing | Step::Uninstalling)
            || self
                .done_at
                .is_some_and(|t| t.elapsed().as_secs_f32() < 0.7)
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}

impl InstallerApp {
    fn ui_welcome(&mut self, ui: &mut Ui) {
        let size_mb = PAYLOAD_RAW_SIZE as f64 / (1024.0 * 1024.0);
        let t = self.started_at.elapsed().as_secs_f32();
        let pulse = 1.0 + 0.03 * (t * 2.0).sin();

        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            self.draw_hero_logo(ui, 58.0, ACCENT, pulse);
            ui.add_space(8.0);

            ui.label(txt_bold("Rustsound", 27.0, TEXT_MAIN));
            ui.add_space(3.0);
            ui.label(txt_reg(
                "Нативный клиент SoundCloud · Без рекламы и VPN",
                12.5,
                TEXT_SEC,
            ));

            ui.add_space(14.0);
            // Feature trust pills
            ui.horizontal(|ui| {
                let chip_text_3 = if HAS_PAYLOAD {
                    format!("{size_mb:.1} МБ · SHA-256")
                } else {
                    "Нет payload".to_string()
                };
                let w1 = ui
                    .painter()
                    .layout_no_wrap("Без рекламы".to_string(), f_semi(11.0), TEXT_SEC)
                    .size()
                    .x
                    + 32.0;
                let w2 = ui
                    .painter()
                    .layout_no_wrap("Встроенный обход".to_string(), f_semi(11.0), TEXT_SEC)
                    .size()
                    .x
                    + 32.0;
                let w3 = ui
                    .painter()
                    .layout_no_wrap(chip_text_3.clone(), f_semi(11.0), TEXT_SEC)
                    .size()
                    .x
                    + 32.0;
                let total_w = w1 + w2 + w3 + 16.0;
                ui.add_space(((ui.available_width() - total_w) * 0.5).max(0.0));
                ui.spacing_mut().item_spacing.x = 8.0;
                trust_chip(ui, "Без рекламы", ACCENT);
                trust_chip(ui, "Встроенный обход", ACCENT_LITE);
                trust_chip(
                    ui,
                    &chip_text_3,
                    if HAS_PAYLOAD { GREEN } else { DANGER },
                );
            });

            ui.add_space(18.0);

            // Unified info card: install path + detected performance profile
            glass_card(ui, CARD_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(txt_reg("Папка установки", 11.5, TEXT_MUTED));
                    let mode_lbl = if self.opts.portable {
                        "Portable"
                    } else {
                        "Стандартная"
                    };
                    ui.label(txt_semi(format!("·  {mode_lbl}"), 11.0, TEXT_SEC));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_btn(ui, "Изменить", ACCENT).clicked() {
                            self.came_from_installed_menu = false;
                            self.options_tab = OptionsTab::Install;
                            self.step = Step::Options;
                        }
                    });
                });
                ui.add_space(2.0);
                ui.add(
                    egui::Label::new(txt_semi(
                        shorten_path(&self.opts.install_dir, 54),
                        12.5,
                        TEXT_MAIN,
                    ))
                    .truncate(),
                );

                ui.add_space(10.0);
                hairline_divider(ui, CARD_W - 32.0);
                ui.add_space(10.0);

                ui.horizontal(|ui| {
                    let (dr, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter()
                        .circle_filled(dr.center(), 4.0, self.selected_tier.accent());
                    let ram_tail = if self.ram_gb > 0 {
                        format!(" · {} ГБ RAM", self.ram_gb)
                    } else {
                        String::new()
                    };
                    ui.label(txt_semi(
                        format!("Режим: {}", self.selected_tier.title()),
                        12.0,
                        TEXT_MAIN,
                    ));
                    ui.label(txt_reg(
                        format!("({}{ram_tail})", self.selected_tier.specs()),
                        11.0,
                        TEXT_MUTED,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_btn(ui, "Выбрать", self.selected_tier.accent()).clicked() {
                            self.came_from_installed_menu = false;
                            self.options_tab = OptionsTab::Profile;
                            self.step = Step::Options;
                        }
                    });
                });
            });

            ui.add_space(22.0);
            ui.allocate_ui_with_layout(
                Vec2::new(CARD_W, 44.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let sec_w = 148.0;
                    if secondary_btn(ui, "Параметры", Vec2::new(sec_w, 44.0)).clicked() {
                        self.came_from_installed_menu = false;
                        self.options_tab = OptionsTab::Install;
                        self.step = Step::Options;
                    }
                    ui.add_space(12.0);
                    let cta_w = CARD_W - sec_w - 12.0;
                    if primary_btn(ui, "Установить Rustsound", Vec2::new(cta_w, 44.0)).clicked() {
                        self.start_install();
                    }
                },
            );
            ui.add_space(10.0);
            ui.label(txt_reg(
                "Режим ПК и тему оформления можно изменить в любой момент в Настройках",
                11.0,
                TEXT_MUTED,
            ));
        });
    }

    fn ui_installed_menu(&mut self, ui: &mut Ui) {
        let ex_ver = self
            .existing
            .as_ref()
            .and_then(|e| e.version.clone())
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| "?".to_string());
        let is_upgrade = ex_ver != "?" && ex_ver != APP_VERSION;
        let heading = if is_upgrade {
            "Доступно обновление"
        } else {
            "Rustsound уже установлен"
        };
        let cta_lbl = if is_upgrade {
            format!("Обновить до v{APP_VERSION}")
        } else {
            "Переустановить".to_string()
        };

        ui.vertical_centered(|ui| {
            ui.add_space(14.0);
            self.draw_hero_logo(ui, 58.0, ACCENT, 1.0);
            ui.add_space(10.0);

            ui.label(txt_bold(heading, 24.0, TEXT_MAIN));
            ui.add_space(8.0);

            // Tight centered version comparison pill (never stretches full row width)
            let pill_text_old = format!("v{ex_ver}");
            let pill_text_new = format!("v{APP_VERSION}");
            let pill_suffix = if is_upgrade {
                ""
            } else {
                "  ·  актуальная версия"
            };
            let g_old = ui
                .painter()
                .layout_no_wrap(pill_text_old, f_semi(12.0), TEXT_SEC);
            let g_arr = if is_upgrade {
                Some(
                    ui.painter()
                        .layout_no_wrap("→".to_string(), f_bold(12.0), ACCENT),
                )
            } else {
                None
            };
            let g_new = if is_upgrade {
                Some(ui.painter().layout_no_wrap(pill_text_new, f_bold(12.0), ACCENT))
            } else {
                Some(
                    ui.painter()
                        .layout_no_wrap(pill_suffix.to_string(), f_reg(11.5), TEXT_MUTED),
                )
            };
            let gap = if is_upgrade { 7.0 } else { 0.0 };
            let inner_w = g_old.size().x
                + g_arr.as_ref().map_or(0.0, |g| gap + g.size().x)
                + g_new.as_ref().map_or(0.0, |g| gap + g.size().x);
            let (pill_r, _) =
                ui.allocate_exact_size(Vec2::new(inner_w + 26.0, 26.0), Sense::hover());
            let pill_border = if is_upgrade {
                with_alpha(ACCENT, 95)
            } else {
                BORDER_HAIR
            };
            ui.painter().rect(
                pill_r,
                CornerRadius::same(R_MD),
                SURFACE,
                Stroke::new(1.0, pill_border),
                StrokeKind::Inside,
            );
            let mut x = pill_r.left() + 13.0;
            let cy = pill_r.center().y;
            let w_old = g_old.size().x;
            ui.painter()
                .galley(Pos2::new(x, cy - g_old.size().y * 0.5), g_old, TEXT_SEC);
            x += w_old;
            if let Some(ga) = g_arr {
                x += gap;
                let wa = ga.size().x;
                ui.painter()
                    .galley(Pos2::new(x, cy - ga.size().y * 0.5), ga, ACCENT);
                x += wa;
            }
            if let Some(gn) = g_new {
                x += gap;
                let col = if is_upgrade { ACCENT } else { TEXT_MUTED };
                ui.painter()
                    .galley(Pos2::new(x, cy - gn.size().y * 0.5), gn, col);
            }

            ui.add_space(20.0);

            glass_card(ui, CARD_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(txt_reg("Папка установки", 11.5, TEXT_MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_btn(ui, "Параметры", ACCENT).clicked() {
                            self.came_from_installed_menu = true;
                            self.options_tab = OptionsTab::Install;
                            self.step = Step::Options;
                        }
                    });
                });
                ui.add_space(3.0);
                ui.add(
                    egui::Label::new(txt_semi(
                        shorten_path(&self.opts.install_dir, 54),
                        12.5,
                        TEXT_MAIN,
                    ))
                    .truncate(),
                );
                ui.add_space(10.0);
                hairline_divider(ui, CARD_W - 32.0);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let (cr, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    draw_check_glyph(ui.painter(), cr, GREEN, 1.8);
                    ui.label(txt_reg(
                        "Треки, токены, лайки и настройки сохранятся",
                        11.5,
                        TEXT_SEC,
                    ));
                });
            });

            ui.add_space(22.0);

            ui.allocate_ui_with_layout(
                Vec2::new(CARD_W, 44.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let del_w = 152.0;
                    if danger_glass_btn(ui, "Удалить", Vec2::new(del_w, 44.0)).clicked() {
                        self.came_from_installed_menu = true;
                        self.uninstall_dir = self.opts.install_dir.clone();
                        self.step = Step::UninstallConfirm;
                    }
                    ui.add_space(12.0);
                    let cta_w = CARD_W - del_w - 12.0;
                    if primary_btn(ui, &cta_lbl, Vec2::new(cta_w, 44.0)).clicked() {
                        self.start_install();
                    }
                },
            );
        });
    }

    fn ui_options(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(4.0);
            ui.allocate_ui_with_layout(
                Vec2::new(CARD_W, 382.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(txt_bold("Параметры", 20.0, TEXT_MAIN));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            // Sleek 2-tab pill switcher
                            Frame::new()
                                .fill(SURFACE)
                                .stroke(Stroke::new(1.0, BORDER_HAIR))
                                .corner_radius(CornerRadius::same(R_MD))
                                .inner_margin(Margin::same(3))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 3.0;
                                        if tab_pill(
                                            ui,
                                            "Режим ПК",
                                            self.options_tab == OptionsTab::Profile,
                                            self.selected_tier.accent(),
                                        )
                                        .clicked()
                                        {
                                            self.options_tab = OptionsTab::Profile;
                                        }
                                        if tab_pill(
                                            ui,
                                            "Установка",
                                            self.options_tab == OptionsTab::Install,
                                            ACCENT,
                                        )
                                        .clicked()
                                        {
                                            self.options_tab = OptionsTab::Install;
                                        }
                                    });
                                });
                        });
                    });

                    ui.add_space(14.0);

                    match self.options_tab {
                        OptionsTab::Install => {
                            // Segmented mode toggle
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                let w = (CARD_W - 10.0) * 0.5;
                                if mode_chip(
                                    ui,
                                    "Стандартная",
                                    "В %LOCALAPPDATA% + ярлыки",
                                    !self.opts.portable,
                                    w,
                                )
                                .clicked()
                                {
                                    self.opts.portable = false;
                                }
                                if mode_chip(
                                    ui,
                                    "Portable",
                                    "Всё в одной папке data/",
                                    self.opts.portable,
                                    w,
                                )
                                .clicked()
                                {
                                    self.opts.portable = true;
                                }
                            });

                            ui.add_space(14.0);
                            ui.label(txt_semi("Папка установки", 11.5, TEXT_MUTED));
                            ui.add_space(5.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                Frame::new()
                                    .fill(SURFACE)
                                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                                    .corner_radius(CornerRadius::same(R_MD))
                                    .inner_margin(Margin::symmetric(12, 8))
                                    .show(ui, |ui| {
                                        let mut path_str =
                                            self.opts.install_dir.display().to_string();
                                        let resp = ui.add(
                                            egui::TextEdit::singleline(&mut path_str)
                                                .frame(Frame::NONE)
                                                .font(f_reg(12.5))
                                                .text_color(TEXT_MAIN)
                                                .desired_width(CARD_W - 126.0),
                                        );
                                        if resp.changed() {
                                            self.opts.install_dir = PathBuf::from(path_str);
                                        }
                                    });
                                if secondary_btn(ui, "Обзор…", Vec2::new(92.0, 35.0)).clicked()
                                    && let Some(dir) = rfd::FileDialog::new().pick_folder()
                                {
                                    self.opts.install_dir = dir;
                                }
                            });

                            ui.add_space(14.0);
                            glass_card(ui, CARD_W, |ui| {
                                toggle_row(
                                    ui,
                                    "opt_desk",
                                    "Ярлык на Рабочем столе",
                                    &mut self.opts.desktop_shortcut,
                                    ACCENT,
                                );
                                if !self.opts.portable {
                                    ui.add_space(9.0);
                                    hairline_divider(ui, CARD_W - 32.0);
                                    ui.add_space(9.0);
                                    toggle_row(
                                        ui,
                                        "opt_sm",
                                        "Ярлык в меню Пуск",
                                        &mut self.opts.start_menu_shortcut,
                                        ACCENT,
                                    );
                                    ui.add_space(9.0);
                                    hairline_divider(ui, CARD_W - 32.0);
                                    ui.add_space(9.0);
                                    toggle_row(
                                        ui,
                                        "opt_auto",
                                        "Автозапуск с Windows",
                                        &mut self.opts.autostart,
                                        ACCENT,
                                    );
                                }
                            });
                            ui.add_space(if self.opts.portable { 92.0 } else { 20.0 });
                        }
                        OptionsTab::Profile => {
                            let hint = if self.ram_gb > 0 {
                                format!(
                                    "Обнаружено {} ГБ RAM — выбран оптимальный стартовый режим. Можно сменить позже.",
                                    self.ram_gb
                                )
                            } else {
                                "Выберите стартовый режим работы Rustsound (можно сменить в Настройках)."
                                    .to_string()
                            };
                            ui.label(txt_reg(hint, 11.5, TEXT_SEC));
                            ui.add_space(12.0);

                            let gap = 10.0;
                            let cw = (CARD_W - gap * 2.0) / 3.0;
                            let cards = [
                                (
                                    PerfTier::Classic,
                                    "Макс. графика",
                                    ["60 FPS", "224 px"],
                                    [("Графика", 1.0_f32), ("Скорость", 1.0), ("Экономия", 0.45)],
                                    "Стекло Acrylic и живая волна",
                                ),
                                (
                                    PerfTier::Lite,
                                    "Для слабого ПК",
                                    ["30 FPS", "160 px"],
                                    [("Графика", 0.62), ("Скорость", 0.68), ("Экономия", 0.78)],
                                    "Без тяжёлых шейдеров и blur",
                                ),
                                (
                                    PerfTier::UltraLite,
                                    "Минимум ОЗУ",
                                    ["20 FPS", "64 px"],
                                    [("Графика", 0.30), ("Скорость", 0.45), ("Экономия", 1.0)],
                                    "Плоский UI, мгновенный старт",
                                ),
                            ];

                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = gap;
                                for (tier, sub, chips, meters, footer) in cards {
                                    let active = self.selected_tier == tier;
                                    let rec = self.recommended_tier == tier;
                                    if installer_tier_card(
                                        ui, cw, tier, sub, &chips, meters, footer, active, rec,
                                    ) {
                                        self.selected_tier = tier;
                                        self.profile_explicitly_set = true;
                                        self.opts.initial_profile = Some(tier.tag().to_string());
                                    }
                                }
                            });
                            ui.add_space(16.0);
                            if self.existing.is_some() && !self.profile_explicitly_set {
                                ui.label(txt_reg(
                                    "При обновлении текущий профиль сохранится, пока вы не выберете карточку выше.",
                                    11.0,
                                    TEXT_MUTED,
                                ));
                            } else {
                                ui.label(txt_reg(
                                    format!(
                                        "Будет применено при первом запуске: {} ({})",
                                        self.selected_tier.title(),
                                        self.selected_tier.specs()
                                    ),
                                    11.0,
                                    TEXT_SEC,
                                ));
                            }
                            ui.add_space(18.0);
                        }
                    }

                    ui.horizontal(|ui| {
                        if secondary_btn(ui, "←  Назад", Vec2::new(124.0, 42.0)).clicked() {
                            self.step = if self.came_from_installed_menu {
                                Step::InstalledMenu
                            } else {
                                Step::Welcome
                            };
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let go_lbl = if self.existing.is_some() {
                                "Переустановить"
                            } else {
                                "Установить"
                            };
                            if primary_btn(ui, go_lbl, Vec2::new(186.0, 42.0)).clicked() {
                                self.start_install();
                            }
                        });
                    });
                },
            );
        });
    }

    fn ui_installing(&mut self, ui: &mut Ui) {
        let (target_prog, status, finished) = {
            let w = self.worker.lock().unwrap_or_else(|e| e.into_inner());
            (w.progress, w.status.clone(), w.finished)
        };
        let t = self.started_at.elapsed().as_secs_f32();
        self.display_progress += (target_prog - self.display_progress) * 0.16;
        if finished {
            self.display_progress = 1.0;
            self.done_at = Some(Instant::now());
            ui.ctx().request_repaint();
            self.step = Step::Done;
            return;
        }

        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            // Logo wrapped with rotating subtle arc
            let (ring_r, _) = ui.allocate_exact_size(Vec2::splat(76.0), Sense::hover());
            let c = ring_r.center();
            draw_spinner_arc(ui.painter(), c, 34.0, 2.5, t, ACCENT);
            self.paint_crisp_logo_in(ui, Rect::from_center_size(c, Vec2::new(40.0, 27.0)));

            ui.add_space(12.0);
            ui.label(txt_bold("Установка Rustsound…", 20.0, TEXT_MAIN));
            ui.add_space(4.0);
            ui.label(txt_reg(&status, 12.5, TEXT_SEC));
            ui.add_space(16.0);

            draw_progress_bar(ui, CARD_W - 24.0, self.display_progress, t, ACCENT);
            ui.add_space(6.0);
            ui.label(txt_semi(
                format!("{:.0}%", self.display_progress * 100.0),
                12.5,
                ACCENT,
            ));

            ui.add_space(16.0);
            // 4-step live checklist
            glass_card(ui, CARD_W, |ui| {
                let stages = [
                    (0.12_f32, "Подготовка папки и резервная копия"),
                    (0.18, "Распаковка rustsound.exe и проверка SHA-256"),
                    (0.76, "Регистрация приложения и профиля"),
                    (0.90, "Создание ярлыков и завершение"),
                ];
                for (idx, (threshold, label)) in stages.iter().enumerate() {
                    let next_th = stages.get(idx + 1).map_or(1.01, |(n, _)| *n);
                    let done = target_prog >= next_th;
                    let active = !done && target_prog >= *threshold;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        if done {
                            ui.painter().circle_filled(ir.center(), 7.5, with_alpha(GREEN, 38));
                            draw_check_glyph(ui.painter(), ir.shrink(2.0), GREEN, 1.8);
                        } else if active {
                            ui.painter().circle_filled(ir.center(), 5.0, ACCENT);
                        } else {
                            ui.painter()
                                .circle_stroke(ir.center(), 5.5, Stroke::new(1.2, BORDER_SUBTLE));
                        }
                        let col = if done {
                            TEXT_MAIN
                        } else if active {
                            lerp_c(ACCENT, Color32::WHITE, 0.35)
                        } else {
                            TEXT_MUTED
                        };
                        ui.label(if active {
                            txt_semi(*label, 12.0, col)
                        } else {
                            txt_reg(*label, 12.0, col)
                        });
                    });
                    if idx + 1 < stages.len() {
                        ui.add_space(6.0);
                    }
                }
            });
        });
    }

    fn ui_done(&mut self, ui: &mut Ui, ctx: &Context) {
        let (err, exe, sha, warnings) = {
            let w = self.worker.lock().unwrap_or_else(|e| e.into_inner());
            (
                w.error.clone(),
                w.installed_exe.clone(),
                w.verified_sha.clone(),
                w.warnings.clone(),
            )
        };
        let pop_t = self
            .done_at
            .map_or(1.0, |t| (t.elapsed().as_secs_f32() / 0.45).clamp(0.0, 1.0));
        let pop = 1.0 - (1.0 - pop_t).powi(3);

        ui.vertical_centered(|ui| {
            if let Some(e) = err {
                ui.add_space(38.0);
                let (badge_r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                ui.painter()
                    .circle_filled(badge_r.center(), 25.0, with_alpha(DANGER, 26));
                ui.painter()
                    .circle_stroke(badge_r.center(), 25.0, Stroke::new(1.5, DANGER));
                draw_close_glyph(ui.painter(), badge_r.shrink(16.0), DANGER, 2.0);
                ui.add_space(12.0);
                ui.label(txt_bold("Ошибка установки", 21.0, DANGER));
                ui.add_space(12.0);
                glass_card(ui, CARD_W, |ui| {
                    ui.label(txt_reg(e, 12.0, TEXT_MAIN));
                    ui.add_space(6.0);
                    ui.label(txt_reg(
                        shorten_path(&self.opts.install_dir, 56),
                        11.0,
                        TEXT_MUTED,
                    ));
                    ui.label(txt_reg(
                        "Закройте Rustsound и проверьте права доступа к папке.",
                        11.0,
                        TEXT_SEC,
                    ));
                });
                ui.add_space(20.0);
                if secondary_btn(ui, "←  Назад", Vec2::new(150.0, 42.0)).clicked() {
                    self.step = Step::Options;
                }
            } else {
                ui.add_space(14.0);
                let (badge_r, _) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::hover());
                let rad = 26.0 * (0.72 + 0.28 * pop);
                ui.painter()
                    .circle_filled(badge_r.center(), rad + 8.0, with_alpha(GREEN, 16));
                ui.painter()
                    .circle_filled(badge_r.center(), rad, with_alpha(GREEN, 32));
                ui.painter()
                    .circle_stroke(badge_r.center(), rad, Stroke::new(1.5, GREEN));
                draw_check_glyph(ui.painter(), badge_r.shrink(15.0), GREEN, 2.4);

                ui.add_space(10.0);
                ui.label(txt_bold(
                    format!("Rustsound v{APP_VERSION} установлен"),
                    22.0,
                    TEXT_MAIN,
                ));
                ui.add_space(14.0);

                glass_card(ui, CARD_W, |ui| {
                    ui.add(
                        egui::Label::new(txt_semi(
                            shorten_path(&self.opts.install_dir, 54),
                            12.0,
                            TEXT_MAIN,
                        ))
                        .truncate(),
                    );
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if let Some(hash) = sha {
                            let short_hash = &hash[..hash.len().min(20)];
                            ui.label(txt_semi(
                                format!("SHA-256: {short_hash}…"),
                                10.5,
                                GREEN,
                            ));
                        }
                        if self.opts.initial_profile.is_some() {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(txt_semi(
                                    format!("Режим: {}", self.selected_tier.title()),
                                    10.5,
                                    self.selected_tier.accent(),
                                ));
                            });
                        }
                    });

                    ui.add_space(10.0);
                    hairline_divider(ui, CARD_W - 32.0);
                    ui.add_space(8.0);
                    ui.label(txt_semi("Что нового в 1.4.0", 11.5, TEXT_MAIN));
                    ui.add_space(3.0);
                    ui.label(txt_reg(
                        "• Каскадный откат GPU, очищенные логи и обход zapret 2.0 (user-space + winws2)",
                        11.0,
                        TEXT_SEC,
                    ));
                    ui.label(txt_reg(
                        "• Скачивание плейлистов целиком, поиск/импорт из VK и фикс входа через Google",
                        11.0,
                        TEXT_SEC,
                    ));

                    if !warnings.is_empty() {
                        ui.add_space(6.0);
                        for warn in &warnings {
                            ui.label(txt_reg(format!("! {warn}"), 10.5, WARNING));
                        }
                    }
                });

                ui.add_space(14.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(CARD_W, 44.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        toggle_switch(ui, "done_launch_tog", &mut self.launch_after, ACCENT);
                        ui.add_space(8.0);
                        ui.label(txt_reg("Запустить сразу", 12.5, TEXT_SEC));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let btn_lbl = if self.launch_after {
                                "Запустить"
                            } else {
                                "Готово"
                            };
                            if primary_btn(ui, btn_lbl, Vec2::new(190.0, 44.0)).clicked() {
                                if self.launch_after
                                    && let Some(p) = exe
                                {
                                    launch_installed_app(&p);
                                }
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        });
                    },
                );
            }
        });
    }

    fn ui_uninstall_confirm(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            self.draw_hero_logo(ui, 54.0, DANGER, 1.0);
            ui.add_space(12.0);
            ui.label(txt_bold("Удаление Rustsound", 23.0, TEXT_MAIN));
            ui.add_space(4.0);
            ui.label(txt_reg(
                shorten_path(&self.uninstall_dir, 54),
                12.0,
                TEXT_MUTED,
            ));
            ui.add_space(22.0);

            glass_card(ui, CARD_W, |ui| {
                toggle_row(
                    ui,
                    "uninst_purge",
                    "Удалить настройки, кэш и токены (%APPDATA%\\Rustsound)",
                    &mut self.remove_user_data,
                    DANGER,
                );
                ui.add_space(6.0);
                ui.label(txt_reg(
                    "Если оставить выключенным, при повторной установке всё сохранится.",
                    11.0,
                    TEXT_MUTED,
                ));
            });

            ui.add_space(28.0);
            ui.allocate_ui_with_layout(
                Vec2::new(CARD_W, 44.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let btn_w = (CARD_W - 12.0) * 0.5;
                    let back_lbl = if self.came_from_installed_menu {
                        "←  Назад"
                    } else {
                        "Отмена"
                    };
                    if secondary_btn(ui, back_lbl, Vec2::new(btn_w, 44.0)).clicked() {
                        if self.came_from_installed_menu {
                            self.step = Step::InstalledMenu;
                        } else {
                            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                    ui.add_space(12.0);
                    if danger_solid_btn(ui, "Удалить Rustsound", Vec2::new(btn_w, 44.0)).clicked() {
                        self.start_uninstall();
                    }
                },
            );
        });
    }

    fn ui_uninstalling(&mut self, ui: &mut Ui) {
        let (prog, status, finished) = {
            let w = self.worker.lock().unwrap_or_else(|e| e.into_inner());
            (w.progress, w.status.clone(), w.finished)
        };
        let t = self.started_at.elapsed().as_secs_f32();
        self.display_progress += (prog - self.display_progress) * 0.18;
        if finished {
            self.done_at = Some(Instant::now());
            self.step = Step::UninstallDone;
            return;
        }
        ui.vertical_centered(|ui| {
            ui.add_space(104.0);
            let (ring_r, _) = ui.allocate_exact_size(Vec2::splat(62.0), Sense::hover());
            draw_spinner_arc(ui.painter(), ring_r.center(), 26.0, 2.5, t, DANGER);
            ui.add_space(16.0);
            ui.label(txt_bold(&status, 16.0, TEXT_MAIN));
            ui.add_space(18.0);
            draw_progress_bar(ui, CARD_W - 40.0, self.display_progress, t, DANGER);
        });
    }

    fn ui_uninstall_done(&mut self, ui: &mut Ui, ctx: &Context) {
        let err = self
            .worker
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .error
            .clone();
        ui.vertical_centered(|ui| {
            if let Some(e) = err {
                ui.add_space(56.0);
                ui.label(txt_bold("Ошибка удаления", 21.0, DANGER));
                ui.add_space(12.0);
                glass_card(ui, CARD_W, |ui| {
                    ui.label(txt_reg(e, 12.0, TEXT_MAIN));
                });
                ui.add_space(22.0);
                if primary_btn(ui, "Закрыть", Vec2::new(180.0, 42.0)).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            } else {
                ui.add_space(92.0);
                let (badge_r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                ui.painter()
                    .circle_filled(badge_r.center(), 25.0, with_alpha(GREEN, 28));
                ui.painter()
                    .circle_stroke(badge_r.center(), 25.0, Stroke::new(1.5, GREEN));
                draw_check_glyph(ui.painter(), badge_r.shrink(14.0), GREEN, 2.2);
                ui.add_space(12.0);
                ui.label(txt_bold("Rustsound удалён", 22.0, TEXT_MAIN));
                ui.add_space(6.0);
                ui.label(txt_reg("Файлы и ярлыки очищены.", 12.5, TEXT_SEC));
                ui.add_space(24.0);
                if primary_btn(ui, "Закрыть", Vec2::new(180.0, 42.0)).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        });
    }
}

fn shorten_path(path: &std::path::Path, max_chars: usize) -> String {
    let s = path.display().to_string();
    let count = s.chars().count();
    if count <= max_chars {
        return s;
    }
    let tail: String = s
        .chars()
        .skip(count.saturating_sub(max_chars.saturating_sub(3)))
        .collect();
    format!("…{tail}")
}

fn hairline_divider(ui: &mut Ui, width: f32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(width, 1.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, BORDER_HAIR);
}

fn glass_card(ui: &mut Ui, width: f32, add_contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0, BORDER_HAIR))
        .corner_radius(CornerRadius::same(R_LG))
        .inner_margin(Margin::symmetric(16, 13))
        .show(ui, |ui| {
            ui.set_width(width - 32.0);
            add_contents(ui);
        });
}

fn trust_chip(ui: &mut Ui, label: &str, dot_color: Color32) {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), f_semi(11.0), TEXT_SEC);
    let size = Vec2::new(galley.size().x + 32.0, 24.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect(
        rect,
        CornerRadius::same(R_LG),
        SURFACE,
        Stroke::new(1.0, BORDER_HAIR),
        StrokeKind::Inside,
    );
    ui.painter()
        .circle_filled(Pos2::new(rect.left() + 12.0, rect.center().y), 3.0, dot_color);
    ui.painter().galley(
        Pos2::new(rect.left() + 21.0, rect.center().y - galley.size().y * 0.5),
        galley,
        TEXT_SEC,
    );
}

fn draw_progress_bar(ui: &mut Ui, width: f32, frac: f32, elapsed: f32, accent: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 8.0), Sense::hover());
    let cr = CornerRadius::same(R_XS);
    let p = ui.painter();
    p.rect_filled(rect, cr, RAISED);
    p.rect_stroke(rect, cr, Stroke::new(1.0, BORDER_HAIR), StrokeKind::Inside);

    let fill_w = (rect.width() * frac.clamp(0.02, 1.0)).max(10.0);
    let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
    p.rect_filled(fill_rect.expand(2.5), CornerRadius::same(R_SM), with_alpha(accent, 34));
    p.rect_filled(fill_rect, cr, accent);

    // Subtle moving shimmer highlight inside the filled segment
    let clip = p.with_clip_rect(fill_rect);
    let cycle = (elapsed * 0.9).fract();
    let sx = fill_rect.left() - 56.0 + (fill_rect.width() + 112.0) * cycle;
    clip.rect_filled(
        Rect::from_min_size(Pos2::new(sx, fill_rect.top()), Vec2::new(44.0, fill_rect.height())),
        cr,
        Color32::from_rgba_unmultiplied(255, 255, 255, 76),
    );
}

fn draw_spinner_arc(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    stroke_w: f32,
    elapsed: f32,
    accent: Color32,
) {
    painter.circle_stroke(center, radius, Stroke::new(stroke_w, BORDER_HAIR));
    let head = elapsed * std::f32::consts::TAU * 1.05 - std::f32::consts::FRAC_PI_2;
    let arc_len = (120.0_f32 + 50.0 * (elapsed * 2.0).sin()).to_radians();
    let tail = head - arc_len;
    const SEGS: usize = 24;
    for i in 0..SEGS {
        let t0 = i as f32 / SEGS as f32;
        let t1 = (i + 1) as f32 / SEGS as f32;
        let a0 = tail + arc_len * t0;
        let a1 = tail + arc_len * t1;
        let p0 = Pos2::new(center.x + radius * a0.cos(), center.y + radius * a0.sin());
        let p1 = Pos2::new(center.x + radius * a1.cos(), center.y + radius * a1.sin());
        let col = lerp_c(accent, Color32::WHITE, t1 * 0.55);
        painter.line_segment(
            [p0, p1],
            Stroke::new(stroke_w, with_alpha(col, (40.0 + 215.0 * t1) as u8)),
        );
    }
}

fn draw_check_glyph(painter: &egui::Painter, rect: Rect, color: Color32, width: f32) {
    let p1 = Pos2::new(rect.left() + rect.width() * 0.14, rect.top() + rect.height() * 0.54);
    let p2 = Pos2::new(rect.left() + rect.width() * 0.42, rect.top() + rect.height() * 0.82);
    let p3 = Pos2::new(rect.left() + rect.width() * 0.88, rect.top() + rect.height() * 0.22);
    painter.line_segment([p1, p2], Stroke::new(width, color));
    painter.line_segment([p2, p3], Stroke::new(width, color));
}

fn draw_close_glyph(painter: &egui::Painter, rect: Rect, color: Color32, width: f32) {
    painter.line_segment([rect.left_top(), rect.right_bottom()], Stroke::new(width, color));
    painter.line_segment([rect.right_top(), rect.left_bottom()], Stroke::new(width, color));
}

fn toggle_switch(ui: &mut Ui, id_salt: &str, on: &mut bool, accent: Color32) -> bool {
    let size = Vec2::new(36.0, 20.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let mut changed = false;
    if resp.clicked() {
        *on = !*on;
        changed = true;
    }
    let t = ui
        .ctx()
        .animate_bool_responsive(ui.make_persistent_id(id_salt), *on);
    let bg = lerp_c(RAISED, accent, t);
    let border = lerp_c(BORDER_SUBTLE, accent, t);
    let p = ui.painter();
    p.rect(
        rect,
        CornerRadius::same(R_MD),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let kx = rect.left() + 10.0 + t * (rect.width() - 20.0);
    let knob_col = lerp_c(TEXT_SEC, TEXT_ON_ACCENT, t);
    p.circle_filled(Pos2::new(kx, rect.center().y), 7.0, knob_col);
    resp.on_hover_cursor(CursorIcon::PointingHand);
    changed
}

fn toggle_row(ui: &mut Ui, id_salt: &str, label: &str, on: &mut bool, accent: Color32) {
    ui.horizontal(|ui| {
        ui.label(txt_reg(label, 12.5, TEXT_MAIN));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            toggle_switch(ui, id_salt, on, accent);
        });
    });
}

fn link_btn(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(egui::Button::new(txt_semi(text, 11.5, color)).frame(false))
        .on_hover_cursor(CursorIcon::PointingHand)
}

fn tab_pill(ui: &mut Ui, label: &str, active: bool, accent: Color32) -> egui::Response {
    let fill = if active {
        with_alpha(accent, 34)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, with_alpha(accent, 110))
    } else {
        Stroke::NONE
    };
    ui.add(
        egui::Button::new(txt_semi(label, 11.5, if active { TEXT_MAIN } else { TEXT_SEC }))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(R_SM))
            .min_size(Vec2::new(86.0, 26.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn mode_chip(ui: &mut Ui, title: &str, desc: &str, active: bool, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 54.0), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    let fill = if active {
        lerp_c(RAISED, ACCENT, 0.14)
    } else if hovered {
        RAISED
    } else {
        SURFACE
    };
    let stroke = if active {
        Stroke::new(1.5, ACCENT)
    } else {
        Stroke::new(1.0, if hovered { BORDER_SUBTLE } else { BORDER_HAIR })
    };
    p.rect(rect, CornerRadius::same(R_MD), fill, stroke, StrokeKind::Inside);

    let cr = Pos2::new(rect.right() - 18.0, rect.top() + 18.0);
    if active {
        p.circle_filled(cr, 8.0, ACCENT);
        draw_check_glyph(p, Rect::from_center_size(cr, Vec2::splat(9.0)), TEXT_ON_ACCENT, 1.8);
    } else {
        p.circle_stroke(cr, 7.5, Stroke::new(1.2, BORDER_SUBTLE));
    }

    p.text(
        Pos2::new(rect.left() + 14.0, rect.top() + 14.0),
        Align2::LEFT_TOP,
        title,
        f_bold(13.0),
        TEXT_MAIN,
    );
    p.text(
        Pos2::new(rect.left() + 14.0, rect.top() + 33.0),
        Align2::LEFT_TOP,
        desc,
        f_reg(10.5),
        TEXT_MUTED,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

#[allow(clippy::too_many_arguments)]
fn installer_tier_card(
    ui: &mut Ui,
    width: f32,
    tier: PerfTier,
    subtitle: &str,
    chips: &[&str],
    meters: [(&str, f32); 3],
    footer: &str,
    selected: bool,
    recommended: bool,
) -> bool {
    let accent = tier.accent();
    let height = 224.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let hovered = resp.hovered();
    let ht = ui
        .ctx()
        .animate_bool_responsive(ui.make_persistent_id(("inst_tier_h", tier.tag())), hovered);
    let st = ui
        .ctx()
        .animate_bool_responsive(ui.make_persistent_id(("inst_tier_s", tier.tag())), selected);
    let p = ui.painter();

    let fill = lerp_c(lerp_c(SURFACE, RAISED, ht * 0.6), accent, st * 0.11);
    let stroke_col = if selected {
        accent
    } else {
        lerp_c(BORDER_HAIR, BORDER_SUBTLE, ht)
    };
    if st > 0.05 {
        p.rect_filled(
            rect.expand(2.5),
            CornerRadius::same(R_LG),
            with_alpha(accent, (22.0 * st) as u8),
        );
    }
    p.rect(
        rect,
        CornerRadius::same(R_LG),
        fill,
        Stroke::new(if selected { 1.6 } else { 1.0 }, stroke_col),
        StrokeKind::Inside,
    );

    let inner = rect.shrink(12.0);
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(inner));
    child.set_clip_rect(ui.clip_rect().intersect(rect));
    child.vertical(|ui| {
        ui.horizontal(|ui| {
            let (badge_r, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
            ui.painter().rect(
                badge_r,
                CornerRadius::same(R_SM),
                with_alpha(accent, if selected { 42 } else { 24 }),
                Stroke::new(1.0, with_alpha(accent, 90)),
                StrokeKind::Inside,
            );
            // Simple distinct geometric glyph per tier
            let bc = badge_r.center();
            match tier {
                PerfTier::Classic => {
                    ui.painter().circle_filled(bc, 4.5, accent);
                }
                PerfTier::Lite => {
                    ui.painter().rect_filled(
                        Rect::from_center_size(bc + Vec2::new(-3.0, 2.0), Vec2::new(3.0, 6.0)),
                        CornerRadius::same(R_XS),
                        accent,
                    );
                    ui.painter().rect_filled(
                        Rect::from_center_size(bc + Vec2::new(3.0, -1.0), Vec2::new(3.0, 11.0)),
                        CornerRadius::same(R_XS),
                        accent,
                    );
                }
                PerfTier::UltraLite => {
                    ui.painter().rect_filled(
                        Rect::from_center_size(bc, Vec2::new(10.0, 3.0)),
                        CornerRadius::same(R_XS),
                        accent,
                    );
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (cr, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                if selected {
                    ui.painter().circle_filled(cr.center(), 8.0, accent);
                    draw_check_glyph(ui.painter(), cr.shrink(3.5), TEXT_ON_ACCENT, 1.7);
                } else {
                    ui.painter()
                        .circle_stroke(cr.center(), 7.5, Stroke::new(1.1, BORDER_SUBTLE));
                }
            });
        });

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(txt_bold(tier.title(), 15.0, TEXT_MAIN));
            if recommended {
                Frame::new()
                    .fill(with_alpha(accent, 28))
                    .stroke(Stroke::new(1.0, with_alpha(accent, 85)))
                    .corner_radius(CornerRadius::same(R_SM))
                    .inner_margin(Margin::symmetric(5, 1))
                    .show(ui, |ui| {
                        ui.label(txt_semi("ПК", 9.0, TEXT_MAIN));
                    });
            }
        });
        ui.label(txt_reg(subtitle, 10.5, TEXT_MUTED));
        ui.add_space(7.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for ch in chips {
                Frame::new()
                    .fill(RAISED)
                    .stroke(Stroke::new(1.0, BORDER_HAIR))
                    .corner_radius(CornerRadius::same(R_XS))
                    .inner_margin(Margin::symmetric(5, 2))
                    .show(ui, |ui| {
                        ui.label(txt_semi(*ch, 9.5, TEXT_SEC));
                    });
            }
        });

        ui.add_space(10.0);
        for (lbl, val) in meters {
            ui.horizontal(|ui| {
                ui.set_height(13.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(56.0, 13.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(txt_reg(lbl, 9.5, TEXT_MUTED));
                    },
                );
                let bw = (ui.available_width() - 2.0).max(24.0);
                let (br, _) = ui.allocate_exact_size(Vec2::new(bw, 4.0), Sense::hover());
                ui.painter().rect_filled(br, CornerRadius::same(R_XS), RAISED);
                let fw = (br.width() * val.clamp(0.1, 1.0)).max(4.0);
                ui.painter().rect_filled(
                    Rect::from_min_size(br.min, Vec2::new(fw, br.height())),
                    CornerRadius::same(R_XS),
                    lerp_c(with_alpha(accent, 145), accent, st),
                );
            });
            ui.add_space(3.0);
        }

        ui.add_space(8.0);
        hairline_divider(ui, width - 24.0);
        ui.add_space(7.0);
        ui.label(txt_reg(footer, 10.0, TEXT_SEC));
    });

    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

fn title_icon_btn(
    ui: &mut Ui,
    id_salt: &str,
    is_close: bool,
    hover_bg: Color32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 24.0), Sense::click());
    let _ = id_salt;
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(R_SM), hover_bg);
    }
    let fg = if resp.hovered() && is_close {
        Color32::WHITE
    } else {
        TEXT_SEC
    };
    if is_close {
        draw_close_glyph(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(8.5)), fg, 1.4);
    } else {
        let c = rect.center();
        ui.painter().line_segment(
            [Pos2::new(c.x - 4.5, c.y + 0.5), Pos2::new(c.x + 4.5, c.y + 0.5)],
            Stroke::new(1.4, fg),
        );
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn primary_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    let resp = ui
        .add(
            egui::Button::new(txt_bold(text, 13.5, TEXT_ON_ACCENT))
                .fill(ACCENT)
                .stroke(Stroke::new(1.0, lerp_c(ACCENT, Color32::WHITE, 0.16)))
                .corner_radius(CornerRadius::same(R_MD))
                .min_size(size),
        )
        .on_hover_cursor(CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter()
            .rect_filled(resp.rect, CornerRadius::same(R_MD), with_alpha(ACCENT_HOVER, 42));
    }
    resp
}

fn secondary_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(txt_semi(text, 13.0, TEXT_MAIN))
            .fill(SURFACE)
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .corner_radius(CornerRadius::same(R_MD))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn danger_glass_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(txt_bold(text, 13.0, DANGER))
            .fill(with_alpha(DANGER, 22))
            .stroke(Stroke::new(1.0, with_alpha(DANGER, 86)))
            .corner_radius(CornerRadius::same(R_MD))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn danger_solid_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(txt_bold(text, 13.0, TEXT_ON_ACCENT))
            .fill(DANGER)
            .corner_radius(CornerRadius::same(R_MD))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn native_message(text: &str, flags: u32) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::MessageBoxW;
    let body: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "Rustsound Setup".encode_utf16().chain(Some(0)).collect();
    unsafe { MessageBoxW(std::ptr::null_mut(), body.as_ptr(), title.as_ptr(), flags) }
}
fn safe_setup(uninstall_mode: bool, args: &[String]) -> anyhow::Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_OK, MB_YESNO};
    if uninstall_mode {
        let dir =
            uninstall_target().ok_or_else(|| anyhow::anyhow!("Установка Rustsound не найдена"))?;
        if native_message(
            &format!(
                "Удалить Rustsound из {}? Данные пользователя будут сохранены.",
                dir.display()
            ),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
        {
            run_uninstall(&dir, false, |_, status| setup_log(status))?;
            native_message("Rustsound удалён.", MB_OK);
        }
    } else {
        let mut opts = InstallOptions::default_standard();
        if let Some(existing) = detect_existing_install() {
            opts.install_dir = existing.dir;
            opts.portable = existing.portable;
        }
        if let Some(dir) = args.iter().find_map(|a| a.strip_prefix("--dir=")) {
            opts.install_dir = PathBuf::from(dir);
        }
        if let Some(p) = args
            .iter()
            .find_map(|a| a.strip_prefix("--profile="))
            .and_then(PerfTier::from_arg)
        {
            opts.initial_profile = Some(p.tag().to_string());
        }
        if args.iter().any(|a| a == "--portable") {
            opts.portable = true;
        }
        if args.iter().any(|a| a == "--no-desktop") {
            opts.desktop_shortcut = false;
        }
        if args.iter().any(|a| a == "--no-start-menu") {
            opts.start_menu_shortcut = false;
        }
        if native_message(
            &format!(
                "Установить Rustsound {} в {}?\nИспользуется режим совместимости без GPU-интерфейса.",
                APP_VERSION,
                opts.install_dir.display()
            ),
            MB_YESNO | MB_ICONQUESTION,
        ) == IDYES
        {
            let report = run_install(
                &opts,
                PAYLOAD_BYTES,
                PAYLOAD_SHA256,
                PAYLOAD_RAW_SIZE,
                |_, status| setup_log(status),
            )?;
            let mut summary = format!("Установка завершена: {}", report.exe_path.display());
            if !report.warnings.is_empty() {
                summary.push_str("\n\nПредупреждения:\n");
                for w in &report.warnings {
                    summary.push_str(&format!("- {w}\n"));
                }
            }
            native_message(&summary, MB_OK);
        }
    }
    Ok(())
}
fn main() -> eframe::Result<()> {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_OK, MB_YESNO,
    };
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--cleanup-uninstaller") {
        let pid = args
            .iter()
            .find_map(|a| a.strip_prefix("--pid="))
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let target = args
            .iter()
            .find_map(|a| a.strip_prefix("--target="))
            .map(PathBuf::from);
        let expected_sha = args.iter().find_map(|a| a.strip_prefix("--sha256="));
        if let (Some(target), Some(sha)) = (target, expected_sha) {
            if let Err(err) = run_uninstaller_cleanup_helper(pid, &target, sha) {
                setup_log(&format!("[stage:self_cleanup] Helper failed: {err:#}"));
                std::process::exit(1);
            }
            return Ok(());
        }
        setup_log("[stage:self_cleanup] Missing --target or --sha256 argument");
        std::process::exit(1);
    }

    cleanup_stale_helpers();
    setup_log(&format!(
        "[stage:init] Starting Rustsound Setup {APP_VERSION}; payload={HAS_PAYLOAD}; raw_size={PAYLOAD_RAW_SIZE}; args={:?}",
        args.iter().skip(1).collect::<Vec<_>>()
    ));
    std::panic::set_hook(Box::new(|info| {
        setup_log(&format!("[stage:panic] Unhandled panic: {info}"));
    }));
    let silent = args.iter().any(|a| a == "--silent");
    if args.iter().any(|arg| arg == "--update-existing") {
        let result = (|| -> anyhow::Result<()> {
            let dir = args
                .iter()
                .find_map(|arg| arg.strip_prefix("--dir="))
                .map(PathBuf::from)
                .ok_or_else(|| anyhow::anyhow!("Путь установленного Rustsound не передан"))?;
            let opts = win_install::existing_update_options(&dir)?;
            if native_message(
                &format!(
                    "Обновить Rustsound до {APP_VERSION} в {}?\n\nСначала полностью выйди из Rustsound через меню трея, затем нажми Да. Настройки и музыка сохраняются.",
                    dir.display()
                ),
                MB_YESNO | MB_ICONQUESTION,
            ) != IDYES
            {
                return Ok(());
            }
            let report = run_install(
                &opts,
                PAYLOAD_BYTES,
                PAYLOAD_SHA256,
                PAYLOAD_RAW_SIZE,
                |_, status| setup_log(status),
            )?;
            std::process::Command::new(&report.exe_path)
                .current_dir(&dir)
                .spawn()
                .map_err(|error| {
                    anyhow::anyhow!(
                        "EXE обновлён, но запуск не удался: {error}. Резервная копия сохранена."
                    )
                })?;
            native_message(
                "Обновление установлено. Если новый Rustsound не запускается, используй Setup --restore-previous.",
                MB_OK,
            );
            Ok(())
        })();
        if let Err(error) = result {
            setup_log(&format!("[stage:update_error] {error:#}"));
            native_message(
                &format!("Не удалось обновить Rustsound: {error:#}"),
                MB_OK | MB_ICONERROR,
            );
            std::process::exit(1);
        }
        return Ok(());
    }
    if args.iter().any(|arg| arg == "--restore-previous") {
        let dir = args
            .iter()
            .find_map(|arg| arg.strip_prefix("--dir="))
            .map(PathBuf::from)
            .or_else(uninstall_target);
        let result = dir
            .ok_or_else(|| anyhow::anyhow!("Установка Rustsound не найдена"))
            .and_then(|dir| restore_setup_backup(&dir));
        match result {
            Ok(()) => {
                setup_log("Restored previous Rustsound executable");
                if !silent {
                    native_message("Восстановлен предыдущий EXE Rustsound.", MB_OK);
                }
            }
            Err(error) => {
                setup_log(&format!("Restore previous executable: {error:#}"));
                if !silent {
                    native_message(&format!("{error:#}"), MB_OK | MB_ICONERROR);
                }
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    let exe_is_uninstall = std::env::current_exe()
        .ok()
        .and_then(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
        })
        .map(|n| n.contains("uninstall"))
        .unwrap_or(false);
    let uninstall_mode = exe_is_uninstall || args.iter().any(|a| a == "--uninstall");

    if !silent && args.iter().any(|a| a == "--safe") {
        if let Err(e) = safe_setup(uninstall_mode, &args) {
            setup_log(&format!("Safe setup: {e:#}"));
            native_message(
                &format!("Ошибка установки: {e:#}\nЛог: %TEMP%\\Rustsound-Setup.log"),
                MB_OK | MB_ICONERROR,
            );
            std::process::exit(1);
        }
        return Ok(());
    }
    if silent {
        if uninstall_mode {
            let Some(dir) = uninstall_target() else {
                setup_log("Установка Rustsound не найдена");
                std::process::exit(1);
            };
            let rm_data = args.iter().any(|a| a == "--purge");
            if let Err(e) = run_uninstall(&dir, rm_data, |_, status| setup_log(status)) {
                setup_log(&format!("Silent uninstall: {e:#}"));
                std::process::exit(1);
            }
        } else {
            let mut opts = InstallOptions::default_standard();
            if let Some(d) = args.iter().find_map(|a| a.strip_prefix("--dir=")) {
                opts.install_dir = PathBuf::from(d);
            }
            if let Some(p) = args
                .iter()
                .find_map(|a| a.strip_prefix("--profile="))
                .and_then(PerfTier::from_arg)
            {
                opts.initial_profile = Some(p.tag().to_string());
            }
            if args.iter().any(|a| a == "--portable") {
                opts.portable = true;
            }
            if args.iter().any(|a| a == "--no-desktop") {
                opts.desktop_shortcut = false;
            }
            if args.iter().any(|a| a == "--no-start-menu") {
                opts.start_menu_shortcut = false;
            }
            if args.iter().any(|a| a == "--autostart") {
                opts.autostart = true;
            }
            match run_install(
                &opts,
                PAYLOAD_BYTES,
                PAYLOAD_SHA256,
                PAYLOAD_RAW_SIZE,
                |_, status| setup_log(status),
            ) {
                Ok(report) => {
                    for w in &report.warnings {
                        setup_log(&format!("[stage:silent_warning] {w}"));
                    }
                }
                Err(error) => {
                    setup_log(&format!("[stage:silent_error] {error:#}"));
                    eprintln!("{error:#}");
                    std::process::exit(1);
                }
            }
        }
        return Ok(());
    }

    let mut wgpu_config = egui_wgpu::WgpuConfiguration::default();
    if let egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = wgpu_config.wgpu_setup {
        setup.instance_descriptor.backends = wgpu::Backends::DX12 | wgpu::Backends::GL;
        setup.instance_descriptor.flags = wgpu::InstanceFlags::empty();
        setup.power_preference = wgpu::PowerPreference::LowPower;
    }

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(if uninstall_mode {
            "Удаление Rustsound"
        } else {
            "Установка Rustsound"
        })
        .with_inner_size([WIN_W, WIN_H])
        .with_min_inner_size([WIN_W, WIN_H])
        .with_max_inner_size([WIN_W, WIN_H])
        .with_resizable(false)
        .with_maximize_button(false)
        .with_decorations(false)
        .with_transparent(false);

    if let Some([x, y]) = dwm_glass::centered_window_pos(WIN_W, WIN_H) {
        viewport = viewport.with_position([x, y]);
    }

    if let Ok(img) = image::load_from_memory(LOGO_PNG) {
        let rgba = img.thumbnail(64, 64).to_rgba8();
        let (w, h) = rgba.dimensions();
        viewport = viewport.with_icon(Arc::new(egui::IconData {
            rgba: rgba.into_raw(),
            width: w,
            height: h,
        }));
    }

    let native_options = eframe::NativeOptions {
        viewport,
        wgpu_options: wgpu_config,
        ..Default::default()
    };

    setup_log("[stage:gpu_init] Launching eframe/wgpu GUI window");
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        eframe::run_native(
            "Rustsound Setup",
            native_options,
            Box::new(move |cc| Ok(Box::new(InstallerApp::new(cc, uninstall_mode)))),
        )
    }));
    match result {
        Ok(Ok(())) => {
            setup_log("[stage:exit] GUI exited cleanly");
            Ok(())
        }
        other => {
            let reason = match &other {
                Ok(Err(e)) => format!("{e}"),
                _ => "GPU/window initialization panicked".to_string(),
            };
            setup_log(&format!("[stage:gpu_error] GUI startup failed: {reason}"));
            // Run native Setup in a fresh process because winit permits one GUI loop.
            match std::env::current_exe().and_then(|exe| {
                std::process::Command::new(exe)
                    .args(args.iter().skip(1))
                    .arg("--safe")
                    .spawn()
            }) {
                Ok(_) => return Ok(()),
                Err(error) => {
                    setup_log(&format!("Fallback launch failed: {error}"));
                    native_message(
                        "Не удалось открыть режим совместимости. Журнал: %TEMP%\\Rustsound-Setup.log",
                        MB_OK | MB_ICONERROR,
                    );
                }
            }
            std::process::exit(1);
        }
    }
}
