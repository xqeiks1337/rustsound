use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::icons::Icon;
use crate::images::ImageStore;
use crate::kit::{contrast_fg, icon_btn, pill_btn, sc_scrubber};
use crate::state::DataHub;
use crate::theme::SC_ORANGE;
use crate::widgets::{draw_artwork, format_time_secs};
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, Sense, Stroke, Ui, Vec2,
};
use rc_audio::{AudioEngine, PlaybackSnapshot};
use std::sync::Arc;

/// Вертикальная лента музыкальных «Рилсов / Открытий» (свайп колёсиком / ↑↓, мгновенный старт с дропа ~32%).
#[allow(clippy::too_many_arguments)]
pub fn render_reels_page(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    accent: Color32,
    surface: Color32,
    border: Color32,
    text_primary: Color32,
    text_secondary: Color32,
) {
    if hub.reels_tracks.is_empty() && !hub.loading_reels {
        hub.load_reels(false);
    }

    let brand_hi = if accent == Color32::WHITE {
        SC_ORANGE
    } else {
        accent
    };

    // Handle Up/Down keyboard navigation inside Reels
    let mut step_delta: i32 = 0;
    if !ui.ctx().egui_wants_keyboard_input() {
        ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowDown) || i.key_pressed(egui::Key::J) {
                step_delta = 1;
            } else if i.key_pressed(egui::Key::ArrowUp) || i.key_pressed(egui::Key::K) {
                step_delta = -1;
            }
        });
    }

    // Coalesce touchpad momentum and wheel bursts into one card change.
    let wheel_key = ui.scope_id().with("reels_wheel");
    let (dy, now) = ui.input(|i| (i.smooth_scroll_delta.y, i.time));
    if dy != 0.0 && ui.rect_contains_pointer(ui.available_rect_before_wrap()) {
        let (last, sum) = ui.data(|d| d.get_temp::<(f64,f32)>(wheel_key)).unwrap_or((-1.0,0.0));
        let mut delta = sum + dy;
        let mut stamp = last;
        if delta.abs() >= 16.0 && now-last >= 0.30 {
            step_delta = if delta < 0.0 { 1 } else { -1 };
            stamp = now;
            delta = 0.0;
        }
        ui.data_mut(|d| d.insert_temp(wheel_key,(stamp,delta)));
    }
    ui.vertical_centered(|ui| {
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            ui.label(txt_bold(
                loc("Music Reels · Discovery", "Рилсы · Открытия"),
                22.0,
                text_primary,
            ));
            ui.add_space(10.0);
            ui.label(txt_reg(
                loc(
                    "Instant drop preview tailored to your taste (↑ / ↓ to swipe)",
                    "Мгновенный старт с дропа под твой вкус (листай ↑ / ↓)",
                ),
                12.5,
                text_secondary,
            ));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(16.0);
                if pill_btn(
                    ui,
                    "reels_reload",
                    loc("Fresh Mix", "Обновить ленту"),
                    Some(Icon::Refresh),
                    Vec2::new(140.0, 30.0),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                    text_primary,
                    None,
                    15.0,
                )
                .clicked()
                {
                    hub.reels_retry = None;
                    hub.load_reels(false);
                }
            });
        });

        ui.add_space(16.0);

        if let Some(at) = hub.reels_retry {
            let wait = at.saturating_duration_since(std::time::Instant::now());
            if !wait.is_zero() {
                ui.label(format!("{} {} с", loc("Next check in", "Повтор через"),wait.as_secs()+1));
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
        }
        if hub.loading_reels && hub.reels_tracks.is_empty() {
            ui.add_space(60.0);
            ui.spinner();
            ui.add_space(10.0);
            ui.label(txt_reg(
                loc(
                    "Building your Reels feed...",
                    "Собираем рилсы под твой стиль...",
                ),
                14.0,
                text_secondary,
            ));
            return;
        }

        if hub.reels_tracks.is_empty() {
            ui.add_space(60.0);
            ui.label(txt_reg(
                loc(
                    "No reels available yet. Like a few tracks first!",
                    "Пока нет треков для рилсов — лайкни пару песен!",
                ),
                14.0,
                text_secondary,
            ));
            return;
        }

        if hub.reels_pending_step && !hub.loading_reels && step_delta == 0
            && hub.reels_index + 1 < hub.reels_tracks.len() {
            step_delta = 1;
        }
        if step_delta != 0 {
            hub.reels_pending_step = step_delta > 0 && hub.reels_index + 1 == hub.reels_tracks.len();
            let max_i = hub.reels_tracks.len().saturating_sub(1);
            let next_i = (hub.reels_index as i32 + step_delta).clamp(0, max_i as i32) as usize;
            if next_i != hub.reels_index {
                hub.reels_index = next_i;
                let tr = hub.reels_tracks[next_i].clone();
                let drop_offset = (tr.duration_ms() as f64 / 1000.0 * 0.32).min(75.0);
                audio.play_at_offset(hub.reels_tracks.clone(), next_i, drop_offset);
            }
        }

        if hub.reels_index + 8 >= hub.reels_tracks.len() && !hub.loading_reels {
            hub.load_reels(true);
        }

        let cur_idx = hub.reels_index.min(hub.reels_tracks.len() - 1);
        let tr = hub.reels_tracks[cur_idx].clone();
        let is_this_playing = snap.current_track.as_ref().is_some_and(|c| c.id == tr.id);
        let liked = hub.liked_ids.contains(&tr.id);
        let reposted = hub.reposted_ids.contains(&tr.id);

        let card_w = (ui.available_width() - 48.0).clamp(380.0, 620.0);
        Frame::new()
            .fill(surface)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(22))
            .inner_margin(Margin::symmetric(28, 24))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.set_width(card_w - 56.0);

                    // Top counter & genre pill
                    ui.horizontal(|ui| {
                        ui.label(txt_semi(
                            format!("#{}  ·  {}", hub.reels_base + cur_idx + 1, if hub.loading_reels { "…" } else { "∞" }),
                            12.0,
                            text_secondary,
                        ));
                        if let Some(ref g) = tr.genre
                            && !g.trim().is_empty()
                        {
                            ui.add_space(8.0);
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 16))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(8, 2))
                                .show(ui, |ui| {
                                    ui.label(txt_med(g.trim(), 11.0, text_primary));
                                });
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if pill_btn(
                                ui,
                                "reel_open_detail",
                                loc("Open Track", "Открыть трек"),
                                None,
                                Vec2::new(112.0, 26.0),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                                Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                                text_primary,
                                None,
                                13.0,
                            )
                            .clicked()
                            {
                                hub.open_track_hero(tr.clone());
                            }
                        });
                    });

                    ui.add_space(16.0);

                    // Giant square cover artwork
                    let art_sz = (card_w - 140.0).clamp(220.0, 310.0);
                    let art_url = tr.best_artwork_url();
                    let cov_rect = draw_artwork(
                        ui,
                        images,
                        art_url.as_deref(),
                        art_sz,
                        16.0,
                        brand_hi,
                        false,
                    );
                    if ui
                        .interact(
                            cov_rect,
                            ui.scope_id().with(("reel_cov", tr.id)),
                            Sense::click(),
                        )
                        .clicked()
                    {
                        if is_this_playing {
                            audio.toggle_play_pause();
                        } else {
                            let drop_offset =
                                (tr.duration_ms() as f64 / 1000.0 * 0.32).min(75.0);
                            audio.play_at_offset(hub.reels_tracks.clone(), cur_idx, drop_offset);
                        }
                    }

                    ui.add_space(14.0);
                    ui.label(txt_bold(&tr.title, 19.0, text_primary));
                    ui.add_space(3.0);
                    if ui
                        .add(
                            egui::Button::new(txt_med(
                                tr.user.display_name(),
                                14.0,
                                text_secondary,
                            ))
                            .frame(false),
                        )
                        .clicked()
                    {
                        hub.open_artist(tr.user.id);
                    }

                    ui.add_space(12.0);
                    // Live mini spectrum
                    let (spec_r, _) =
                        ui.allocate_exact_size(Vec2::new(art_sz, 32.0), Sense::hover());
                    let bars = 32usize;
                    let gap = 3.0;
                    let bw = ((spec_r.width() - gap * (bars as f32 - 1.0)) / bars as f32).max(2.0);
                    for i in 0..bars {
                        let amp = if is_this_playing {
                            snap.spectrum[(i * snap.spectrum.len()) / bars].clamp(0.08, 1.0)
                        } else {
                            0.12
                        };
                        let h = amp * spec_r.height();
                        let x = spec_r.left() + i as f32 * (bw + gap);
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                Pos2::new(x, spec_r.bottom() - h),
                                Vec2::new(bw, h),
                            ),
                            CornerRadius::same(2),
                            if is_this_playing {
                                brand_hi
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 60)
                            },
                        );
                    }

                    if is_this_playing {
                        ui.add_space(6.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(art_sz, 22.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.label(txt_med(
                                    format_time_secs(snap.position_secs),
                                    11.0,
                                    brand_hi,
                                ));
                                let prog = if snap.duration_secs > 0.1 {
                                    (snap.position_secs / snap.duration_secs).clamp(0.0, 1.0) as f32
                                } else {
                                    0.0
                                };
                                if let Some(sf) = sc_scrubber(
                                    ui,
                                    "reel_scrub",
                                    prog,
                                    snap.buffered_fraction,
                                    (art_sz - 84.0).max(80.0),
                                    brand_hi,
                                ) {
                                    audio.seek_fraction(sf);
                                }
                                ui.label(txt_reg(
                                    format_time_secs(snap.duration_secs),
                                    11.0,
                                    text_secondary,
                                ));
                            },
                        );
                    }

                    ui.add_space(16.0);
                    // Primary Controls: Prev Reel · Play Drop · Like · Add Playlist · Repost · Next Reel
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(10.0, 8.0);
                        if pill_btn(
                            ui,
                            "reel_prev",
                            loc("Prev", "Назад"),
                            Some(Icon::ArrowLeft),
                            Vec2::new(96.0, 36.0),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                            text_primary,
                            None,
                            18.0,
                        )
                        .clicked()
                            && cur_idx > 0
                        {
                            hub.reels_pending_step = false;
                            hub.reels_index = cur_idx - 1;
                            let prev_tr = hub.reels_tracks[hub.reels_index].clone();
                            let drop_offset =
                                (prev_tr.duration_ms() as f64 / 1000.0 * 0.32).min(75.0);
                            audio.play_at_offset(
                                hub.reels_tracks.clone(),
                                hub.reels_index,
                                drop_offset,
                            );
                        }

                        let play_lbl = if is_this_playing && snap.state.is_active() {
                            loc("Pause", "Пауза")
                        } else {
                            loc("Play Drop", "Слушать дроп")
                        };
                        if pill_btn(
                            ui,
                            "reel_play",
                            play_lbl,
                            Some(if is_this_playing && snap.state.is_active() {
                                Icon::Pause
                            } else {
                                Icon::Play
                            }),
                            Vec2::new(148.0, 38.0),
                            Color32::WHITE,
                            Color32::from_rgb(232, 232, 238),
                            contrast_fg(Color32::WHITE),
                            None,
                            19.0,
                        )
                        .clicked()
                        {
                            if is_this_playing {
                                audio.toggle_play_pause();
                            } else {
                                let drop_offset =
                                    (tr.duration_ms() as f64 / 1000.0 * 0.32).min(75.0);
                                audio.play_at_offset(
                                    hub.reels_tracks.clone(),
                                    cur_idx,
                                    drop_offset,
                                );
                            }
                        }

                        if icon_btn(
                            ui,
                            "reel_like",
                            if liked {
                                Icon::HeartFilled
                            } else {
                                Icon::Heart
                            },
                            Vec2::splat(38.0),
                            18.0,
                            if liked {
                                Color32::from_rgba_unmultiplied(255, 85, 0, 44)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                            },
                            Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                            if liked { SC_ORANGE } else { text_primary },
                            SC_ORANGE,
                            19.0,
                        )
                        .on_hover_text(loc("Like", "Лайк"))
                        .clicked()
                        {
                            hub.toggle_like(&tr);
                        }

                        if icon_btn(
                            ui,
                            "reel_pl",
                            Icon::ListPlus,
                            Vec2::splat(38.0),
                            18.0,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                            text_primary,
                            Color32::WHITE,
                            19.0,
                        )
                        .on_hover_text(loc("Add to playlist", "Добавить в плейлист"))
                        .clicked()
                        {
                            hub.add_to_playlist_track = Some(tr.clone());
                        }

                        if icon_btn(
                            ui,
                            "reel_rep",
                            Icon::Repost,
                            Vec2::splat(38.0),
                            18.0,
                            if reposted {
                                Color32::from_rgba_unmultiplied(255, 85, 0, 44)
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 14)
                            },
                            Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                            if reposted { SC_ORANGE } else { text_primary },
                            SC_ORANGE,
                            19.0,
                        )
                        .on_hover_text(loc("Repost", "Репост"))
                        .clicked()
                        {
                            hub.toggle_repost(&tr);
                        }

                        if pill_btn(
                            ui,
                            "reel_next",
                            loc("Next", "Дальше"),
                            Some(Icon::ArrowRight),
                            Vec2::new(104.0, 36.0),
                            brand_hi,
                            Color32::from_rgb(
                                brand_hi.r().saturating_add(16),
                                brand_hi.g().saturating_add(16),
                                brand_hi.b().saturating_add(16),
                            ),
                            contrast_fg(brand_hi),
                            None,
                            18.0,
                        )
                        .clicked()
                        {
                            if cur_idx + 1 == hub.reels_tracks.len() {
                                hub.reels_pending_step = true;
                                hub.load_reels(true);
                                return;
                            }
                            hub.reels_pending_step = false;
                            hub.reels_index = cur_idx + 1;
                            let next_tr = hub.reels_tracks[hub.reels_index].clone();
                            let drop_offset =
                                (next_tr.duration_ms() as f64 / 1000.0 * 0.32).min(75.0);
                            audio.play_at_offset(
                                hub.reels_tracks.clone(),
                                hub.reels_index,
                                drop_offset,
                            );
                        }
                    });
                });
            });
    });
}
