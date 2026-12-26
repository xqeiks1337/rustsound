mod cards;
mod details;
mod library;

pub use cards::draw_track_collection;
use cards::*;
use details::*;
use library::*;

use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::{loc, tr};
use crate::icons::{Icon, draw_icon};
use crate::images::ImageStore;
use crate::kit::{circle_play_btn, contrast_fg, icon_btn, pill_btn, sc_nav_tab, sc_search_box};
use crate::state::{DataHub, FeedDurationFilter, LibraryTab, NavPage, TrackSortMode};
use crate::theme::{
    CardDensity, HomeSection, SC_BG_DARK, SC_ORANGE, UiMode, UiThemeState, WaveStyle,
};
use crate::views::queue_modals::attach_track_context_menu;
use crate::widgets::{
    WaveformParams, draw_artwork, draw_interactive_waveform, format_compact_num, format_time_ms,
};
use egui::{
    Align, Color32, CornerRadius, CursorIcon, Frame, Layout, Margin, Pos2, Rect, ScrollArea, Sense,
    Stroke, Ui, Vec2,
};
use rc_audio::{AudioEngine, PlaybackSnapshot};
use rc_core::{Playlist, Track};
use std::sync::Arc;

pub struct PageVisuals {
    pub is_classic: bool,
    pub is_light: bool,
    pub dynamic_accent_active: bool,
    pub accent: Color32,
    pub secondary_accent: Color32,
    pub wave_accent: Color32,
    pub card_bg: Color32,
    pub card_stroke: Color32,
    pub surface_btn: Color32,
    pub surface_hover: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub wave_unplayed: Color32,
    pub card_rounding: f32,
    pub button_rounding: f32,
    pub glow: f32,
    pub wave_style: WaveStyle,
    pub density: CardDensity,
    pub show_comments: bool,
    pub show_stats: bool,
    pub show_genres: bool,
}

/// Рендерит активную музыкальную страницу (Home Discover, Feed, Library, Search, Track Hero, Playlist Hero, Artist).
pub fn render_music_page(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    theme: &UiThemeState,
    vis: &PageVisuals,
) {
    match hub.page {
        NavPage::Home => render_home_page(ui, hub, audio, snap, images, theme, vis),
        NavPage::Feed => render_feed_page(ui, hub, audio, snap, images, vis),
        NavPage::Library => render_library_page(ui, hub, audio, snap, images, vis),
        NavPage::Search => render_search_page(ui, hub, audio, snap, images, vis),
        NavPage::TrackDetail => render_track_hero_page(ui, hub, audio, snap, images, vis),
        NavPage::Artist => render_artist_page(ui, hub, audio, snap, images, vis),
        NavPage::PlaylistDetail => render_playlist_hero_page(ui, hub, audio, snap, images, vis),
        NavPage::Reels => crate::views::reels_view::render_reels_page(
            ui,
            hub,
            audio,
            snap,
            images,
            vis.accent,
            vis.card_bg,
            vis.card_stroke,
            vis.text_primary,
            vis.text_secondary,
        ),
        NavPage::Friends => crate::views::friends_view::render_friends_page(
            ui,
            hub,
            audio,
            images,
            vis.accent,
            vis.card_bg,
            vis.card_stroke,
            vis.text_primary,
            vis.text_secondary,
        ),
        NavPage::Stats | NavPage::Settings => {}
    }
}

fn color_saturation(c: Color32) -> f32 {
    let r = c.r() as f32 / 255.0;
    let g = c.g() as f32 / 255.0;
    let b = c.b() as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    if max <= 0.0001 {
        0.0
    } else {
        (max - min) / max
    }
}

fn shift_hue_companion(c: Color32, deg: f32, is_light: bool) -> Color32 {
    let r = c.r() as f32 / 255.0;
    let g = c.g() as f32 / 255.0;
    let b = c.b() as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    if delta < 0.04 {
        return if is_light {
            Color32::from_rgb(84, 88, 98)
        } else {
            Color32::from_rgb(176, 182, 196)
        };
    }
    let mut h = if (max - r).abs() < 0.0001 {
        ((g - b) / delta).rem_euclid(6.0)
    } else if (max - g).abs() < 0.0001 {
        (b - r) / delta + 2.0
    } else {
        (r - g) / delta + 4.0
    };
    h = (h * 60.0 + deg).rem_euclid(360.0);
    let s = (delta / max).clamp(0.28, 0.78);
    let v = if is_light {
        max.clamp(0.32, 0.68)
    } else {
        max.clamp(0.68, 0.98)
    };
    let c_val = v * s;
    let x = c_val * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c_val;
    let (rr, gg, bb) = match (h / 60.0) as i32 {
        0 => (c_val, x, 0.0),
        1 => (x, c_val, 0.0),
        2 => (0.0, c_val, x),
        3 => (0.0, x, c_val),
        4 => (x, 0.0, c_val),
        _ => (c_val, 0.0, x),
    };
    Color32::from_rgb(
        ((rr + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((gg + m) * 255.0).round().clamp(0.0, 255.0) as u8,
        ((bb + m) * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

fn best_cta_fg(bg: Color32) -> Color32 {
    let lum = |c: u8| {
        let s = c as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let l = 0.2126 * lum(bg.r()) + 0.7152 * lum(bg.g()) + 0.0722 * lum(bg.b());
    let white_ratio = 1.05 / (l + 0.05);
    let dark_ratio = (l + 0.05) / (0.015 + 0.05);
    if dark_ratio >= white_ratio {
        Color32::from_rgb(17, 18, 20)
    } else {
        Color32::from_rgb(249, 250, 252)
    }
}

fn draw_my_wave_banner(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    theme: &UiThemeState,
    vis: &PageVisuals,
) {
    let profile = hub.prefs.performance_profile;
    let is_ultra_lite = matches!(profile, rc_ui_core::prefs::PerformanceProfile::UltraLite);
    let is_lite = profile.is_lite();

    let avail_w = ui.available_width();
    let wide = avail_w >= 520.0;
    let height = if is_ultra_lite {
        if wide { 148.0 } else { 142.0 }
    } else if wide {
        182.0
    } else {
        164.0
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, height), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }

    let playing = snap.personal_wave && snap.state.is_active();
    let motion = hub.prefs.animations_enabled && !is_lite;
    // Drive the wave from the existing playback clock so the card needs no extra repaint timer.
    let phase = if motion && snap.personal_wave {
        (snap.position_secs * 1.35).rem_euclid(std::f64::consts::TAU) as f32
    } else if motion {
        (ui.input(|i| i.time) * 0.42).rem_euclid(std::f64::consts::TAU) as f32
    } else {
        0.4
    };

    // Theme-first color architecture: Classic stays true to soundcloud.com monochrome;
    // Glass Studio pulls primary/secondary accents (and smoothly tracks album cover when dynamic accent is enabled).
    let primary = if vis.is_classic {
        if vis.is_light {
            Color32::from_rgb(24, 26, 32)
        } else {
            Color32::from_rgb(242, 244, 248)
        }
    } else {
        vis.accent
    };
    let is_mono_accent = color_saturation(primary) < 0.08;
    let secondary = if vis.is_classic {
        vis.secondary_accent
    } else if vis.dynamic_accent_active {
        shift_hue_companion(primary, 30.0, vis.is_light)
    } else if color_saturation(vis.secondary_accent) < 0.06 && !is_mono_accent {
        shift_hue_companion(primary, 26.0, vis.is_light)
    } else {
        vis.secondary_accent
    };

    let card_round_u8 = if vis.is_classic {
        16
    } else {
        vis.card_rounding.clamp(8.0, 24.0).round() as u8
    };
    let rounding = CornerRadius::same(card_round_u8);
    let btn_radius = if vis.is_classic {
        18.0
    } else {
        vis.button_rounding.clamp(8.0, 18.0)
    };

    // Base surface derives directly from the active theme polarity & tint.
    let base_surface = if vis.is_classic {
        if vis.is_light {
            Color32::from_rgb(243, 244, 247)
        } else {
            Color32::from_rgb(23, 25, 30)
        }
    } else {
        Color32::from_rgb(vis.card_bg.r(), vis.card_bg.g(), vis.card_bg.b())
    };
    let tint_mix = if vis.is_light {
        if is_mono_accent { 0.04 } else { 0.08 }
    } else if is_mono_accent {
        0.055
    } else {
        0.13
    };
    let surface_right = crate::kit::lerp_color(base_surface, primary, tint_mix);
    let surface_corner = crate::kit::lerp_color(base_surface, secondary, tint_mix * 1.15);
    let surface_left = if vis.is_light {
        crate::kit::lerp_color(base_surface, Color32::WHITE, 0.25)
    } else {
        crate::kit::lerp_color(base_surface, Color32::from_rgb(12, 13, 17), 0.18)
    };
    let card_alpha = if vis.is_classic {
        255
    } else {
        vis.card_bg.a().clamp(165, 248)
    };
    let surface_left_a = crate::theme::c32_with_alpha(surface_left, card_alpha);
    let _ = (surface_right, surface_corner);

    let fg = vis.text_primary;
    let muted = vis.text_secondary;
    let painter = ui.painter();

    // Round surface fill (no gradient leaking outside corners).
    painter.rect_filled(rect, rounding, surface_left_a);
    let clip_rect = ui.clip_rect().intersect(rect);
    let art_painter = painter.with_clip_rect(clip_rect);
    if !is_ultra_lite {
        // Seamless feathered tint from right to left (no hard vertical seam).
        let steps = if is_lite { 6usize } else { 14usize };
        let wash_base = if vis.is_light {
            if is_mono_accent { 10.0 } else { 22.0 }
        } else if is_mono_accent {
            14.0
        } else {
            24.0 + vis.glow.clamp(0.0, 1.0) * 26.0
        };
        let band_start = rect.left() + rect.width() * 0.22;
        let span = (rect.right() - band_start).max(1.0);
        for i in 0..steps {
            let t0 = i as f32 / steps as f32;
            let t1 = (i + 1) as f32 / steps as f32;
            let eased = t1 * t1 * (3.0 - 2.0 * t1);
            let a = (wash_base * eased * 0.65).round().clamp(0.0, 42.0) as u8;
            if a == 0 {
                continue;
            }
            let x0 = band_start + span * t0;
            let col = crate::kit::lerp_color(surface_right, surface_corner, t1);
            let band_rect = Rect::from_min_max(Pos2::new(x0, rect.top()), rect.max);
            let band_cr = CornerRadius {
                nw: 0,
                sw: 0,
                ne: card_round_u8,
                se: card_round_u8,
            };
            art_painter.rect_filled(band_rect, band_cr, crate::theme::c32_with_alpha(col, a));
        }

        // Soft radial ambient glow behind the wave art (scaled by theme glow + profile).
        if !is_lite {
            let glow_strength = if vis.is_classic {
                if playing { 0.48 } else { 0.26 }
            } else {
                (0.35 + vis.glow.clamp(0.0, 1.0) * 0.65) * if playing { 1.15 } else { 0.85 }
            };
            let breath = if motion && playing {
                1.0 + 0.08 * (phase * 1.4).sin()
            } else {
                1.0
            };
            let orb_center = Pos2::new(rect.right() - rect.width() * 0.22, rect.center().y);
            for (r_mul, a_base) in [
                (1.28_f32, 3.0_f32),
                (1.06, 4.0),
                (0.86, 5.0),
                (0.68, 6.0),
                (0.50, 7.0),
                (0.34, 8.0),
            ] {
                let rad = height * r_mul * breath;
                let a = (a_base * glow_strength * if vis.is_light { 0.50 } else { 1.0 })
                    .round()
                    .clamp(0.0, 24.0) as u8;
                art_painter.circle_filled(
                    orb_center,
                    rad,
                    crate::theme::c32_with_alpha(
                        crate::kit::lerp_color(primary, secondary, 0.35),
                        a,
                    ),
                );
            }
            if !is_mono_accent {
                art_painter.circle_filled(
                    Pos2::new(rect.right() - rect.width() * 0.08, rect.top() + 26.0),
                    height * 0.54,
                    crate::theme::c32_with_alpha(
                        secondary,
                        (18.0 * glow_strength * if vis.is_light { 0.45 } else { 1.0 })
                            .round()
                            .clamp(0.0, 36.0) as u8,
                    ),
                );
            }
        }
    }

    // Subtle hairline top specular bevel for hardware precision feel.
    if !is_ultra_lite && !vis.is_light {
        let bevel_rect = Rect::from_min_max(
            Pos2::new(rect.left() + card_round_u8 as f32 * 0.75, rect.top() + 1.0),
            Pos2::new(rect.right() - card_round_u8 as f32 * 0.75, rect.top() + 2.0),
        );
        if bevel_rect.width() > 24.0 {
            art_painter.rect_filled(
                bevel_rect,
                0.0,
                Color32::from_rgba_unmultiplied(255, 255, 255, 16),
            );
        }
    }

    let inset_x = if wide { 24.0 } else { 16.0 };
    let inset_y = if wide { 18.0 } else { 14.0 };
    let content_width = if wide {
        (rect.width() * 0.54).clamp(240.0, 440.0)
    } else {
        (rect.width() - 2.0 * inset_x).max(160.0)
    };
    let wave_left = if wide {
        rect.left() + inset_x + content_width - 12.0
    } else {
        rect.left() + rect.width() * 0.42
    };
    let wave_rect = Rect::from_min_max(
        Pos2::new(wave_left, rect.top() + 14.0),
        Pos2::new(rect.right() - 14.0, rect.bottom() - 14.0),
    );
    if is_ultra_lite {
        // Ultra-Lite: ultra-cheap clean flat accent bar at the left edge instead of wave geometry.
        art_painter.rect_filled(
            Rect::from_min_size(
                Pos2::new(rect.left(), rect.top() + 18.0),
                Vec2::new(3.0, (rect.height() - 36.0).max(20.0)),
            ),
            CornerRadius::same(2),
            crate::theme::c32_with_alpha(primary, 180),
        );
    } else {
        draw_wave_art_themed(
            &art_painter,
            wave_rect,
            phase,
            primary,
            secondary,
            vis.wave_style,
            &snap.spectrum,
            wide,
            playing,
            is_lite,
            vis.is_light,
        );
    }

    // Crisp outer border harmonizing card_stroke with accent tint.
    let border_col = crate::kit::lerp_color(
        vis.card_stroke,
        crate::theme::c32_with_alpha(primary, if vis.is_light { 78 } else { 88 }),
        if playing { 0.55 } else { 0.28 },
    );
    painter.rect_stroke(rect, rounding, Stroke::new(1.0, border_col), egui::StrokeKind::Inside);

    // Content block (status pill + artwork/emblem + title/subtitle + controls).
    let mut body = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(
                rect.min + Vec2::new(inset_x, inset_y),
                Vec2::new(content_width, height - inset_y * 1.4),
            ))
            .layout(Layout::top_down(Align::Min)),
    );

    // 1. Mood / status pill badge (pure vector dot + concise label).
    let (status_label, dot_col, badge_bg) = if snap.wave_loading {
        (
            loc("Tuning stream…", "Подбор треков…"),
            primary,
            crate::theme::c32_with_alpha(primary, if vis.is_light { 24 } else { 32 }),
        )
    } else if playing {
        (
            loc("On Air · My Wave", "В эфире · Поток"),
            primary,
            crate::theme::c32_with_alpha(primary, if vis.is_light { 26 } else { 36 }),
        )
    } else if snap.personal_wave {
        (
            loc("Paused", "На паузе"),
            muted,
            crate::theme::c32_with_alpha(fg, if vis.is_light { 14 } else { 18 }),
        )
    } else if vis.dynamic_accent_active && !vis.is_classic {
        (
            loc("Synced to cover", "Цвет обложки"),
            primary,
            crate::theme::c32_with_alpha(primary, if vis.is_light { 22 } else { 30 }),
        )
    } else {
        (
            loc("Made for you", "Персонально для тебя"),
            primary,
            crate::theme::c32_with_alpha(fg, if vis.is_light { 14 } else { 18 }),
        )
    };
    // Tight content-sized pill badge (never stretches full content width).
    let badge_fg = if playing { fg } else { muted };
    let badge_galley = body
        .painter()
        .layout_no_wrap(status_label.to_string(), crate::fonts::font_medium(11.0), badge_fg);
    let badge_size = Vec2::new(badge_galley.size().x + 28.0, 21.0);
    let (badge_rect, _) = body.allocate_exact_size(badge_size, Sense::hover());
    body.painter().rect(
        badge_rect,
        CornerRadius::same(10),
        badge_bg,
        Stroke::new(
            1.0,
            crate::theme::c32_with_alpha(
                if playing { primary } else { fg },
                if vis.is_light { 28 } else { 30 },
            ),
        ),
        egui::StrokeKind::Inside,
    );
    let pulse_a = if playing && motion {
        (175.0 + 80.0 * (phase * 2.2).sin().abs()).round() as u8
    } else {
        230
    };
    body.painter().circle_filled(
        Pos2::new(badge_rect.left() + 11.0, badge_rect.center().y),
        3.0,
        crate::theme::c32_with_alpha(dot_col, pulse_a),
    );
    body.painter().galley(
        Pos2::new(
            badge_rect.left() + 20.0,
            badge_rect.center().y - badge_galley.size().y * 0.5,
        ),
        badge_galley,
        badge_fg,
    );

    body.add_space(if wide { 10.0 } else { 8.0 });

    // 2. Hero title row with mini-cover (when wave track active) or crisp emblem tile.
    let track = snap.current_track.as_ref();
    let active_track = track.filter(|_| snap.personal_wave);
    let cover_sz = if wide { 52.0 } else { 42.0 };
    let cover_round = if theme.mode == UiMode::CustomGlassStudio && !theme.studio.rounded_artwork {
        4.0
    } else {
        10.0
    };

    body.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        if let Some(tr_item) = active_track {
            let art_url = tr_item.best_artwork_url();
            draw_artwork(
                ui,
                images,
                art_url.as_deref(),
                cover_sz,
                cover_round,
                primary,
                false,
            );
        } else {
            let (tile_r, _) = ui.allocate_exact_size(Vec2::splat(cover_sz), Sense::hover());
            let tile_fill = crate::theme::c32_with_alpha(primary, if vis.is_light { 24 } else { 28 });
            let tile_stroke = crate::theme::c32_with_alpha(primary, if vis.is_light { 44 } else { 52 });
            ui.painter().rect(
                tile_r,
                CornerRadius::same(cover_round as u8),
                tile_fill,
                Stroke::new(1.0, tile_stroke),
                egui::StrokeKind::Inside,
            );
            // Draw a crisp 3-bar wave emblem inside the hero tile.
            let c = tile_r.center();
            let bar_w = 3.2;
            let bar_gap = 4.2;
            for (idx, h_frac) in [0.28_f32, 0.50, 0.34, 0.22].iter().enumerate() {
                let x = c.x + (idx as f32 - 1.5) * (bar_w + bar_gap);
                let h = cover_sz * *h_frac;
                let br = Rect::from_center_size(Pos2::new(x, c.y), Vec2::new(bar_w, h));
                ui.painter().rect_filled(br, CornerRadius::same(2), primary);
            }
        }

        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add(
                egui::Label::new(txt_bold(
                    loc("My Wave", "Моя волна"),
                    if wide { 28.0 } else { 23.0 },
                    fg,
                ))
                .truncate(),
            );
            let description = if snap.wave_loading {
                loc("Picking tracks for your vibe…", "Подбираем треки под твой вкус…").into()
            } else if let Some(t) = active_track {
                format!("{} · {}", t.title, t.user.display_name())
            } else {
                loc("Endless mix tuned to your taste", "Бесконечный поток по твоим вкусам").into()
            };
            ui.add(egui::Label::new(txt_reg(description.as_str(), 12.5, muted)).truncate())
                .on_hover_text(description);
        });
    });

    body.add_space(if wide { 14.0 } else { 10.0 });

    // 3. Action bar: Play/Pause + Next + Like (when wave active) + styled '⋯' menu.
    body.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let action_label = if playing {
            loc("Pause", "Пауза")
        } else if snap.personal_wave {
            loc("Resume", "Продолжить")
        } else {
            loc("Start Wave", "Включить волну")
        };
        let play_hover = crate::kit::lerp_color(primary, if vis.is_light { Color32::from_gray(72) } else { Color32::WHITE }, 0.22);
        let play_fg = best_cta_fg(primary);
        let play = ui.add_enabled_ui(!snap.wave_loading, |ui| {
            pill_btn(
                ui,
                "my_wave_play",
                action_label,
                Some(if playing { Icon::Pause } else { Icon::Play }),
                Vec2::new(if wide { 132.0 } else { 112.0 }, 36.0),
                primary,
                play_hover,
                play_fg,
                None,
                btn_radius,
            )
        });
        if play.inner.clicked() {
            if snap.personal_wave {
                audio.toggle_play_pause();
            } else {
                audio.start_personal_wave(None);
            }
        }

        let ctrl_bg = crate::theme::c32_with_alpha(fg, if vis.is_light { 16 } else { 22 });
        let ctrl_hover = crate::theme::c32_with_alpha(fg, if vis.is_light { 28 } else { 38 });
        let ctrl_stroke = Some(crate::theme::c32_with_alpha(fg, if vis.is_light { 28 } else { 34 }));
        let ctrl_sz = Vec2::splat(36.0);

        if snap.personal_wave
            && !snap.wave_loading
            && icon_btn(
                ui,
                "my_wave_next",
                Icon::SkipForward,
                ctrl_sz,
                16.0,
                ctrl_bg,
                ctrl_hover,
                fg,
                fg,
                btn_radius.min(18.0),
            )
            .on_hover_text(loc("Next track", "Следующий трек"))
            .clicked()
        {
            audio.next_track();
        }

        if let Some(t) = active_track.filter(|t| !t.is_local() && !snap.wave_loading) {
            let liked = hub.liked_ids.contains(&t.id);
            let like_ic = if liked { Icon::HeartFilled } else { Icon::Heart };
            let like_col = if liked { primary } else { fg };
            if icon_btn(
                ui,
                "my_wave_like",
                like_ic,
                ctrl_sz,
                16.0,
                if liked {
                    crate::theme::c32_with_alpha(primary, if vis.is_light { 26 } else { 34 })
                } else {
                    ctrl_bg
                },
                ctrl_hover,
                like_col,
                like_col,
                btn_radius.min(18.0),
            )
            .on_hover_text(if liked {
                loc("Remove like", "Убрать лайк")
            } else {
                loc("Like track", "Нравится")
            })
            .clicked()
            {
                hub.toggle_like(t);
            }
        }

        if let Some(t) = track.filter(|t| !t.is_local() && !snap.wave_loading) {
            ui.scope(|ui| {
                ui.spacing_mut().button_padding = Vec2::new(10.0, 7.0);
                let visuals = ui.visuals_mut();
                let menu_round = CornerRadius::same(btn_radius.min(18.0) as u8);
                visuals.widgets.inactive.weak_bg_fill = ctrl_bg;
                visuals.widgets.inactive.bg_fill = ctrl_bg;
                visuals.widgets.inactive.corner_radius = menu_round;
                visuals.widgets.inactive.bg_stroke =
                    ctrl_stroke.map_or(Stroke::NONE, |c| Stroke::new(1.0, c));
                visuals.widgets.hovered.weak_bg_fill = ctrl_hover;
                visuals.widgets.hovered.bg_fill = ctrl_hover;
                visuals.widgets.hovered.corner_radius = menu_round;
                visuals.widgets.hovered.bg_stroke =
                    ctrl_stroke.map_or(Stroke::NONE, |c| Stroke::new(1.0, c));
                visuals.widgets.open.weak_bg_fill = ctrl_hover;
                visuals.widgets.open.bg_fill = ctrl_hover;
                visuals.widgets.open.corner_radius = menu_round;
                let menu_btn = ui
                    .menu_button(
                        egui::RichText::new("⋯")
                            .font(crate::fonts::font_semibold(17.0))
                            .color(fg),
                        |ui| {
                            if snap.personal_wave {
                                let liked = hub.liked_ids.contains(&t.id);
                                let label = if liked {
                                    loc("Remove like", "Убрать лайк")
                                } else {
                                    loc("Like", "Нравится")
                                };
                                if ui.button(label).clicked() {
                                    hub.toggle_like(t);
                                    ui.close();
                                }
                                if ui.button(loc("Less like this", "Меньше такого")).clicked() {
                                    audio.hide_wave_track(t.id);
                                    ui.close();
                                }
                            } else if ui
                                .button(loc("Start from this track", "Начать с текущего трека"))
                                .clicked()
                            {
                                audio.start_personal_wave(Some(t.id));
                                ui.close();
                            }
                        },
                    )
                    .response;
                menu_btn.on_hover_text(loc("Wave actions", "Действия волны"));
            });
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_wave_art_themed(
    painter: &egui::Painter,
    rect: Rect,
    phase: f32,
    primary: Color32,
    secondary: Color32,
    style: WaveStyle,
    spectrum: &[f32],
    wide: bool,
    playing: bool,
    is_lite: bool,
    is_light: bool,
) {
    if rect.width() < 28.0 || rect.height() < 28.0 {
        return;
    }
    let brightness = if wide {
        if is_light { 0.78 } else { 1.0 }
    } else if is_light {
        0.24
    } else {
        0.30
    };
    let center_y = rect.center().y;
    let max_half_h = rect.height() * 0.42;

    match style {
        WaveStyle::ClassicBars => {
            let bars = ((rect.width() / 6.5) as usize).clamp(16, 68);
            let spacing = rect.width() / bars as f32;
            let bar_w = (spacing * 0.44).clamp(2.2, 3.6);
            let split_y = center_y + max_half_h * 0.22;
            for i in 0..bars {
                let x = i as f32 / (bars - 1).max(1) as f32;
                let screen_x = rect.left() + (i as f32 + 0.5) * spacing;
                let env = (std::f32::consts::PI * x).sin().max(0.0).powf(0.58);
                let live_mod = 0.42
                    + 0.34 * (x * 11.0 - phase * 1.4).sin().abs()
                    + 0.24 * (x * 23.0 + phase * 0.9).cos().abs();
                let amp = (max_half_h * 1.15 * env * live_mod).max(3.5);
                let col = crate::kit::lerp_color(primary, secondary, x);
                let top_a = ((if playing { 215.0 } else { 145.0 }) * env.max(0.18) * brightness) as u8;
                let bot_a = ((if playing { 92.0 } else { 58.0 }) * env.max(0.15) * brightness) as u8;
                let top_rect = Rect::from_min_max(
                    Pos2::new(screen_x - bar_w * 0.5, (split_y - amp).max(rect.top())),
                    Pos2::new(screen_x + bar_w * 0.5, split_y - 1.0),
                );
                let bot_rect = Rect::from_min_max(
                    Pos2::new(screen_x - bar_w * 0.5, split_y + 1.0),
                    Pos2::new(screen_x + bar_w * 0.5, (split_y + amp * 0.38).min(rect.bottom())),
                );
                painter.rect_filled(top_rect, CornerRadius::same(2), crate::theme::c32_with_alpha(col, top_a));
                painter.rect_filled(bot_rect, CornerRadius::same(2), crate::theme::c32_with_alpha(col, bot_a));
            }
        }
        WaveStyle::MirroredBars => {
            let bars = ((rect.width() / 7.0) as usize).clamp(16, 68);
            let spacing = rect.width() / bars as f32;
            let scale = if wide { 1.0 } else { 0.62 };
            let mut upper = Vec::with_capacity(bars);
            let mut lower = Vec::with_capacity(bars);
            let mut ribbon = egui::Mesh::default();
            for i in 0..bars {
                let x = i as f32 / (bars - 1).max(1) as f32;
                let screen_x = rect.left() + (i as f32 + 0.5) * spacing;
                let taper = (std::f32::consts::PI * x).sin().max(0.0).powf(0.62);
                let drift = (x * 9.0 - phase).sin() * 14.0 * taper * scale;
                let h = (10.0 + (max_half_h * 0.72) * (x * 12.0 - phase).sin().abs()) * taper * scale;
                let top = Pos2::new(screen_x, center_y + drift - h);
                let bottom = Pos2::new(screen_x, center_y + drift + h);
                upper.push(top);
                lower.push(bottom);
                if !is_lite {
                    let col = crate::kit::lerp_color(primary, secondary, x);
                    let fade = taper * brightness;
                    ribbon.colored_vertex(top, crate::theme::c32_with_alpha(col, (58.0 * fade) as u8));
                    ribbon.colored_vertex(bottom, crate::theme::c32_with_alpha(col, (18.0 * fade) as u8));
                    if i > 0 {
                        let v = i as u32 * 2;
                        ribbon.add_triangle(v - 2, v - 1, v);
                        ribbon.add_triangle(v, v - 1, v + 1);
                    }
                }
            }
            if !is_lite {
                painter.add(ribbon);
            }
            for (i, (&top, &bottom)) in upper.iter().zip(&lower).enumerate() {
                let x = i as f32 / (bars - 1).max(1) as f32;
                let col = crate::kit::lerp_color(primary, secondary, x);
                let stagger = 0.68 + 0.32 * (x * 43.0 - phase * 1.9).sin().abs();
                let op = (std::f32::consts::PI * x).sin().max(0.0) * brightness;
                let len = top.distance(bottom) * stagger;
                let bar = Rect::from_center_size(top.lerp(bottom, 0.5), Vec2::new(2.4, len));
                painter.rect_filled(bar, 2.0, crate::theme::c32_with_alpha(col, (175.0 * op) as u8));
            }
            if !is_lite {
                let edge_a = ((if playing { 165.0 } else { 110.0 }) * brightness) as u8;
                let shadow = crate::theme::c32_with_alpha(primary, (42.0 * brightness) as u8);
                painter.add(egui::Shape::line(lower, Stroke::new(1.2, shadow)));
                painter.add(egui::Shape::line(upper.clone(), Stroke::new(4.5, shadow)));
                painter.add(egui::Shape::line(
                    upper,
                    Stroke::new(1.5, crate::theme::c32_with_alpha(secondary, edge_a)),
                ));
            }
        }
        WaveStyle::NeonCurve => {
            let steps = 56usize;
            for (layer, (freq, amp_mul, phase_mul, width_px, a_mul)) in [
                (1.6_f32, 0.68_f32, 1.0_f32, 2.2_f32, 0.95_f32),
                (2.3_f32, 0.44_f32, -0.7_f32, 1.4_f32, 0.55_f32),
            ]
            .iter()
            .enumerate()
            {
                let mut pts = Vec::with_capacity(steps);
                let mut fill_mesh = egui::Mesh::default();
                for i in 0..steps {
                    let x = i as f32 / (steps - 1) as f32;
                    let sx = rect.left() + x * rect.width();
                    let env = (std::f32::consts::PI * x).sin().max(0.0).powf(0.7);
                    let y = center_y
                        + ((x * std::f32::consts::TAU * *freq - phase * *phase_mul).sin()
                            * max_half_h
                            * *amp_mul
                            * env);
                    let p = Pos2::new(sx, y);
                    pts.push(p);
                    if !is_lite && layer == 0 {
                        let col = crate::kit::lerp_color(primary, secondary, x);
                        fill_mesh.colored_vertex(
                            p,
                            crate::theme::c32_with_alpha(col, (56.0 * env * brightness) as u8),
                        );
                        fill_mesh.colored_vertex(
                            Pos2::new(sx, rect.bottom()),
                            crate::theme::c32_with_alpha(col, 0),
                        );
                        if i > 0 {
                            let v = i as u32 * 2;
                            fill_mesh.add_triangle(v - 2, v - 1, v);
                            fill_mesh.add_triangle(v, v - 1, v + 1);
                        }
                    }
                }
                if !is_lite && layer == 0 {
                    painter.add(fill_mesh);
                    painter.add(egui::Shape::line(
                        pts.clone(),
                        Stroke::new(
                            7.0,
                            crate::theme::c32_with_alpha(primary, (36.0 * brightness) as u8),
                        ),
                    ));
                }
                let line_col = if layer == 0 { primary } else { secondary };
                painter.add(egui::Shape::line(
                    pts,
                    Stroke::new(
                        *width_px,
                        crate::theme::c32_with_alpha(
                            line_col,
                            ((if playing { 215.0 } else { 150.0 }) * *a_mul * brightness) as u8,
                        ),
                    ),
                ));
            }
        }
        WaveStyle::LiveFftSpectrum => {
            let bars = ((rect.width() / 7.5) as usize).clamp(16, 48);
            let spacing = rect.width() / bars as f32;
            let bar_w = (spacing * 0.56).clamp(3.0, 6.0);
            let base_y = rect.bottom() - 16.0;
            let max_h = (rect.height() - 28.0).max(24.0);
            let spec_len = spectrum.len().max(1);
            for i in 0..bars {
                let x = i as f32 / (bars - 1).max(1) as f32;
                let screen_x = rect.left() + (i as f32 + 0.5) * spacing;
                let env = (std::f32::consts::PI * x).sin().max(0.0).powf(0.45);
                let live_energy = if playing && !spectrum.is_empty() {
                    let idx = ((x * (spec_len - 1) as f32).round() as usize).min(spec_len - 1);
                    spectrum[idx].clamp(0.04, 1.0)
                } else {
                    (0.18 + 0.36 * (x * 8.5 - phase).sin().abs() + 0.14 * (x * 19.0 + phase * 0.5).cos().abs())
                        * env.max(0.25)
                };
                let h = (max_h * (0.14 + 0.86 * live_energy) * (0.35 + 0.65 * env)).max(4.0);
                let col = crate::kit::lerp_color(primary, secondary, x);
                let bar = Rect::from_min_max(
                    Pos2::new(screen_x - bar_w * 0.5, (base_y - h).max(rect.top())),
                    Pos2::new(screen_x + bar_w * 0.5, base_y),
                );
                let alpha = ((if playing { 210.0 } else { 140.0 }) * brightness * (0.45 + 0.55 * env)) as u8;
                painter.rect_filled(bar, CornerRadius::same(2), crate::theme::c32_with_alpha(col, alpha));
                if !is_lite {
                    let refl = Rect::from_min_max(
                        Pos2::new(screen_x - bar_w * 0.5, base_y + 2.0),
                        Pos2::new(screen_x + bar_w * 0.5, (base_y + 2.0 + h * 0.18).min(rect.bottom())),
                    );
                    painter.rect_filled(refl, CornerRadius::same(1), crate::theme::c32_with_alpha(col, alpha / 4));
                }
            }
        }
    }
}

fn render_home_page(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    theme: &UiThemeState,
    vis: &PageVisuals,
) {
    let order = if theme.mode == UiMode::CustomGlassStudio {
        theme.studio.section_order.clone()
    } else {
        vec![
            HomeSection::ShelvesAndCharts,
            HomeSection::StreamPreview,
            HomeSection::LikesQuickRow,
            HomeSection::OfflineReady,
        ]
    };

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(txt_bold(tr("home.discover"), 24.0, vis.text_primary));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if hub.loading_home {
                        ui.spinner();
                    }
                    if ui
                        .add_enabled_ui(!hub.loading_home, |ui| {
                            icon_btn(
                                ui,
                                "home_refresh",
                                Icon::Refresh,
                                Vec2::splat(36.0),
                                22.0,
                                Color32::TRANSPARENT,
                                vis.surface_hover,
                                vis.text_secondary,
                                vis.text_primary,
                                6.0,
                            )
                            .on_hover_text(loc("Refresh home shelves", "Обновить подборки"))
                        })
                        .inner
                        .clicked()
                    {
                        hub.refresh_initial_library();
                    }
                });
            });
            ui.add_space(22.0);

            draw_my_wave_banner(ui, hub, audio, snap, images, theme, vis);
            ui.add_space(22.0);

            let mut shown_mix_ids = std::collections::HashSet::<String>::new();
            if !hub.loading_home || !hub.home_shelves.is_empty() {
                let mut mixes = Vec::new();
                for shelf in &hub.home_shelves {
                    let shelf_name = shelf.title.to_lowercase();
                    let is_mix_shelf = shelf_name.contains("mix")
                        || shelf_name.contains("микс")
                        || shelf_name.contains("made for");
                    for playlist in &shelf.playlists {
                        let name = playlist.title.to_lowercase();
                        let is_system_mix = playlist.kind.as_deref() == Some("system-playlist")
                            || playlist
                                .urn
                                .as_deref()
                                .is_some_and(|u| u.contains("system-playlists"));
                        if (is_mix_shelf
                            || is_system_mix
                            || name.contains("mix")
                            || name.contains("микс"))
                            && shown_mix_ids.insert(DataHub::home_playlist_key(playlist))
                        {
                            mixes.push(playlist.clone());
                        }
                    }
                }
                ui.label(txt_bold(loc("SoundCloud mixes", "Миксы SoundCloud"), 18.0, vis.text_primary));
                ui.add_space(10.0);
                if mixes.is_empty() {
                    let empty_msg = if let Some(ref err) = hub.home_error {
                        format!(
                            "{} ({err})",
                            loc("Could not load mixes", "Не удалось загрузить миксы")
                        )
                    } else {
                        loc(
                            "SoundCloud has not returned any mixes.",
                            "SoundCloud пока не вернул миксы.",
                        )
                        .to_string()
                    };
                    ui.label(txt_reg(empty_msg, 12.0, vis.text_secondary));
                } else {
                    draw_borderless_playlist_row(ui, 99001, &mixes, hub, images, vis);
                }
                ui.add_space(24.0);
            }

            if hub.loading_home && hub.home_shelves.is_empty() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.add_space(8.0);
                    ui.label(txt_reg(
                        loc(
                            "Loading SoundCloud selections…",
                            "Загружаем подборки SoundCloud…",
                        ),
                        13.0,
                        vis.text_secondary,
                    ));
                });
                ui.add_space(16.0);
            }

            for sec in order {
                match sec {
                    HomeSection::ShelvesAndCharts => {
                        let shelves = hub.home_shelves.clone();
                        for (s_idx, shelf) in shelves.iter().enumerate() {
                            let unique_playlists: Vec<Playlist> = shelf
                                .playlists
                                .iter()
                                .filter(|p| !shown_mix_ids.contains(&DataHub::home_playlist_key(p)))
                                .cloned()
                                .collect();
                            if unique_playlists.is_empty() && shelf.tracks.is_empty() {
                                continue;
                            }
                            ui.label(txt_bold(&shelf.title, 18.0, vis.text_primary));
                            if let Some(ref sub) = shelf.subtitle {
                                ui.add_space(2.0);
                                ui.label(txt_reg(sub, 12.0, vis.text_secondary));
                            }
                            ui.add_space(12.0);

                            if !unique_playlists.is_empty() {
                                draw_borderless_playlist_row(
                                    ui,
                                    s_idx,
                                    &unique_playlists,
                                    hub,
                                    images,
                                    vis,
                                );
                                ui.add_space(24.0);
                            }

                            if !shelf.tracks.is_empty() {
                                if vis.is_classic {
                                    // Настоящий Discover на soundcloud.com: чистая горизонтальная полка квадратных плиток без рамок!
                                    draw_borderless_track_row(
                                        ui,
                                        s_idx,
                                        &shelf.tracks,
                                        hub,
                                        audio,
                                        snap,
                                        images,
                                        vis,
                                    );
                                } else {
                                    let preview: Vec<Track> =
                                        shelf.tracks.iter().take(10).cloned().collect();
                                    draw_track_collection(
                                        ui, &preview, hub, audio, snap, images, vis,
                                    );
                                }
                                ui.add_space(26.0);
                            }
                        }
                    }
                    HomeSection::StreamPreview => {
                        if !hub.stream_items.is_empty() {
                            ui.horizontal(|ui| {
                                ui.label(txt_bold("Свежее из подписок", 18.0, vis.text_primary));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(txt_med(
                                                "Открыть Feed",
                                                12.0,
                                                vis.text_secondary,
                                            ))
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        hub.page = NavPage::Feed;
                                    }
                                });
                            });
                            ui.add_space(12.0);
                            let tracks: Vec<Track> = hub
                                .stream_items
                                .iter()
                                .take(12)
                                .map(|f| f.track.clone())
                                .collect();
                            if vis.is_classic {
                                draw_borderless_track_row(
                                    ui, 901, &tracks, hub, audio, snap, images, vis,
                                );
                            } else {
                                draw_track_collection(
                                    ui,
                                    &tracks[..tracks.len().min(6)],
                                    hub,
                                    audio,
                                    snap,
                                    images,
                                    vis,
                                );
                            }
                            ui.add_space(26.0);
                        }
                    }
                    HomeSection::LikesQuickRow => {
                        if !hub.likes.is_empty() {
                            ui.horizontal(|ui| {
                                ui.label(txt_bold("Твои недавние лайки", 18.0, vis.text_primary));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(txt_med(
                                                "Все лайки",
                                                12.0,
                                                vis.text_secondary,
                                            ))
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        hub.page = NavPage::Library;
                                        hub.library_tab = LibraryTab::Likes;
                                    }
                                });
                            });
                            ui.add_space(12.0);
                            let liked: Vec<Track> = hub.likes.iter().take(12).cloned().collect();
                            if vis.is_classic {
                                draw_borderless_track_row(
                                    ui, 902, &liked, hub, audio, snap, images, vis,
                                );
                            } else {
                                draw_track_collection(
                                    ui,
                                    &liked[..liked.len().min(6)],
                                    hub,
                                    audio,
                                    snap,
                                    images,
                                    vis,
                                );
                            }
                            ui.add_space(26.0);
                        }
                    }
                    HomeSection::OfflineReady => {
                        if !hub.offline.is_empty() {
                            ui.label(txt_bold("Оффлайн на этом ПК", 18.0, vis.text_primary));
                            ui.add_space(12.0);
                            let off: Vec<Track> = hub
                                .offline
                                .iter()
                                .take(8)
                                .map(|o| o.track.clone())
                                .collect();
                            draw_borderless_track_row(ui, 903, &off, hub, audio, snap, images, vis);
                            ui.add_space(26.0);
                        }
                    }
                }
            }
            ui.add_space(28.0);
        });
}

/// Лента подписок (`Feed` — фильтры репостов/миксов, пагинация `next_href`, оранжево-белая волна, без рекламы).
fn render_feed_page(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(txt_bold(loc("Feed", "Лента"), 24.0, vis.text_primary));
                ui.add_space(8.0);
                ui.label(txt_reg(
                    loc(
                        "Fresh drops & reposts, ad-free",
                        "Новые треки и репосты без рекламы",
                    ),
                    13.0,
                    vis.text_secondary,
                ));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(
                        ui,
                        "feed_ref",
                        Icon::Refresh,
                        Vec2::splat(30.0),
                        15.0,
                        Color32::TRANSPARENT,
                        vis.surface_hover,
                        vis.text_secondary,
                        vis.text_primary,
                        6.0,
                    )
                    .clicked()
                    {
                        hub.load_stream();
                    }
                });
            });

            // Фильтры ленты: Скрыть репосты + Длительность (треки <10 мин / миксы >15 мин)
            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                let rep_bg = if hub.feed_hide_reposts {
                    Color32::WHITE
                } else {
                    vis.surface_btn
                };
                if pill_btn(
                    ui,
                    "feed_no_rep",
                    loc("Hide Reposts", "Без репостов"),
                    None,
                    Vec2::new(118.0, 28.0),
                    rep_bg,
                    vis.surface_hover,
                    if hub.feed_hide_reposts {
                        contrast_fg(rep_bg)
                    } else {
                        vis.text_primary
                    },
                    None,
                    14.0,
                )
                .clicked()
                {
                    hub.feed_hide_reposts = !hub.feed_hide_reposts;
                    hub.only_reposts = false;
                }
                if ui.selectable_label(hub.only_reposts, loc("Reposts only", "Только репосты")).clicked() {
                    hub.only_reposts = !hub.only_reposts;
                    hub.feed_hide_reposts = false;
                }
                for (df, lbl) in [
                    (FeedDurationFilter::All, loc("All", "Все")),
                    (
                        FeedDurationFilter::TracksUnder10m,
                        loc("Tracks <10m", "Треки <10 мин"),
                    ),
                    (
                        FeedDurationFilter::MixesOver15m,
                        loc("Mixes >15m", "Миксы >15 мин"),
                    ),
                ] {
                    let act = hub.feed_dur_filter == df;
                    let bg = if act { Color32::WHITE } else { vis.surface_btn };
                    if pill_btn(
                        ui,
                        ("feed_df", df as u8),
                        lbl,
                        None,
                        Vec2::new(72.0, 28.0),
                        bg,
                        vis.surface_hover,
                        if act {
                            contrast_fg(bg)
                        } else {
                            vis.text_primary
                        },
                        None,
                        14.0,
                    )
                    .clicked()
                    {
                        hub.feed_dur_filter = df;
                    }
                }
            });
            ui.add_space(16.0);

            if hub.loading_stream && hub.stream_items.is_empty() {
                ui.spinner();
            } else if hub.stream_items.is_empty() {
                ui.label(txt_reg(
                    "В ленте пока пусто — подпишись на артистов через Поиск.",
                    13.5,
                    vis.text_secondary,
                ));
            } else {
                let filtered: Vec<_> = hub
                    .stream_items
                    .iter()
                    .filter(|item| {
                        if (hub.feed_hide_reposts && item.is_repost) || (hub.only_reposts && !item.is_repost) {
                            return false;
                        }
                        let secs = item.track.duration_ms() / 1000;
                        match hub.feed_dur_filter {
                            FeedDurationFilter::All => true,
                            FeedDurationFilter::TracksUnder10m => secs < 600,
                            FeedDurationFilter::MixesOver15m => secs >= 900,
                        }
                    })
                    .cloned()
                    .collect();

                if filtered.is_empty() {
                    ui.label(txt_reg(
                        loc(
                            "No items match active filters.",
                            "По выбранным фильтрам ничего не найдено.",
                        ),
                        13.0,
                        vis.text_secondary,
                    ));
                } else {
                    let tracks: Vec<Track> = filtered.iter().map(|i| i.track.clone()).collect();
                    for (idx, item) in filtered.iter().enumerate() {
                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                            draw_icon(
                                ui.painter(),
                                ir,
                                if item.is_repost {
                                    Icon::Repost
                                } else {
                                    Icon::Feed
                                },
                                vis.text_secondary,
                            );
                            ui.label(txt_reg(
                                if item.is_repost {
                                    format!("{} сделал репост", item.actor_name)
                                } else {
                                    format!("{} выложил трек", item.actor_name)
                                },
                                11.5,
                                vis.text_secondary,
                            ));
                        });
                        ui.add_space(6.0);
                        draw_sc_stream_track(
                            ui,
                            &item.track,
                            &tracks,
                            idx,
                            hub,
                            audio,
                            snap,
                            images,
                            vis,
                        );
                        ui.add_space(22.0);
                    }
                }

                if hub.stream_next_href.is_some() {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        if pill_btn(
                            ui,
                            "feed_load_more",
                            if hub.loading_stream {
                                loc("Loading...", "Загружаем...")
                            } else {
                                loc("Load more", "Загрузить ещё")
                            },
                            None,
                            Vec2::new(160.0, 34.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            17.0,
                        )
                        .clicked()
                        {
                            hub.load_more_stream();
                        }
                    });
                }
            }
            ui.add_space(96.0);
        });
}

