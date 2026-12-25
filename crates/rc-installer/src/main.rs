#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dwm_glass;
mod sha256;
mod win_install;

use eframe::egui_wgpu::{self, wgpu};
use egui::{
    Align, Color32, Context, CornerRadius, CursorIcon, Frame, Id, Layout, Margin, Pos2, Rect,
    Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use win_install::{
    APP_NAME, APP_VERSION, ExistingInstall, InstallOptions, cleanup_stale_helpers,
    detect_existing_install, launch_installed_app, restore_setup_backup, run_install,
    run_uninstall, run_uninstaller_cleanup_helper, setup_log, uninstall_target,
};

include!(concat!(env!("OUT_DIR"), "/payload_meta.rs"));
// A `const` would put a separate copy of the app into Setup for each place that uses it.
static PAYLOAD_BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));
const LOGO_PNG: &[u8] = include_bytes!("../../rc-ui/assets/logo_hd.png");

const WIN_W: f32 = 500.0;
const WIN_H: f32 = 410.0;
const CARD_W: f32 = 420.0;

// Frosted glass palette over DWM Acrylic blur
fn glass_backdrop() -> Color32 {
    Color32::from_gray(18)
}
fn glass_surface() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, 11)
}
fn glass_surface_hover() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, 20)
}
fn glass_border() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, 26)
}
fn glass_outer_border() -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, 34)
}

const PRIMARY: Color32 = Color32::from_gray(235);
const TEXT_MAIN: Color32 = Color32::from_rgb(245, 247, 252);
const TEXT_MUTED: Color32 = Color32::from_rgb(162, 168, 184);
const GREEN: Color32 = Color32::from_rgb(56, 212, 132);
const RED_SOFT: Color32 = Color32::from_rgb(235, 86, 94);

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
    display_progress: f32,
    existing: Option<ExistingInstall>,
    opts: InstallOptions,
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

        let existing = if uninstall_mode {
            None
        } else {
            detect_existing_install()
        };

        let mut opts = InstallOptions::default_standard();
        if let Some(ref ex) = existing {
            opts.install_dir = ex.dir.clone();
            opts.portable = ex.portable;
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
            display_progress: 0.0,
            existing,
            opts,
            launch_after: true,
            remove_user_data: false,
            uninstall_dir,
            came_from_installed_menu: false,
            worker: Arc::new(Mutex::new(WorkerState::default())),
            logo_img: image::load_from_memory(LOGO_PNG).ok(),
            logo_cache: std::collections::HashMap::new(),
        }
    }

    fn draw_crisp_logo(&mut self, ui: &mut Ui, max_w: f32, max_h: f32) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(max_w, max_h), Sense::hover());
        let Some(ref img) = self.logo_img else {
            return;
        };
        let ppp = ui.ctx().pixels_per_point().max(1.0);
        let (sw, sh) = (img.width().max(1), img.height().max(1));
        let phys_w = (max_w * ppp).round().max(1.0);
        let phys_h = (max_h * ppp).round().max(1.0);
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

    fn start_install(&mut self) {
        self.display_progress = 0.0;
        self.step = Step::Installing;
        let opts = self.opts.clone();
        let worker = self.worker.clone();
        *worker.lock().unwrap_or_else(|e| e.into_inner()) = WorkerState {
            progress: 0.0,
            status: "Подготовка к установке...".to_string(),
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
        self.step = Step::Uninstalling;
        let dir = self.uninstall_dir.clone();
        let rm_data = self.remove_user_data;
        let worker = self.worker.clone();
        *worker.lock().unwrap_or_else(|e| e.into_inner()) = WorkerState {
            progress: 0.05,
            status: "Удаление Rustsound...".to_string(),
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
        visuals.widgets.inactive.bg_fill = Color32::from_rgba_unmultiplied(255, 255, 255, 14);
        visuals.widgets.inactive.weak_bg_fill = Color32::from_rgba_unmultiplied(255, 255, 255, 14);
        visuals.selection.bg_fill = PRIMARY;
        ctx.set_visuals(visuals);
        ctx.all_styles_mut(|s| s.interaction.selectable_labels = false);

        // Full-window frosted glass backdrop + soft diffused glow
        let full_rect = root_ui.max_rect();
        let painter = root_ui.painter();
        painter.rect_filled(full_rect, CornerRadius::same(12), glass_backdrop());

        // Keep the background static so the progress display is easy to read.
        painter.rect_stroke(
            full_rect.shrink(0.5),
            CornerRadius::same(12),
            Stroke::new(1.0, glass_outer_border()),
            StrokeKind::Inside,
        );

        // Minimalist frameless titlebar
        egui::Panel::top("setup_titlebar")
            .exact_size(40.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE.inner_margin(Margin::symmetric(16, 0)))
            .show(root_ui, |ui| {
                let top_rect = ui.max_rect();
                let drag = ui.interact(top_rect, Id::unique("setup_drag"), Sense::click_and_drag());
                let mut btn_hit = false;

                ui.horizontal_centered(|ui| {
                    self.draw_crisp_logo(ui, 24.0, 16.0);
                    ui.label(
                        egui::RichText::new(APP_NAME)
                            .size(12.5)
                            .strong()
                            .color(TEXT_MAIN),
                    );
                    ui.label(
                        egui::RichText::new(format!("v{APP_VERSION}"))
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let close = title_icon_btn(
                            ui,
                            "✕",
                            Color32::from_rgba_unmultiplied(220, 65, 75, 190),
                        );
                        btn_hit |= close.hovered() || close.clicked();
                        if close.clicked() {
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        ui.add_space(2.0);
                        let min_btn = title_icon_btn(ui, "—", glass_surface_hover());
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
            .frame(Frame::NONE.inner_margin(Margin::symmetric(36, 8)))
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

        if matches!(
            self.step,
            Step::Welcome | Step::InstalledMenu | Step::Installing | Step::Uninstalling
        ) {
            ctx.request_repaint_after(std::time::Duration::from_millis(20));
        }
    }
}

impl InstallerApp {
    fn draw_hero_logo(&mut self, ui: &mut Ui, height: f32) {
        self.draw_crisp_logo(ui, height * 1.48, height);
    }

    fn ui_welcome(&mut self, ui: &mut Ui) {
        let size_mb = PAYLOAD_RAW_SIZE as f64 / (1024.0 * 1024.0);

        ui.vertical_centered(|ui| {
            ui.add_space(16.0);
            self.draw_hero_logo(ui, 66.0);
            ui.add_space(14.0);

            ui.label(
                egui::RichText::new("Rustsound")
                    .size(26.0)
                    .strong()
                    .color(TEXT_MAIN),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("Нативный клиент SoundCloud · Без рекламы и VPN")
                    .size(12.5)
                    .color(TEXT_MUTED),
            );

            ui.add_space(24.0);

            glass_card(ui, CARD_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Папка").size(12.0).color(TEXT_MUTED));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mode_lbl = if self.opts.portable {
                            "Portable"
                        } else {
                            "Стандартная"
                        };
                        ui.label(egui::RichText::new(mode_lbl).size(11.5).color(TEXT_MUTED));
                    });
                });
                ui.add_space(3.0);
                ui.label(
                    egui::RichText::new(shorten_path(&self.opts.install_dir, 48))
                        .size(12.5)
                        .color(TEXT_MAIN),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let (meta, meta_col) = if HAS_PAYLOAD {
                        (format!("{size_mb:.1} МБ · SHA-256"), TEXT_MUTED)
                    } else {
                        (
                            "Нет payload — сначала соберите rc-app".to_string(),
                            RED_SOFT,
                        )
                    };
                    ui.label(egui::RichText::new(meta).size(11.5).color(meta_col));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_btn(ui, "Параметры").clicked() {
                            self.came_from_installed_menu = false;
                            self.step = Step::Options;
                        }
                    });
                });
            });

            ui.add_space(24.0);
            if primary_btn(ui, "Установить", Vec2::new(220.0, 42.0)).clicked() {
                self.start_install();
            }
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("Выбор профиля и темы откроется при первом входе")
                    .size(11.0)
                    .color(TEXT_MUTED),
            );
        });
    }

    fn ui_installed_menu(&mut self, ui: &mut Ui) {
        let ex_ver = self
            .existing
            .as_ref()
            .and_then(|e| e.version.clone())
            .unwrap_or_else(|| APP_VERSION.to_string());

        ui.vertical_centered(|ui| {
            ui.add_space(16.0);
            self.draw_hero_logo(ui, 64.0);
            ui.add_space(14.0);

            ui.label(
                egui::RichText::new("Rustsound уже установлен")
                    .size(23.0)
                    .strong()
                    .color(TEXT_MAIN),
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(format!("Установлена версия v{ex_ver} · Выберите действие"))
                    .size(12.5)
                    .color(TEXT_MUTED),
            );

            ui.add_space(24.0);

            glass_card(ui, CARD_W, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("Папка установки")
                            .size(12.0)
                            .color(TEXT_MUTED),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if link_btn(ui, "Параметры").clicked() {
                            self.came_from_installed_menu = true;
                            self.step = Step::Options;
                        }
                    });
                });
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(shorten_path(&self.opts.install_dir, 48))
                        .size(12.5)
                        .color(TEXT_MAIN),
                );
            });

            ui.add_space(24.0);

            ui.allocate_ui_with_layout(
                Vec2::new(CARD_W, 42.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let btn_w = (CARD_W - 12.0) * 0.5;
                    if danger_glass_btn(ui, "Удалить", Vec2::new(btn_w, 42.0)).clicked() {
                        self.came_from_installed_menu = true;
                        self.uninstall_dir = self.opts.install_dir.clone();
                        self.step = Step::UninstallConfirm;
                    }
                    ui.add_space(12.0);
                    if primary_btn(ui, "Переустановить", Vec2::new(btn_w, 42.0)).clicked()
                    {
                        self.start_install();
                    }
                },
            );

            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("При переустановке ваши треки, токены и настройки сохранятся")
                    .size(11.0)
                    .color(TEXT_MUTED),
            );
        });
    }

    fn ui_options(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(
                Vec2::new(CARD_W, 336.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.label(
                        egui::RichText::new("Параметры установки")
                            .size(19.0)
                            .strong()
                            .color(TEXT_MAIN),
                    );
                    ui.add_space(12.0);

                    // Segmented mode toggle
                    ui.horizontal(|ui| {
                        let w = (CARD_W - 10.0) * 0.5;
                        if mode_chip(ui, "Стандартная", !self.opts.portable, w).clicked()
                        {
                            self.opts.portable = false;
                        }
                        ui.add_space(10.0);
                        if mode_chip(ui, "Portable", self.opts.portable, w).clicked() {
                            self.opts.portable = true;
                        }
                    });

                    ui.add_space(12.0);
                    ui.label(egui::RichText::new("Папка").size(11.5).color(TEXT_MUTED));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        Frame::new()
                            .fill(glass_surface())
                            .stroke(Stroke::new(1.0, glass_border()))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                let mut path_str = self.opts.install_dir.display().to_string();
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut path_str)
                                        .frame(Frame::NONE)
                                        .text_color(TEXT_MAIN)
                                        .desired_width(CARD_W - 120.0),
                                );
                                if resp.changed() {
                                    self.opts.install_dir = PathBuf::from(path_str);
                                }
                            });
                        ui.add_space(8.0);
                        if secondary_btn(ui, "Обзор…", Vec2::new(84.0, 32.0)).clicked()
                            && let Some(dir) = rfd::FileDialog::new().pick_folder()
                        {
                            self.opts.install_dir = dir;
                        }
                    });

                    ui.add_space(12.0);
                    glass_card(ui, CARD_W, |ui| {
                        ui.checkbox(&mut self.opts.desktop_shortcut, "Ярлык на Рабочем столе");
                        if !self.opts.portable {
                            ui.add_space(5.0);
                            ui.checkbox(&mut self.opts.start_menu_shortcut, "Ярлык в меню Пуск");
                            ui.add_space(5.0);
                            ui.checkbox(&mut self.opts.autostart, "Автозапуск с Windows");
                        }
                    });

                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        if secondary_btn(ui, "← Назад", Vec2::new(110.0, 40.0)).clicked() {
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
                            if primary_btn(ui, go_lbl, Vec2::new(170.0, 40.0)).clicked() {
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
        self.display_progress = target_prog;
        if finished {
            ui.ctx().request_repaint();
            self.step = Step::Done;
            return;
        }

        ui.vertical_centered(|ui| {
            ui.add_space(74.0);
            self.draw_hero_logo(ui, 60.0);
            ui.add_space(18.0);
            ui.label(
                egui::RichText::new("Установка Rustsound…")
                    .size(20.0)
                    .strong()
                    .color(TEXT_MAIN),
            );
            ui.add_space(6.0);
            ui.label(egui::RichText::new(&status).size(13.0).color(TEXT_MAIN));
            ui.label(self.opts.install_dir.display().to_string());
            ui.add_space(24.0);
            draw_progress_bar(ui, 360.0, self.display_progress);
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new(format!("{:.0}%", self.display_progress * 100.0))
                    .size(12.5)
                    .strong()
                    .color(PRIMARY),
            );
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
        ui.vertical_centered(|ui| {
            if let Some(e) = err {
                ui.add_space(44.0);
                ui.label(
                    egui::RichText::new("Ошибка установки")
                        .size(21.0)
                        .strong()
                        .color(RED_SOFT),
                );
                ui.add_space(14.0);
                glass_card(ui, CARD_W, |ui| {
                    ui.label(egui::RichText::new(e).size(12.0).color(TEXT_MAIN));
                    ui.label(self.opts.install_dir.display().to_string());
                    ui.label("Проверьте доступ к папке и закройте RustSound перед повтором.");
                });
                ui.add_space(22.0);
                if secondary_btn(ui, "← Назад", Vec2::new(140.0, 40.0)).clicked() {
                    self.step = Step::Options;
                }
            } else {
                ui.add_space(30.0);
                let (badge_r, _) = ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                ui.painter().circle_filled(
                    badge_r.center(),
                    26.0,
                    Color32::from_rgba_unmultiplied(56, 212, 132, 26),
                );
                ui.painter()
                    .circle_stroke(badge_r.center(), 26.0, Stroke::new(1.5, GREEN));
                ui.painter().text(
                    badge_r.center(),
                    egui::Align2::CENTER_CENTER,
                    "✓",
                    egui::FontId::proportional(24.0),
                    GREEN,
                );

                ui.add_space(14.0);
                ui.label(
                    egui::RichText::new("Rustsound установлен")
                        .size(23.0)
                        .strong()
                        .color(TEXT_MAIN),
                );
                ui.add_space(16.0);

                glass_card(ui, CARD_W, |ui| {
                    ui.label(
                        egui::RichText::new(shorten_path(&self.opts.install_dir, 48))
                            .size(12.0)
                            .color(TEXT_MAIN),
                    );
                    if let Some(hash) = sha {
                        let short_hash = &hash[..hash.len().min(28)];
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(format!("SHA-256: {short_hash}…"))
                                .monospace()
                                .size(11.0)
                                .color(GREEN),
                        );
                    }
                    if !warnings.is_empty() {
                        ui.add_space(6.0);
                        for warn in &warnings {
                            ui.label(
                                egui::RichText::new(format!("⚠ {warn}"))
                                    .size(11.0)
                                    .color(Color32::from_rgb(245, 180, 65)),
                            );
                        }
                    }
                });

                ui.add_space(18.0);
                ui.checkbox(&mut self.launch_after, "Запустить Rustsound сейчас");
                ui.add_space(16.0);

                let btn_lbl = if self.launch_after {
                    "Запустить"
                } else {
                    "Готово"
                };
                if primary_btn(ui, btn_lbl, Vec2::new(200.0, 42.0)).clicked() {
                    if self.launch_after
                        && let Some(p) = exe
                    {
                        launch_installed_app(&p);
                    }
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
        });
    }

    fn ui_uninstall_confirm(&mut self, ui: &mut Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            self.draw_hero_logo(ui, 56.0);
            ui.add_space(14.0);
            ui.label(
                egui::RichText::new("Удаление Rustsound")
                    .size(22.0)
                    .strong()
                    .color(TEXT_MAIN),
            );
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(shorten_path(&self.uninstall_dir, 50))
                    .size(12.0)
                    .color(TEXT_MUTED),
            );
            ui.add_space(20.0);

            glass_card(ui, CARD_W, |ui| {
                ui.checkbox(
                    &mut self.remove_user_data,
                    "Удалить настройки, кэш и токены (%APPDATA%\\Rustsound)",
                );
            });

            ui.add_space(24.0);
            ui.allocate_ui_with_layout(
                Vec2::new(CARD_W, 42.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let btn_w = (CARD_W - 12.0) * 0.5;
                    let back_lbl = if self.came_from_installed_menu {
                        "← Назад"
                    } else {
                        "Отмена"
                    };
                    if secondary_btn(ui, back_lbl, Vec2::new(btn_w, 42.0)).clicked() {
                        if self.came_from_installed_menu {
                            self.step = Step::InstalledMenu;
                        } else {
                            ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                        }
                    }
                    ui.add_space(12.0);
                    if danger_solid_btn(ui, "Удалить", Vec2::new(btn_w, 42.0)).clicked() {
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
        self.display_progress += (prog - self.display_progress) * 0.2;
        if finished {
            self.step = Step::UninstallDone;
            return;
        }
        ui.vertical_centered(|ui| {
            ui.add_space(116.0);
            ui.label(
                egui::RichText::new(&status)
                    .size(15.0)
                    .strong()
                    .color(TEXT_MAIN),
            );
            ui.add_space(20.0);
            draw_progress_bar(ui, 360.0, self.display_progress);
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
                ui.label(
                    egui::RichText::new("Ошибка удаления")
                        .size(21.0)
                        .strong()
                        .color(RED_SOFT),
                );
                ui.add_space(12.0);
                glass_card(ui, CARD_W, |ui| {
                    ui.label(egui::RichText::new(e).size(12.0).color(TEXT_MAIN));
                });
                ui.add_space(22.0);
                if primary_btn(ui, "Закрыть", Vec2::new(170.0, 42.0)).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            } else {
                ui.add_space(102.0);
                ui.label(
                    egui::RichText::new("✓  Rustsound удалён")
                        .size(22.0)
                        .strong()
                        .color(GREEN),
                );
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("Файлы и ярлыки очищены.")
                        .size(12.5)
                        .color(TEXT_MUTED),
                );
                ui.add_space(24.0);
                if primary_btn(ui, "Закрыть", Vec2::new(170.0, 42.0)).clicked() {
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
        .skip(count.saturating_sub(max_chars - 3))
        .collect();
    format!("...{tail}")
}

fn glass_card(ui: &mut Ui, width: f32, add_contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(glass_surface())
        .stroke(Stroke::new(1.0, glass_border()))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(width - 32.0);
            add_contents(ui);
        });
}

fn draw_progress_bar(ui: &mut Ui, width: f32, frac: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.0), Sense::hover());
    ui.painter().rect_filled(
        rect,
        CornerRadius::same(3),
        Color32::from_rgba_unmultiplied(255, 255, 255, 22),
    );
    let fill_w = (rect.width() * frac.clamp(0.0, 1.0)).max(6.0);
    let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
    ui.painter().rect_filled(
        fill_rect.expand(2.0),
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(255, 85, 0, 40),
    );
    ui.painter()
        .rect_filled(fill_rect, CornerRadius::same(3), PRIMARY);
}

fn link_btn(ui: &mut Ui, text: &str) -> egui::Response {
    ui.add(egui::Button::new(egui::RichText::new(text).size(11.5).color(PRIMARY)).frame(false))
        .on_hover_cursor(CursorIcon::PointingHand)
}

fn mode_chip(ui: &mut Ui, label: &str, active: bool, width: f32) -> egui::Response {
    let fill = if active {
        Color32::from_rgba_unmultiplied(255, 85, 0, 32)
    } else {
        glass_surface()
    };
    let stroke = if active {
        Stroke::new(1.5, PRIMARY)
    } else {
        Stroke::new(1.0, glass_border())
    };
    ui.add(
        egui::Button::new(egui::RichText::new(label).size(12.5).color(TEXT_MAIN))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(10))
            .min_size(Vec2::new(width, 34.0)),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn title_icon_btn(ui: &mut Ui, glyph: &str, hover_bg: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 24.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(6), hover_bg);
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional(12.0),
        TEXT_MAIN,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

fn primary_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .size(13.5)
                .strong()
                .color(Color32::from_gray(18)),
        )
        .fill(PRIMARY)
        .corner_radius(CornerRadius::same(11))
        .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn secondary_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(13.0).color(TEXT_MAIN))
            .fill(glass_surface())
            .stroke(Stroke::new(1.0, glass_border()))
            .corner_radius(CornerRadius::same(11))
            .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn danger_glass_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .size(13.5)
                .strong()
                .color(RED_SOFT),
        )
        .fill(Color32::from_rgba_unmultiplied(235, 86, 94, 18))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(235, 86, 94, 70),
        ))
        .corner_radius(CornerRadius::same(11))
        .min_size(size),
    )
    .on_hover_cursor(CursorIcon::PointingHand)
}

fn danger_solid_btn(ui: &mut Ui, text: &str, size: Vec2) -> egui::Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .size(13.5)
                .strong()
                .color(Color32::WHITE),
        )
        .fill(Color32::from_rgb(205, 52, 58))
        .corner_radius(CornerRadius::same(11))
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
        setup.instance_descriptor.backends =
            wgpu::Backends::DX12 | wgpu::Backends::GL;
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
