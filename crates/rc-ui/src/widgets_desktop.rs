use crate::fonts::{font_bold, font_medium, font_regular, txt_bold, txt_med, txt_reg};
use crate::i18n::{loc, tr};
use crate::icons::{Icon, draw_brand_logo, draw_icon};
use crate::images::ImageStore;
use crate::kit::icon_btn;
use crate::layout::PanelLayoutConfig;
use crate::widgets::{draw_artwork, format_time_secs};
use crate::win_dwm::{
    apply_desktop_widget_style, enable_transparent_rounded_viewport, find_hwnd_by_title,
};
use egui::{
    Align, Color32, Context, CornerRadius, Frame, Layout, Margin, Pos2, Rect, Sense, Stroke, Vec2,
    ViewportBuilder, ViewportCommand, ViewportId, WindowLevel,
};
use rc_audio::{AudioEngine, PlaybackSnapshot};
use rc_core::StatsSummary;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum WidgetLayer {
    /// Pinned behind normal windows on the Windows desktop (wallpaper layer).
    #[default]
    Desktop,
    /// Floats on top of all windows.
    AlwaysOnTop,
    /// Standard window Z-order.
    Normal,
}

impl WidgetLayer {
    pub fn title(self) -> &'static str {
        match self {
            Self::Desktop => loc("Desktop", "Рабочий стол"),
            Self::AlwaysOnTop => loc("On Top", "Поверх окон"),
            Self::Normal => loc("Normal", "Обычное"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopWidgetConfig {
    pub enabled: bool,
    pub pos: [f32; 2],
    pub size: [f32; 2],
    pub opacity: f32,
    #[serde(default)]
    pub always_on_top: bool,
    #[serde(default)]
    pub layer: WidgetLayer,
    /// Ghost mode (`WS_EX_TRANSPARENT`): clicks pass straight through the widget.
    #[serde(default)]
    pub click_through: bool,
}

fn default_lyrics_widget_cfg() -> DesktopWidgetConfig {
    DesktopWidgetConfig {
        enabled: false,
        pos: [40.0, 160.0],
        size: [420.0, 110.0],
        opacity: 0.80,
        always_on_top: false,
        layer: WidgetLayer::Desktop,
        click_through: false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DesktopWidgetsState {
    pub now_playing: DesktopWidgetConfig,
    #[serde(default = "default_lyrics_widget_cfg")]
    pub lyrics: DesktopWidgetConfig,
    pub visualizer: DesktopWidgetConfig,
    pub stats: DesktopWidgetConfig,
}

impl Default for DesktopWidgetsState {
    fn default() -> Self {
        Self {
            now_playing: DesktopWidgetConfig {
                enabled: false,
                pos: [40.0, 40.0],
                size: [330.0, 102.0],
                opacity: 0.84,
                always_on_top: false,
                layer: WidgetLayer::Desktop,
                click_through: false,
            },
            lyrics: default_lyrics_widget_cfg(),
            visualizer: DesktopWidgetConfig {
                enabled: false,
                pos: [40.0, 330.0],
                size: [340.0, 96.0],
                opacity: 0.78,
                always_on_top: false,
                layer: WidgetLayer::Desktop,
                click_through: false,
            },
            stats: DesktopWidgetConfig {
                enabled: false,
                pos: [40.0, 444.0],
                size: [280.0, 140.0],
                opacity: 0.82,
                always_on_top: false,
                layer: WidgetLayer::Desktop,
                click_through: false,
            },
        }
    }
}

impl DesktopWidgetsState {
    pub fn any_enabled(&self) -> bool {
        self.now_playing.enabled
            || self.lyrics.enabled
            || self.visualizer.enabled
            || self.stats.enabled
    }

    pub fn any_ghost_on(&self) -> bool {
        self.now_playing.click_through
            || self.lyrics.click_through
            || self.visualizer.click_through
            || self.stats.click_through
    }

    /// Toggles Ghost (click-through) mode across all desktop widgets (`Ctrl+Shift+T`).
    pub fn toggle_all_ghost(&mut self) -> bool {
        let next = !self.any_ghost_on();
        self.now_playing.click_through = next;
        self.lyrics.click_through = next;
        self.visualizer.click_through = next;
        self.stats.click_through = next;
        next
    }

    pub fn disable_all(&mut self) {
        self.now_playing.enabled = false;
        self.lyrics.enabled = false;
        self.visualizer.enabled = false;
        self.stats.enabled = false;
    }

    pub fn reset_positions(&mut self) {
        let def = Self::default();
        self.now_playing.pos = def.now_playing.pos;
        self.now_playing.size = def.now_playing.size;
        self.lyrics.pos = def.lyrics.pos;
        self.lyrics.size = def.lyrics.size;
        self.visualizer.pos = def.visualizer.pos;
        self.visualizer.size = def.visualizer.size;
        self.stats.pos = def.stats.pos;
        self.stats.size = def.stats.size;
    }
}

const TITLE_NOW_PLAYING: &str = "Rustsound — Now Playing";
const TITLE_LYRICS: &str = "Rustsound — Lyrics";
const TITLE_VISUALIZER: &str = "Rustsound — Visualizer";
const TITLE_STATS: &str = "Rustsound — Monthly Stats";
const TITLE_DETACHED_CAPSULE: &str = "Rustsound — Player Capsule";

type AppliedStyles = HashMap<&'static str, (isize, WidgetLayer, bool)>;
static APPLIED_STYLES: OnceLock<parking_lot::Mutex<AppliedStyles>> = OnceLock::new();

pub fn clear_widget_style_cache(title: &'static str) {
    if let Some(map) = APPLIED_STYLES.get() {
        map.lock().remove(title);
    }
}

pub fn clear_all_widget_style_caches() {
    if let Some(map) = APPLIED_STYLES.get() {
        map.lock().clear();
    }
}

fn clamp_pos_to_virtual_screen(pos: [f32; 2], size: [f32; 2], ppp: f32) -> [f32; 2] {
    let [vl, vt, vw, vh] = crate::win_dwm::virtual_screen_bounds_logical(ppp);
    let max_x = (vl + vw - size[0].min(vw)).max(vl);
    let max_y = (vt + vh - size[1].min(vh)).max(vt);
    let x = if pos[0].is_finite() && pos[0] > -10_000.0 {
        pos[0].clamp(vl, max_x)
    } else {
        vl + 40.0
    };
    let y = if pos[1].is_finite() && pos[1] > -10_000.0 {
        pos[1].clamp(vt, max_y)
    } else {
        vt + 40.0
    };
    [x, y]
}

fn sync_win32_widget_style(vctx: &Context, title: &'static str, cfg: &DesktopWidgetConfig) {
    let hwnd = find_hwnd_by_title(title);
    if hwnd == 0 {
        return;
    }
    let layer = if cfg.always_on_top {
        WidgetLayer::AlwaysOnTop
    } else {
        cfg.layer
    };
    let map = APPLIED_STYLES.get_or_init(|| parking_lot::Mutex::new(HashMap::new()));
    let mut guard = map.lock();
    let desired = (hwnd, layer, cfg.click_through);
    let already_applied = guard.get(title).copied() == Some(desired);
    if !already_applied {
        vctx.send_viewport_cmd(ViewportCommand::WindowLevel(match layer {
            WidgetLayer::Desktop => WindowLevel::AlwaysOnBottom,
            WidgetLayer::AlwaysOnTop => WindowLevel::AlwaysOnTop,
            WidgetLayer::Normal => WindowLevel::Normal,
        }));
        enable_transparent_rounded_viewport(hwnd);
        apply_desktop_widget_style(
            hwnd,
            layer == WidgetLayer::Desktop,
            layer == WidgetLayer::AlwaysOnTop,
            cfg.click_through,
        );
        guard.insert(title, desired);
    }
}

/// Renders enabled frameless transparent Desktop Widgets as secondary native `egui` viewports
/// inside the same Rustsound process (lives independently even when the main window is in tray!).
#[allow(clippy::too_many_arguments)]
pub fn render_desktop_widgets(
    ctx: &Context,
    state: &mut DesktopWidgetsState,
    snap: &PlaybackSnapshot,
    audio: &Arc<AudioEngine>,
    images: &mut ImageStore,
    month_stats: &StatsSummary,
    current_lyric_line: Option<&str>,
    accent: Color32,
    game_mode_hidden: bool,
) -> bool {
    if game_mode_hidden {
        clear_widget_style_cache(TITLE_NOW_PLAYING);
        clear_widget_style_cache(TITLE_LYRICS);
        clear_widget_style_cache(TITLE_VISUALIZER);
        clear_widget_style_cache(TITLE_STATS);
        return false;
    }
    let mut dirty = false;

    if state.now_playing.enabled {
        dirty |=
            render_now_playing_widget(ctx, &mut state.now_playing, snap, audio, images, accent);
    } else {
        clear_widget_style_cache(TITLE_NOW_PLAYING);
    }
    if state.lyrics.enabled {
        dirty |= render_lyrics_widget(ctx, &mut state.lyrics, snap, current_lyric_line, accent);
    } else {
        clear_widget_style_cache(TITLE_LYRICS);
    }
    if state.visualizer.enabled {
        dirty |= render_visualizer_widget(ctx, &mut state.visualizer, snap, accent);
    } else {
        clear_widget_style_cache(TITLE_VISUALIZER);
    }
    if state.stats.enabled {
        dirty |= render_stats_widget(ctx, &mut state.stats, month_stats, accent);
    } else {
        clear_widget_style_cache(TITLE_STATS);
    }
    dirty
}
fn paint_opaque_background(ctx: &Context) {
    let transparent = ctx.data(|data| {
        data.get_temp::<bool>(egui::Id::unique("rustsound_transparent_window"))
            .unwrap_or(false)
    });
    if !transparent {
        ctx.layer_painter(egui::LayerId::background()).rect_filled(
            ctx.content_rect(),
            0.0,
            Color32::from_rgb(14, 15, 20),
        );
    }
}

/// Renders the Detached Player Capsule as its own OS-level frameless transparent window
/// outside the main Rustsound window, with automatic **Dynamic Island** collapse near the top edge.
#[allow(clippy::too_many_arguments)]
pub fn render_detached_player_capsule(
    ctx: &Context,
    cfg: &mut PanelLayoutConfig,
    snap: &PlaybackSnapshot,
    audio: &Arc<AudioEngine>,
    images: &mut ImageStore,
    accent: Color32,
) -> bool {
    if !cfg.visible || !cfg.detached {
        clear_widget_style_cache(TITLE_DETACHED_CAPSULE);
        return false;
    }

    let id = ViewportId::from_hash_of("rustsound_detached_player_capsule");
    let title = TITLE_DETACHED_CAPSULE;
    let ppp = ctx.pixels_per_point().max(1.0);
    let safe_sz = [
        cfg.size[0].clamp(440.0, 860.0),
        cfg.size[1].clamp(64.0, 92.0),
    ];
    let clamped_pos = clamp_pos_to_virtual_screen(cfg.detached_pos, safe_sz, ppp);
    let near_top = clamped_pos[1] <= 18.0;
    let island_mode = cfg.dynamic_island || near_top;

    // Remember hover expansion cleanly per viewport
    let expand_id = egui::Id::unique("rustsound_island_expanded");
    let was_hovered = ctx.data(|d| d.get_temp::<bool>(expand_id).unwrap_or(false));

    let desired_size = if island_mode && !was_hovered {
        Vec2::new(264.0, 44.0)
    } else if island_mode {
        Vec2::new(470.0, 96.0)
    } else {
        Vec2::new(safe_sz[0], safe_sz[1])
    };

    let transparent = ctx.data(|data| {
        data.get_temp::<bool>(egui::Id::unique("rustsound_transparent_window"))
            .unwrap_or(false)
    });
    let vb = ViewportBuilder::default()
        .with_title(title)
        .with_decorations(false)
        .with_transparent(transparent)
        .with_resizable(false)
        .with_position(Pos2::new(clamped_pos[0], clamped_pos[1]))
        .with_inner_size(desired_size)
        .with_taskbar(false)
        .with_window_level(WindowLevel::AlwaysOnTop);

    let mut dirty = false;

    ctx.show_viewport_immediate(id, vb, |vui, _class| {
        let vctx = vui.ctx().clone();
        paint_opaque_background(&vctx);
        if vctx.input(|i| i.viewport().close_requested()) {
            cfg.detached = false;
            clear_widget_style_cache(title);
            dirty = true;
            return;
        }
        let cap_hwnd = find_hwnd_by_title(title);
        if cap_hwnd != 0 {
            let map = APPLIED_STYLES.get_or_init(|| parking_lot::Mutex::new(HashMap::new()));
            let mut guard = map.lock();
            let desired = (cap_hwnd, WidgetLayer::AlwaysOnTop, false);
            if guard.get(title).copied() != Some(desired) {
                enable_transparent_rounded_viewport(cap_hwnd);
                apply_desktop_widget_style(cap_hwnd, false, true, false);
                guard.insert(title, desired);
            }
        }

        // Sync viewport size only when Dynamic Island actually changes size (avoid per-frame spam).
        let last_sz_id = egui::Id::unique("rustsound_capsule_last_size");
        let last_sz: Option<Vec2> = vctx.data(|d| d.get_temp(last_sz_id));
        if last_sz.is_none_or(|prev| (prev - desired_size).length_sq() > 1.0) {
            vctx.data_mut(|d| d.insert_temp(last_sz_id, desired_size));
            vctx.send_viewport_cmd(ViewportCommand::InnerSize(desired_size));
        }
        vctx.input(|i| {
            if let Some(outer) = i.viewport().outer_rect
                && outer.min.x.is_finite()
                && outer.min.y.is_finite()
                && outer.min.x > -10_000.0
                && outer.min.y > -10_000.0
                && ((outer.min.x - cfg.detached_pos[0]).abs() > 4.0
                    || (outer.min.y - cfg.detached_pos[1]).abs() > 4.0)
            {
                cfg.detached_pos = [outer.min.x, outer.min.y];
                dirty = true;
            }
        });

        let pointer_inside = vctx.input(|i| i.pointer.hover_pos().is_some());
        ctx.data_mut(|d| d.insert_temp(expand_id, pointer_inside));

        let alpha = (cfg.opacity.clamp(0.45, 0.98) * 255.0) as u8;
        let corner = if island_mode && !pointer_inside {
            22
        } else {
            cfg.rounding.clamp(14.0, 28.0) as u8
        };

        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(12, 13, 18, alpha))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(
                            accent.r(),
                            accent.g(),
                            accent.b(),
                            if island_mode { 95 } else { 42 },
                        ),
                    ))
                    .corner_radius(CornerRadius::same(corner))
                    .inner_margin(Margin::symmetric(12, 8)),
            )
            .show(vui, |ui| {
                let drag = ui.interact(
                    ui.max_rect(),
                    ui.scope_id().with("cap_detach_drag"),
                    Sense::drag(),
                );
                if drag.drag_started_by(egui::PointerButton::Primary) {
                    vctx.send_viewport_cmd(ViewportCommand::StartDrag);
                }

                let art_url = snap
                    .current_track
                    .as_ref()
                    .and_then(|t| t.best_artwork_url());
                let title_str = snap
                    .current_track
                    .as_ref()
                    .map(|t| t.title.chars().take(28).collect::<String>())
                    .unwrap_or_else(|| "Rustsound".to_string());
                let artist_str = snap
                    .current_track
                    .as_ref()
                    .map(|t| t.user.display_name().to_string())
                    .unwrap_or_else(|| loc("Idle", "Пауза").to_string());

                if island_mode && !pointer_inside {
                    // Compact Dynamic Island pill: tiny cover + title + animated mini spectrum
                    ui.horizontal_centered(|ui| {
                        draw_artwork(ui, images, art_url.as_deref(), 26.0, 13.0, accent, false);
                        ui.add_space(6.0);
                        ui.label(txt_bold(
                            title_str.chars().take(16).collect::<String>(),
                            12.0,
                            Color32::WHITE,
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (sr, _) =
                                ui.allocate_exact_size(Vec2::new(42.0, 18.0), Sense::hover());
                            let p = ui.painter();
                            for i in 0..6 {
                                let amp = snap
                                    .spectrum
                                    .get(i * 4)
                                    .copied()
                                    .unwrap_or(0.1)
                                    .clamp(0.15, 1.0);
                                let bh = if snap.state.is_active() {
                                    (amp * 16.0).max(3.0)
                                } else {
                                    3.0
                                };
                                let x = sr.left() + i as f32 * 6.5;
                                p.rect_filled(
                                    Rect::from_center_size(
                                        Pos2::new(x + 2.0, sr.center().y),
                                        Vec2::new(3.5, bh),
                                    ),
                                    CornerRadius::same(2),
                                    accent,
                                );
                            }
                        });
                    });
                } else {
                    // Full floating capsule (or expanded Dynamic Island)
                    ui.vertical(|ui| {
                        ui.horizontal_centered(|ui| {
                            draw_artwork(ui, images, art_url.as_deref(), 44.0, 10.0, accent, false);
                            ui.add_space(8.0);
                            ui.vertical(|ui| {
                                ui.label(txt_bold(title_str, 13.0, Color32::WHITE));
                                ui.label(txt_reg(
                                    artist_str,
                                    11.0,
                                    Color32::from_rgb(168, 174, 188),
                                ));
                            });

                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                // Dock back into main window button
                                if icon_btn(
                                    ui,
                                    "cap_dock_back",
                                    Icon::Pin,
                                    Vec2::splat(24.0),
                                    12.0,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                                    Color32::WHITE,
                                    Color32::WHITE,
                                    8.0,
                                )
                                .on_hover_text(loc(
                                    "Dock back into window",
                                    "Вернуть капсулу в окно",
                                ))
                                .clicked()
                                {
                                    cfg.detached = false;
                                    clear_widget_style_cache(title);
                                    dirty = true;
                                }
                                if icon_btn(
                                    ui,
                                    "cap_next",
                                    Icon::SkipForward,
                                    Vec2::splat(26.0),
                                    13.0,
                                    Color32::TRANSPARENT,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                                    Color32::WHITE,
                                    Color32::WHITE,
                                    13.0,
                                )
                                .clicked()
                                {
                                    audio.next_track();
                                }
                                let play_ic = if snap.state.is_active() {
                                    Icon::Pause
                                } else {
                                    Icon::Play
                                };
                                if icon_btn(
                                    ui,
                                    "cap_play",
                                    play_ic,
                                    Vec2::splat(30.0),
                                    14.0,
                                    Color32::WHITE,
                                    Color32::from_rgb(230, 230, 236),
                                    Color32::from_rgb(12, 13, 18),
                                    Color32::from_rgb(12, 13, 18),
                                    15.0,
                                )
                                .clicked()
                                {
                                    audio.toggle_play_pause();
                                }
                                if icon_btn(
                                    ui,
                                    "cap_prev",
                                    Icon::SkipBack,
                                    Vec2::splat(26.0),
                                    13.0,
                                    Color32::TRANSPARENT,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                                    Color32::WHITE,
                                    Color32::WHITE,
                                    13.0,
                                )
                                .clicked()
                                {
                                    audio.prev_track();
                                }
                            });
                        });

                        // Interactive seek scrubber bar
                        if snap.duration_secs > 0.5 {
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.label(txt_reg(
                                    format_time_secs(snap.position_secs),
                                    10.0,
                                    Color32::from_rgb(156, 162, 176),
                                ));
                                let avail_w = (ui.available_width() - 42.0).max(60.0);
                                let (bar_r, resp) = ui.allocate_exact_size(
                                    Vec2::new(avail_w, 10.0),
                                    Sense::click_and_drag(),
                                );
                                let track_r =
                                    Rect::from_center_size(bar_r.center(), Vec2::new(avail_w, 4.0));
                                ui.painter().rect_filled(
                                    track_r,
                                    CornerRadius::same(2),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 30),
                                );
                                let frac = (snap.position_secs / snap.duration_secs).clamp(0.0, 1.0)
                                    as f32;
                                let fill_r = Rect::from_min_size(
                                    track_r.min,
                                    Vec2::new(track_r.width() * frac, 4.0),
                                );
                                ui.painter()
                                    .rect_filled(fill_r, CornerRadius::same(2), accent);
                                if (resp.clicked() || resp.dragged())
                                    && let Some(pos) = resp.interact_pointer_pos()
                                {
                                    let p = ((pos.x - track_r.left()) / track_r.width().max(1.0))
                                        .clamp(0.0, 1.0);
                                    audio.seek_seconds(p as f64 * snap.duration_secs);
                                }
                                ui.label(txt_reg(
                                    format_time_secs(snap.duration_secs),
                                    10.0,
                                    Color32::from_rgb(156, 162, 176),
                                ));
                            });
                        }
                    });
                }
            });
    });

    dirty
}

fn widget_viewport_builder(
    ctx: &Context,
    title: &str,
    cfg: &DesktopWidgetConfig,
) -> ViewportBuilder {
    let layer = if cfg.always_on_top {
        WidgetLayer::AlwaysOnTop
    } else {
        cfg.layer
    };
    let transparent = ctx.data(|data| {
        data.get_temp::<bool>(egui::Id::unique("rustsound_transparent_window"))
            .unwrap_or(false)
    });
    let ppp = ctx.pixels_per_point().max(1.0);
    let safe_sz = [cfg.size[0].clamp(220.0, 920.0), cfg.size[1].clamp(72.0, 560.0)];
    let clamped_pos = clamp_pos_to_virtual_screen(cfg.pos, safe_sz, ppp);
    let mut vb = ViewportBuilder::default()
        .with_title(title)
        .with_decorations(false)
        .with_transparent(transparent)
        .with_resizable(true)
        .with_min_inner_size(Vec2::new(220.0, 72.0))
        .with_position(Pos2::new(clamped_pos[0], clamped_pos[1]))
        .with_inner_size(Vec2::new(safe_sz[0], safe_sz[1]))
        .with_taskbar(false)
        // Drive Ghost click-through strictly via Win32 WS_EX_TRANSPARENT + WM_NCHITTEST -> HTTRANSPARENT
        // AFTER transparent DX12 setup; enabling winit's mouse_passthrough at creation sets WS_EX_LAYERED
        // early and turns widget rounded corners solid white.
        .with_mouse_passthrough(false);
    vb = vb.with_window_level(match layer {
        WidgetLayer::Desktop => WindowLevel::AlwaysOnBottom,
        WidgetLayer::AlwaysOnTop => WindowLevel::AlwaysOnTop,
        WidgetLayer::Normal => WindowLevel::Normal,
    });
    vb
}

fn sync_viewport_geometry(ctx: &Context, cfg: &mut DesktopWidgetConfig) -> bool {
    let mut changed = false;
    ctx.input(|i| {
        if let Some(outer) = i.viewport().outer_rect
            && outer.min.x.is_finite()
            && outer.min.y.is_finite()
            && outer.min.x > -10_000.0
            && outer.min.y > -10_000.0
            && ((outer.min.x - cfg.pos[0]).abs() > 4.0 || (outer.min.y - cfg.pos[1]).abs() > 4.0)
        {
            cfg.pos = [outer.min.x, outer.min.y];
            changed = true;
        }
        if let Some(inner) = i.viewport().inner_rect
            && inner.width().is_finite()
            && inner.height().is_finite()
            && inner.width() >= 180.0
            && inner.height() >= 64.0
            && ((inner.width() - cfg.size[0]).abs() > 4.0
                || (inner.height() - cfg.size[1]).abs() > 4.0)
        {
            cfg.size = [inner.width(), inner.height()];
            changed = true;
        }
    });
    changed
}

fn render_now_playing_widget(
    ctx: &Context,
    cfg: &mut DesktopWidgetConfig,
    snap: &PlaybackSnapshot,
    audio: &Arc<AudioEngine>,
    images: &mut ImageStore,
    accent: Color32,
) -> bool {
    let id = ViewportId::from_hash_of("rustsound_widget_now_playing");
    let vb = widget_viewport_builder(ctx, TITLE_NOW_PLAYING, cfg);
    let mut dirty = false;

    ctx.show_viewport_immediate(id, vb, |vui, _class| {
        let vctx = vui.ctx().clone();
        paint_opaque_background(&vctx);
        if vctx.input(|i| i.viewport().close_requested()) {
            cfg.enabled = false;
            clear_widget_style_cache(TITLE_NOW_PLAYING);
            dirty = true;
            return;
        }
        sync_win32_widget_style(&vctx, TITLE_NOW_PLAYING, cfg);
        dirty |= sync_viewport_geometry(&vctx, cfg);

        let alpha = (cfg.opacity.clamp(0.2, 0.98) * 255.0) as u8;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 15, 20, alpha))
                    .stroke(Stroke::new(
                        1.0,
                        if cfg.click_through {
                            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 80)
                        } else {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 30)
                        },
                    ))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(12)),
            )
            .show(vui, |ui| {
                if !cfg.click_through {
                    let drag = ui.interact(
                        ui.max_rect(),
                        ui.scope_id().with("w_np_drag"),
                        Sense::drag(),
                    );
                    if drag.drag_started_by(egui::PointerButton::Primary) {
                        vctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                }

                ui.horizontal_centered(|ui| {
                    let art_url = snap
                        .current_track
                        .as_ref()
                        .and_then(|t| t.best_artwork_url());
                    draw_artwork(ui, images, art_url.as_deref(), 64.0, 10.0, accent, false);
                    ui.add_space(10.0);

                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            let title_w = (ui.available_width() - 26.0).max(40.0);
                            let title = snap
                                .current_track
                                .as_ref()
                                .map(|t| t.title.clone())
                                .unwrap_or_else(|| "Rustsound".to_string());
                            ui.add_sized(
                                [title_w, 18.0],
                                egui::Label::new(txt_bold(title, 13.0, Color32::WHITE)).truncate(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_btn(
                                    ui,
                                    "w_np_close",
                                    Icon::Close,
                                    Vec2::splat(20.0),
                                    11.0,
                                    Color32::TRANSPARENT,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                                    Color32::from_rgb(160, 165, 178),
                                    Color32::WHITE,
                                    6.0,
                                )
                                .clicked()
                                {
                                    cfg.enabled = false;
                                    clear_widget_style_cache(TITLE_NOW_PLAYING);
                                    dirty = true;
                                }
                            });
                        });

                        let artist = snap
                            .current_track
                            .as_ref()
                            .map(|t| t.user.display_name().to_string())
                            .unwrap_or_else(|| loc("Idle", "Ожидание").to_string());
                        ui.label(txt_reg(artist, 11.5, Color32::from_rgb(168, 174, 188)));
                        ui.add_space(6.0);

                        ui.horizontal(|ui| {
                            if icon_btn(
                                ui,
                                "w_prev",
                                Icon::SkipBack,
                                Vec2::splat(26.0),
                                13.0,
                                Color32::TRANSPARENT,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                                Color32::WHITE,
                                Color32::WHITE,
                                13.0,
                            )
                            .clicked()
                            {
                                audio.prev_track();
                            }
                            let play_icon = if snap.state.is_active() {
                                Icon::Pause
                            } else {
                                Icon::Play
                            };
                            if icon_btn(
                                ui,
                                "w_play",
                                play_icon,
                                Vec2::splat(28.0),
                                14.0,
                                Color32::WHITE,
                                Color32::from_rgb(230, 230, 235),
                                Color32::from_rgb(14, 15, 20),
                                Color32::from_rgb(14, 15, 20),
                                14.0,
                            )
                            .clicked()
                            {
                                audio.toggle_play_pause();
                            }
                            if icon_btn(
                                ui,
                                "w_next",
                                Icon::SkipForward,
                                Vec2::splat(26.0),
                                13.0,
                                Color32::TRANSPARENT,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                                Color32::WHITE,
                                Color32::WHITE,
                                13.0,
                            )
                            .clicked()
                            {
                                audio.next_track();
                            }
                        });
                    });
                });
            });
    });

    dirty
}

fn render_lyrics_widget(
    ctx: &Context,
    cfg: &mut DesktopWidgetConfig,
    snap: &PlaybackSnapshot,
    current_line: Option<&str>,
    accent: Color32,
) -> bool {
    let id = ViewportId::from_hash_of("rustsound_widget_lyrics");
    let vb = widget_viewport_builder(ctx, TITLE_LYRICS, cfg);
    let mut dirty = false;

    ctx.show_viewport_immediate(id, vb, |vui, _class| {
        let vctx = vui.ctx().clone();
        paint_opaque_background(&vctx);
        if vctx.input(|i| i.viewport().close_requested()) {
            cfg.enabled = false;
            clear_widget_style_cache(TITLE_LYRICS);
            dirty = true;
            return;
        }
        sync_win32_widget_style(&vctx, TITLE_LYRICS, cfg);
        dirty |= sync_viewport_geometry(&vctx, cfg);

        let alpha = (cfg.opacity.clamp(0.16, 0.96) * 255.0) as u8;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(12, 13, 18, alpha))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                    ))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::symmetric(14, 10)),
            )
            .show(vui, |ui| {
                if !cfg.click_through {
                    let drag = ui.interact(
                        ui.max_rect(),
                        ui.scope_id().with("w_lyr_drag"),
                        Sense::drag(),
                    );
                    if drag.drag_started_by(egui::PointerButton::Primary) {
                        vctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                }
                ui.horizontal(|ui| {
                    let track_w = (ui.available_width() - 24.0).max(40.0);
                    let track_lbl = snap
                        .current_track
                        .as_ref()
                        .map(|t| t.title.clone())
                        .unwrap_or_else(|| "Lyrics".to_string());
                    ui.add_sized(
                        [track_w, 16.0],
                        egui::Label::new(txt_med(track_lbl, 11.0, accent)).truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_btn(
                            ui,
                            "w_lyr_close",
                            Icon::Close,
                            Vec2::splat(18.0),
                            10.0,
                            Color32::TRANSPARENT,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                            Color32::from_rgb(160, 165, 178),
                            Color32::WHITE,
                            6.0,
                        )
                        .clicked()
                        {
                            cfg.enabled = false;
                            clear_widget_style_cache(TITLE_LYRICS);
                            dirty = true;
                        }
                    });
                });
                ui.add_space(6.0);
                let line = current_line.unwrap_or(loc(
                    "♪ No synced lyrics yet",
                    "♪ Текст песни пока не загружен",
                ));
                ui.vertical_centered(|ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(line)
                                .font(font_bold(17.0))
                                .color(Color32::WHITE),
                        )
                        .wrap(),
                    );
                });
            });
    });

    dirty
}

fn render_visualizer_widget(
    ctx: &Context,
    cfg: &mut DesktopWidgetConfig,
    snap: &PlaybackSnapshot,
    accent: Color32,
) -> bool {
    let id = ViewportId::from_hash_of("rustsound_widget_visualizer");
    let vb = widget_viewport_builder(ctx, TITLE_VISUALIZER, cfg);
    let mut dirty = false;

    ctx.show_viewport_immediate(id, vb, |vui, _class| {
        let vctx = vui.ctx().clone();
        paint_opaque_background(&vctx);
        if vctx.input(|i| i.viewport().close_requested()) {
            cfg.enabled = false;
            clear_widget_style_cache(TITLE_VISUALIZER);
            dirty = true;
            return;
        }
        sync_win32_widget_style(&vctx, TITLE_VISUALIZER, cfg);
        dirty |= sync_viewport_geometry(&vctx, cfg);

        let alpha = (cfg.opacity.clamp(0.16, 0.96) * 255.0) as u8;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(10, 11, 16, alpha))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                    ))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(10)),
            )
            .show(vui, |ui| {
                let rect = ui.max_rect();
                let close_r = Rect::from_min_size(
                    Pos2::new(rect.right() - 22.0, rect.top()),
                    Vec2::splat(20.0),
                );
                let cresp = ui.interact(close_r, ui.scope_id().with("w_vis_x"), Sense::click());
                if !cfg.click_through {
                    let drag = ui.interact(rect, ui.scope_id().with("w_vis_drag"), Sense::drag());
                    if !cresp.hovered() && drag.drag_started_by(egui::PointerButton::Primary) {
                        vctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                }

                let p = ui.painter();
                let bars = 32usize;
                let gap = 3.0;
                let bw = ((rect.width() - gap * (bars as f32 - 1.0)) / bars as f32).max(2.0);
                for i in 0..bars {
                    let s_idx = (i * snap.spectrum.len()) / bars;
                    let amp = snap.spectrum[s_idx].clamp(0.04, 1.0);
                    let h = amp * (rect.height() - 10.0);
                    let x = rect.left() + i as f32 * (bw + gap);
                    let bar_r =
                        Rect::from_min_size(Pos2::new(x, rect.bottom() - h), Vec2::new(bw, h));
                    let c =
                        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 220);
                    p.rect_filled(bar_r, CornerRadius::same(2), c);
                }

                if cresp.hovered() {
                    p.rect_filled(
                        close_r,
                        CornerRadius::same(6),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                    );
                }
                draw_icon(
                    p,
                    close_r.shrink(4.0),
                    Icon::Close,
                    if cresp.hovered() {
                        Color32::WHITE
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 165)
                    },
                );
                if cresp.clicked() {
                    cfg.enabled = false;
                    clear_widget_style_cache(TITLE_VISUALIZER);
                    dirty = true;
                }
            });
    });

    dirty
}

fn render_stats_widget(
    ctx: &Context,
    cfg: &mut DesktopWidgetConfig,
    stats: &StatsSummary,
    accent: Color32,
) -> bool {
    let id = ViewportId::from_hash_of("rustsound_widget_stats");
    let vb = widget_viewport_builder(ctx, TITLE_STATS, cfg);
    let mut dirty = false;

    ctx.show_viewport_immediate(id, vb, |vui, _class| {
        let vctx = vui.ctx().clone();
        paint_opaque_background(&vctx);
        if vctx.input(|i| i.viewport().close_requested()) {
            cfg.enabled = false;
            clear_widget_style_cache(TITLE_STATS);
            dirty = true;
            return;
        }
        sync_win32_widget_style(&vctx, TITLE_STATS, cfg);
        dirty |= sync_viewport_geometry(&vctx, cfg);

        let alpha = (cfg.opacity.clamp(0.2, 0.96) * 255.0) as u8;
        egui::CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 15, 20, alpha))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                    ))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(14)),
            )
            .show(vui, |ui| {
                if !cfg.click_through {
                    let drag = ui.interact(
                        ui.max_rect(),
                        ui.scope_id().with("w_st_drag"),
                        Sense::drag(),
                    );
                    if drag.drag_started_by(egui::PointerButton::Primary) {
                        vctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                }

                ui.horizontal(|ui| {
                    let (lr, _) = ui.allocate_exact_size(Vec2::new(24.0, 16.0), Sense::hover());
                    draw_brand_logo(&vctx, ui.painter(), lr, Color32::WHITE);
                    ui.label(txt_med(tr("stats.month"), 12.0, accent));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_btn(
                            ui,
                            "w_st_close",
                            Icon::Close,
                            Vec2::splat(20.0),
                            11.0,
                            Color32::TRANSPARENT,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                            Color32::from_rgb(160, 165, 178),
                            Color32::WHITE,
                            6.0,
                        )
                        .clicked()
                        {
                            cfg.enabled = false;
                            clear_widget_style_cache(TITLE_STATS);
                            dirty = true;
                        }
                    });
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{}", stats.total_minutes))
                                .font(font_bold(22.0))
                                .color(Color32::WHITE),
                        );
                        ui.label(
                            egui::RichText::new(tr("stats.minutes"))
                                .font(font_regular(10.5))
                                .color(Color32::from_rgb(160, 166, 180)),
                        );
                    });
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new(format!("{}", stats.total_plays))
                                .font(font_bold(22.0))
                                .color(Color32::WHITE),
                        );
                        ui.label(
                            egui::RichText::new(tr("stats.tracks_played"))
                                .font(font_regular(10.5))
                                .color(Color32::from_rgb(160, 166, 180)),
                        );
                    });
                });
                if let Some(top) = stats.top_artists.first() {
                    ui.add_space(6.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("#1 {}", top.artist))
                                .font(font_medium(12.0))
                                .color(Color32::from_rgb(230, 232, 240)),
                        )
                        .truncate(),
                    );
                }
            });
    });

    dirty
}
