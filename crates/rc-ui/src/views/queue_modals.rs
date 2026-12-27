use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::icons::Icon;
use crate::images::ImageStore;
use crate::kit::{contrast_fg, icon_btn, pill_btn, toggle_row};
use crate::state::DataHub;
use crate::theme::SC_ORANGE;
use crate::widgets::{draw_artwork, format_time_secs};
use egui::{
    Align, Area, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, Order, Pos2,
    ScrollArea, Stroke, TextEdit, Ui, Vec2, ViewportCommand,
};
use rc_audio::{AudioEngine, PlaybackSnapshot, SleepTimerMode};
use rc_core::Track;
use std::sync::Arc;

/// Unified Right-Click Context Menu for ANY track card/row across the entire app:
/// Play Next, Add to Queue, Add to Playlist, Repost, Start Radio, Offline Download, Share URL / Timestamp / Card PNG!
pub fn attach_track_context_menu(
    resp: &egui::Response,
    track: &Track,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
) {
    resp.context_menu(|ui| {
        ui.set_min_width(220.0);
        if ui.button(loc("Play Next", "Включить следующим")).clicked() {
            audio.enqueue_next(track.clone());
            hub.push_toast(format!(
                "{}: {}",
                loc("Playing next", "Далее в очереди"),
                track.title
            ));
            ui.close();
        }
        if ui
            .button(loc("Add to Queue", "Добавить в конец очереди"))
            .clicked()
        {
            audio.enqueue_end(track.clone());
            hub.push_toast(format!(
                "{}: {}",
                loc("Added to queue", "Добавлено в очередь"),
                track.title
            ));
            ui.close();
        }
        if track.is_local()
            && ui.button(loc("Keep a copy in Offline", "Сохранить копию в офлайне")).clicked()
        {
            hub.save_local_tracks_offline(audio, vec![track.clone()]);
            ui.close();
        }
        if !track.is_local() {
            if ui
                .button(loc("Add to Playlist...", "Добавить в плейлист..."))
                .clicked()
            {
                hub.add_to_playlist_track = Some(track.clone());
                ui.close();
            }
            let liked = hub.liked_ids.contains(&track.id);
            if ui
                .button(if liked {
                    loc("Remove Like", "Убрать лайк")
                } else {
                    loc("Like Track", "Лайкнуть")
                })
                .clicked()
            {
                hub.toggle_like(track);
                ui.close();
            }
            let reposted = hub.reposted_ids.contains(&track.id);
            if ui
                .button(if reposted {
                    loc("Remove Repost", "Убрать репост")
                } else {
                    loc("Repost Track", "Сделать репост")
                })
                .clicked()
            {
                hub.toggle_repost(track);
                ui.close();
            }
            if ui
                .button(loc("Start Track Radio", "Запустить радио по треку"))
                .clicked()
            {
                hub.start_track_radio(track.clone(), audio.clone());
                ui.close();
            }
            ui.separator();
            if let Some(ref url) = track.permalink_url {
                if ui.button(loc("Copy Link", "Копировать ссылку")).clicked() {
                    ui.ctx().copy_text(url.clone());
                    hub.push_toast(loc("Link copied", "Ссылка скопирована"));
                    ui.close();
                }
                let is_cur = snap
                    .current_track
                    .as_ref()
                    .is_some_and(|c| c.id == track.id);
                let pos = if is_cur { snap.position_secs } else { 0.0 };
                if pos > 2.0
                    && ui
                        .button(format!(
                            "{} ({})",
                            loc("Copy Link with Timestamp", "Ссылка с таймкодом"),
                            format_time_secs(pos)
                        ))
                        .clicked()
                {
                    let clean = url.split('?').next().unwrap_or(url);
                    let m = (pos as u64) / 60;
                    let s = (pos as u64) % 60;
                    ui.ctx().copy_text(format!("{clean}#t={m}:{s:02}"));
                    hub.push_toast(loc(
                        "Timestamp link copied!",
                        "Ссылка с таймкодом скопирована!",
                    ));
                    ui.close();
                }
            }
            if ui
                .button(loc(
                    "Copy Track Card PNG (Ctrl+V)",
                    "Скопировать карточку PNG (Ctrl+V)",
                ))
                .clicked()
            {
                let is_cur = snap
                    .current_track
                    .as_ref()
                    .is_some_and(|c| c.id == track.id);
                let pos = if is_cur { snap.position_secs } else { 0.0 };
                let dur = if is_cur {
                    snap.duration_secs
                } else {
                    track.duration_ms() as f64 / 1000.0
                };
                hub.copy_share_card_to_clipboard(track, pos, dur);
                ui.close();
            }
            ui.separator();
            if ui
                .button(loc("Open Track Page", "Открыть страницу трека"))
                .clicked()
            {
                hub.open_track_hero(track.clone());
                ui.close();
            }
            if track.user.id != 0
                && ui
                    .button(loc("Open Artist Profile", "Открыть артиста"))
                    .clicked()
            {
                hub.open_artist(track.user.id);
                ui.close();
            }
        }
    });
}

pub(super) fn render_download_status(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    secondary: Color32,
) {
    let progress = &snap.download_progress;
    if progress.active {
        let title = if progress.cancel_requested {
            loc("Stopping after this track", "Остановка после текущего трека")
        } else if progress.paused_for_game {
            loc("Downloads suspended during the game", "Загрузки приостановлены на время игры")
        } else if progress.paused {
            loc("Paused after this track", "Пауза после текущего трека")
        } else {
            loc("Downloading", "Загрузка")
        };
        ui.label(txt_med(title, 13.0, secondary));
        ui.add(egui::ProgressBar::new(progress.completed as f32 / progress.total.max(1) as f32)
            .text(format!("{} / {}", progress.completed, progress.total)));
        if !progress.current_title.is_empty() {
            ui.add(egui::Label::new(txt_reg(&progress.current_title, 12.0, secondary)).truncate());
        }
        if !progress.cancel_requested {
            ui.horizontal_wrapped(|ui| {
                let toggle = if progress.paused {
                    loc("Resume", "Продолжить")
                } else {
                    loc("Pause after this track", "Пауза после текущего трека")
                };
                if ui.button(toggle).clicked() {
                    audio.pause_batch_download(!progress.paused);
                }
                if ui.button(loc("Cancel queue", "Отменить очередь")).clicked() {
                    audio.cancel_batch_download();
                }
            });
        }
    } else if progress.failed > 0 {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} · {}", loc("Failed downloads", "Ошибки загрузки"), progress.failed));
            if ui.button(loc("Retry", "Повторить")).clicked() {
                hub.retry_offline_downloads(audio);
            }
        });
    }
}

/// Interactive Queue list with Up/Down reorder, Remove, Jump, Clear, and Batch Download Progress bar!
#[allow(clippy::too_many_arguments)]
pub fn render_interactive_queue(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    accent: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    hover_bg: Color32,
) {
    if snap.shuffle && !snap.personal_wave {
        ui.label(txt_reg(
            loc(
                "Shuffle on · «Play Next» plays first, «Prev» follows history",
                "Случайный порядок · «Далее» играет первым, «Назад» помнит историю",
            ),
            10.5,
            text_secondary,
        ));
        ui.add_space(4.0);
    }

    // Batch Download Progress Banner if active
    if snap.download_progress.active {
        let dp = &snap.download_progress;
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
        Frame::new()
            .fill(Color32::from_rgba_unmultiplied(255, 85, 0, 26))
            .stroke(Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(255, 85, 0, 95),
            ))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.label(txt_semi(
                    format!(
                        "{}: {} / {}",
                        loc("Downloading offline", "Скачивание"),
                        dp.completed,
                        dp.total
                    ),
                    11.5,
                    SC_ORANGE,
                ));
                let short: String = dp.current_title.chars().take(28).collect();
                ui.label(txt_reg(short, 10.5, text_secondary));
                let elapsed = dp.started_at.map(|t| t.elapsed().as_secs()).unwrap_or(0);
                ui.label(txt_reg(
                    format!(
                        "{}: {}  ·  {}: {}:{:02}",
                        loc("Failed", "Ошибок"),
                        dp.failed,
                        loc("Current track", "Текущий трек"),
                        elapsed / 60,
                        elapsed % 60
                    ),
                    10.5,
                    text_secondary,
                ));
                if let Some(ref failure) = dp.last_failed {
                    ui.label(txt_reg(
                        format!("{}: {}", loc("Last failed", "Последняя ошибка"), failure),
                        10.5,
                        SC_ORANGE,
                    ));
                }
                if dp.cancel_requested {
                    ui.label(txt_reg(
                        loc(
                            "Stopping after current track",
                            "Остановка после текущего трека",
                        ),
                        10.5,
                        text_secondary,
                    ));
                } else if ui
                    .button(loc("Stop after current", "Остановить после текущего"))
                    .clicked()
                {
                    audio.cancel_batch_download();
                }

                let frac = (dp.completed as f32 / dp.total.max(1) as f32).clamp(0.0, 1.0);
                let (br, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 4.0),
                    egui::Sense::hover(),
                );
                ui.painter().rect_filled(
                    br,
                    CornerRadius::same(2),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                );
                ui.painter().rect_filled(
                    egui::Rect::from_min_size(br.min, Vec2::new(br.width() * frac, 4.0)),
                    CornerRadius::same(2),
                    SC_ORANGE,
                );
            });
        ui.add_space(10.0);
    }

    ui.horizontal(|ui| {
        ui.label(txt_semi(
            format!("{} ({})", loc("QUEUE", "ОЧЕРЕДЬ"), snap.queue.len()),
            11.5,
            text_secondary,
        ));
        if snap.queue.len() > 1 {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(txt_reg(loc("Clear upcoming", "Очистить следующие"), 11.0, text_secondary))
                            .frame(false),
                    )
                    .clicked()
                {
                    audio.clear_upcoming_queue();
                }
            });
        }
    });
    ui.add_space(8.0);

    if snap.queue.is_empty() {
        ui.label(txt_reg(
            loc(
                "Play any track to populate the queue.",
                "Включи любой трек — здесь появится очередь.",
            ),
            12.0,
            text_secondary,
        ));
        return;
    }

    let len = snap.queue.len();
    ScrollArea::vertical()
        .id_salt("interactive_queue_scroll")
        .auto_shrink([false, false])
        .show_rows(ui, 47.0, len, |ui, row_range| {
            for idx in row_range {
                let Some(tr) = snap.queue.get(idx) else {
                    continue;
                };
                let is_cur = idx == snap.queue_index;
                let row_resp = Frame::new()
                    .fill(if is_cur {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(6, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            draw_artwork(
                                ui,
                                images,
                                tr.small_artwork_url().as_deref(),
                                32.0,
                                5.0,
                                accent,
                                false,
                            );
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.set_max_width((ui.available_width() - 56.0).max(90.0));
                                let short_t: String = tr.title.chars().take(24).collect();
                                if ui
                                    .add(
                                        egui::Button::new(txt_med(
                                            short_t,
                                            12.0,
                                            if is_cur { SC_ORANGE } else { text_primary },
                                        ))
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    audio.jump_to_queue_index(idx);
                                }
                                let short_a: String =
                                    tr.user.display_name().chars().take(22).collect();
                                ui.label(txt_reg(short_a, 10.5, text_secondary));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if !is_cur
                                    && icon_btn(
                                        ui,
                                        ("q_rm", idx),
                                        Icon::Close,
                                        Vec2::splat(20.0),
                                        10.0,
                                        Color32::TRANSPARENT,
                                        hover_bg,
                                        text_secondary,
                                        text_primary,
                                        4.0,
                                    )
                                    .on_hover_text(loc("Remove", "Убрать"))
                                    .clicked()
                                {
                                    audio.remove_from_queue(idx);
                                }
                                if idx + 1 < len
                                    && ui
                                        .add(
                                            egui::Button::new(txt_reg("↓", 11.0, text_secondary))
                                                .frame(false),
                                        )
                                        .on_hover_text(loc("Move down", "Ниже"))
                                        .clicked()
                                {
                                    audio.move_queue_item(idx, idx + 1);
                                }
                                if idx > 0
                                    && ui
                                        .add(
                                            egui::Button::new(txt_reg("↑", 11.0, text_secondary))
                                                .frame(false),
                                        )
                                        .on_hover_text(loc("Move up", "Выше"))
                                        .clicked()
                                {
                                    audio.move_queue_item(idx, idx - 1);
                                }
                            });
                        });
                    })
                    .response;
                attach_track_context_menu(&row_resp, tr, hub, audio, snap);
                ui.add_space(3.0);
            }
        });
    ui.add_space(40.0);
}

/// Modal: Add Track to Existing Playlist OR Create a New Playlist on SoundCloud!
pub fn render_add_to_playlist_modal(ctx: &Context, hub: &mut DataHub, accent: Color32) {
    let Some(track) = hub.add_to_playlist_track.clone() else {
        return;
    };
    let screen = ctx.content_rect();
    let w = 360.0_f32.min((screen.width() - 24.0).max(200.0));
    let pos = Pos2::new(screen.center().x - w * 0.5, (screen.center().y - 166.0).max(screen.top() + 8.0));

    Area::new(Id::unique("rc_add_to_pl_modal"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_gray(18))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                ))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(w - 24.0);
                    ui.horizontal(|ui| {
                        ui.label(txt_bold(
                            loc("Add to Playlist", "Добавить в плейлист"),
                            16.0,
                            Color32::WHITE,
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(
                                ui,
                                "atp_close",
                                Icon::Close,
                                Vec2::splat(26.0),
                                13.0,
                                Color32::TRANSPARENT,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                                Color32::from_rgb(160, 164, 176),
                                Color32::WHITE,
                                6.0,
                            )
                            .clicked()
                            {
                                hub.add_to_playlist_track = None;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.label(txt_reg(
                        format!("{} — {}", track.user.display_name(), track.title),
                        12.0,
                        Color32::from_rgb(160, 165, 178),
                    ));
                    ui.add_space(12.0);

                    // Create new playlist inline
                    ui.label(txt_semi(
                        loc("Create new playlist", "Создать новый плейлист"),
                        12.5,
                        Color32::WHITE,
                    ));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            TextEdit::singleline(&mut hub.new_playlist_title)
                                .desired_width((ui.available_width() - 102.0).max(64.0))
                                .hint_text(loc("Playlist name...", "Название плейлиста...")),
                        );
                        if pill_btn(
                            ui,
                            "atp_create_btn",
                            loc("Create", "Создать"),
                            Some(Icon::Plus),
                            Vec2::new(94.0, 28.0),
                            Color32::WHITE,
                            Color32::from_rgb(232, 232, 238),
                            contrast_fg(Color32::WHITE),
                            None,
                            8.0,
                        )
                        .clicked()
                            && !hub.new_playlist_title.trim().is_empty()
                        {
                            let title = hub.new_playlist_title.clone();
                            hub.create_playlist_with_tracks(
                                title,
                                vec![track.id],
                                hub.new_playlist_public,
                            );
                        }
                    });
                    ui.add_space(4.0);
                    toggle_row(
                        ui,
                        "atp_pub_sw",
                        loc("Public playlist", "Публичный плейлист"),
                        &mut hub.new_playlist_public,
                        accent,
                        Color32::from_rgb(185, 190, 204),
                    );

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.label(txt_semi(
                            loc("Your playlists", "Твои плейлисты"),
                            12.5,
                            Color32::WHITE,
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !hub.loading_playlists,
                                    egui::Button::new(loc(
                                        "Refresh list",
                                        "Обновить список",
                                    )),
                                )
                                .on_hover_text(loc(
                                    "Reload playlists from SoundCloud before retrying",
                                    "Обновить список плейлистов из SoundCloud перед повтором",
                                ))
                                .clicked()
                            {
                                hub.load_playlists();
                            }
                        });
                    });
                    ui.add_space(6.0);

                    let my_id = hub.api.current_profile().map(|p| p.id).unwrap_or(0);
                    let owned: Vec<_> = hub
                        .playlists
                        .iter()
                        .filter(|p| my_id == 0 || p.user.id == my_id)
                        .cloned()
                        .collect();

                    ScrollArea::vertical()
                        .id_salt("atp_pl_list")
                        .max_height((screen.height() - 235.0).clamp(72.0, 150.0))
                        .show(ui, |ui| {
                            if owned.is_empty() {
                                ui.label(txt_reg(
                                    loc(
                                        "No personal playlists yet — create one above!",
                                        "Пока нет личных плейлистов — создай сверху!",
                                    ),
                                    12.0,
                                    Color32::from_rgb(150, 155, 168),
                                ));
                            }
                            for pl in owned {
                                if pill_btn(
                                    ui,
                                    ("atp_pick", pl.id),
                                    &format!("{}  ({} треков)", pl.title, pl.track_count),
                                    Some(Icon::Disc),
                                    Vec2::new(ui.available_width(), 32.0),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                                    Color32::WHITE,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                {
                                    hub.add_track_to_playlist(pl.id, track.id);
                                }
                                ui.add_space(4.0);
                            }

                            ui.add_space(6.0);
                            ui.separator();
                            ui.add_space(4.0);
                            ui.label(txt_semi(
                                loc("Local playlists (Offline fallback)", "Локальные плейлисты (офлайн)"),
                                12.0,
                                Color32::from_rgb(175, 185, 200),
                            ));
                            ui.add_space(4.0);
                            if pill_btn(
                                ui,
                                "atp_create_local",
                                loc(
                                    "Create local offline playlist with this track",
                                    "Создать локальный плейлист с этим треком",
                                ),
                                Some(Icon::Folder),
                                Vec2::new(ui.available_width(), 30.0),
                                Color32::from_rgba_unmultiplied(52, 211, 153, 30),
                                Color32::from_rgba_unmultiplied(52, 211, 153, 55),
                                Color32::from_rgb(120, 238, 190),
                                None,
                                8.0,
                            )
                            .clicked()
                            {
                                let title = if hub.new_playlist_title.trim().is_empty() {
                                    format!("Локальный · {}", track.title)
                                } else {
                                    hub.new_playlist_title.trim().to_string()
                                };
                                hub.create_local_playlist(title, vec![track.clone()]);
                            }
                            ui.add_space(4.0);
                            let locals = hub.local_playlists.clone();
                            for lp in locals {
                                if pill_btn(
                                    ui,
                                    ("atp_pick_local", lp.id),
                                    &format!("[Локальный] {}  ({} треков)", lp.title, lp.tracks.len()),
                                    Some(Icon::Folder),
                                    Vec2::new(ui.available_width(), 30.0),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 10),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                                    Color32::WHITE,
                                    None,
                                    8.0,
                                )
                                .clicked()
                                {
                                    hub.add_track_to_local_playlist(lp.id, track.clone());
                                }
                                ui.add_space(4.0);
                            }
                        });
                });
        });
}

/// Floating Sleep Timer popover (15 / 30 / 45 / 60 min / End of Track / Cancel).
pub fn render_sleep_timer_popup(
    ctx: &Context,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    hub: &mut DataHub,
    open: &mut bool,
    anchor: Option<egui::Rect>,
) {
    if !*open {
        return;
    }
    if ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        *open = false;
        return;
    }
    let screen = ctx.content_rect();
    let anchor = anchor.unwrap_or_else(|| {
        egui::Rect::from_min_size(screen.right_bottom() - Vec2::new(22.0, 64.0), Vec2::ZERO)
    });
    let min_right = screen.left() + 270.0;
    let max_right = (screen.right() - 8.0).max(min_right);
    let right = (anchor.right() + 8.0).clamp(min_right, max_right);
    let below = anchor.center().y < screen.center().y;
    let (align, offset_y) = if below {
        (egui::Align2::RIGHT_TOP, anchor.bottom() - screen.top() + 9.0)
    } else {
        (egui::Align2::RIGHT_BOTTOM, anchor.top() - screen.bottom() - 9.0)
    };
    Area::new(Id::unique("rc_sleep_timer_pop"))
        .order(Order::Foreground)
        .anchor(align, Vec2::new(right - screen.right(), offset_y))
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(16, 17, 21, 252))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                ))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(232.0);
                    ui.horizontal(|ui| {
                        ui.label(txt_bold(
                            loc("Sleep Timer", "Таймер сна"),
                            14.0,
                            Color32::WHITE,
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(
                                ui,
                                "slp_x",
                                Icon::Close,
                                Vec2::splat(22.0),
                                12.0,
                                Color32::TRANSPARENT,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                                Color32::from_rgb(160, 165, 178),
                                Color32::WHITE,
                                5.0,
                            )
                            .clicked()
                            {
                                *open = false;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    let status_txt = match snap.sleep_mode {
                        SleepTimerMode::Off => loc(
                            "Inactive · Smooth 20s fade-out",
                            "Выключен · Плавное затухание 20с",
                        )
                        .to_string(),
                        SleepTimerMode::EndOfTrack => {
                            loc("Will pause after this track", "Пауза после текущего трека")
                                .to_string()
                        }
                        SleepTimerMode::Countdown => {
                            let rem = snap.sleep_remaining_secs.unwrap_or(0);
                            format!(
                                "{}: {:02}:{:02}",
                                loc("Remaining", "Осталось"),
                                rem / 60,
                                rem % 60
                            )
                        }
                    };
                    ui.label(txt_reg(status_txt, 11.5, SC_ORANGE));
                    ui.add_space(10.0);

                    for mins in [15u32, 30, 45, 60] {
                        if pill_btn(
                            ui,
                            ("slp_m", mins),
                            &format!("{mins} {}", loc("minutes", "минут")),
                            Some(Icon::Moon),
                            Vec2::new(224.0, 28.0),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                            Color32::WHITE,
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            audio.set_sleep_timer_minutes(Some(mins));
                            hub.push_toast(format!("Таймер сна: {mins} мин"));
                            *open = false;
                        }
                        ui.add_space(4.0);
                    }
                    if pill_btn(
                        ui,
                        "slp_eot",
                        loc("End of current track", "В конце текущего трека"),
                        None,
                        Vec2::new(224.0, 28.0),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                        Color32::WHITE,
                        None,
                        8.0,
                    )
                    .clicked()
                    {
                        audio.set_sleep_timer_end_of_track();
                        hub.push_toast(loc(
                            "Will stop after this track",
                            "Остановка в конце трека",
                        ));
                        *open = false;
                    }
                    if snap.sleep_mode != SleepTimerMode::Off {
                        ui.add_space(6.0);
                        if pill_btn(
                            ui,
                            "slp_cancel",
                            loc("Turn Off Timer", "Отключить таймер"),
                            None,
                            Vec2::new(224.0, 28.0),
                            Color32::from_rgba_unmultiplied(255, 85, 0, 38),
                            Color32::from_rgba_unmultiplied(255, 85, 0, 72),
                            SC_ORANGE,
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            audio.cancel_sleep_timer();
                            *open = false;
                        }
                    }
                });
        });
}

/// Modal shown when `CloseBehavior::AskEveryTime` is enabled and user clicks `✕`.
pub fn render_close_confirm_modal(ctx: &Context, open: &mut bool, _audio: &Arc<AudioEngine>) {
    if !*open {
        return;
    }
    let screen = ctx.content_rect();
    let pos = Pos2::new(screen.center().x - 180.0, screen.center().y - 90.0);
    Area::new(Id::unique("rc_close_ask_modal"))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(16, 17, 21, 252))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                ))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(18))
                .show(ui, |ui| {
                    ui.set_width(324.0);
                    ui.label(txt_bold(
                        loc("Close Rustsound?", "Закрыть Rustsound?"),
                        16.0,
                        Color32::WHITE,
                    ));
                    ui.add_space(6.0);
                    ui.label(txt_reg(
                        loc(
                            "Minimize to system tray to keep music playing, or exit completely.",
                            "Сверни в трей, чтобы музыка играла в фоне, или закрой приложение.",
                        ),
                        12.0,
                        Color32::from_rgb(165, 170, 184),
                    ));
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if pill_btn(
                            ui,
                            "ask_tray",
                            loc("To Tray", "В трей"),
                            None,
                            Vec2::new(104.0, 32.0),
                            Color32::WHITE,
                            Color32::from_rgb(232, 232, 238),
                            contrast_fg(Color32::WHITE),
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            *open = false;
                            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
                        }
                        if pill_btn(
                            ui,
                            "ask_quit",
                            loc("Exit", "Выход"),
                            None,
                            Vec2::new(96.0, 32.0),
                            Color32::from_rgba_unmultiplied(255, 85, 0, 42),
                            Color32::from_rgba_unmultiplied(255, 85, 0, 82),
                            SC_ORANGE,
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            *open = false;
                            ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        if pill_btn(
                            ui,
                            "ask_cancel",
                            loc("Cancel", "Отмена"),
                            None,
                            Vec2::new(92.0, 32.0),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                            Color32::WHITE,
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            *open = false;
                        }
                    });
                });
        });
}
