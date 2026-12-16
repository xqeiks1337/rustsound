use super::*;

/// Горизонтальная полка безрамочных квадратных плиток треков (1-в-1 `Discover` на `soundcloud.com`).
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_borderless_track_row(
    ui: &mut Ui,
    salt: usize,
    tracks: &[Track],
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    ScrollArea::horizontal()
        .id_salt(("tr_row", salt))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (idx, tr) in tracks.iter().enumerate() {
                    draw_borderless_track_tile(ui, tr, tracks, idx, hub, audio, snap, images, vis);
                }
            });
        });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_borderless_track_tile(
    ui: &mut Ui,
    track: &Track,
    queue: &[Track],
    idx: usize,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    let is_this = snap.current_track.as_ref().map(|t| t.id) == Some(track.id);
    let is_playing = is_this && snap.state.is_active();

    let tile_resp = ui
        .vertical(|ui| {
            ui.set_width(146.0);
            let rnd = if vis.is_classic {
                4.0
            } else {
                (vis.card_rounding * 0.7).max(6.0)
            };
            let art_rect = draw_artwork(
                ui,
                images,
                track.small_artwork_url().as_deref(),
                146.0,
                rnd,
                vis.wave_accent,
                is_playing,
            );
            let resp = ui.interact(
                art_rect,
                ui.scope_id().with(("btile", track.id, idx)),
                Sense::click(),
            );
            let pointer_over_art = ui.rect_contains_pointer(art_rect);
            let hover_t = ui
                .ctx()
                .animate_bool_responsive(resp.id, pointer_over_art || is_playing);
            if pointer_over_art {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if hover_t > 0.02 {
                // Avoid stacking a second dark dim overlay on top of draw_artwork's active dim.
                if !is_playing {
                    let dim_a = (96.0 * hover_t) as u8;
                    ui.painter().rect_filled(
                        art_rect,
                        CornerRadius::same(rnd as u8),
                        Color32::from_rgba_unmultiplied(0, 0, 0, dim_a),
                    );
                }
                // Smooth rising Play/Pause glass circle button in bottom-right corner
                let lift = (1.0 - hover_t) * 12.0;
                let btn_c = Pos2::new(art_rect.right() - 28.0, art_rect.bottom() - 28.0 + lift);
                let r_btn = 18.0 + 2.0 * hover_t;
                ui.painter().circle_filled(
                    btn_c + Vec2::new(0.0, 3.0),
                    r_btn + 3.0,
                    Color32::from_rgba_unmultiplied(0, 0, 0, (110.0 * hover_t) as u8),
                );
                let btn_col = if is_playing {
                    Color32::from_rgba_unmultiplied(
                        vis.wave_accent.r(),
                        vis.wave_accent.g(),
                        vis.wave_accent.b(),
                        (245.0 * hover_t) as u8,
                    )
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, (248.0 * hover_t) as u8)
                };
                ui.painter().circle_filled(btn_c, r_btn, btn_col);
                draw_icon(
                    ui.painter(),
                    Rect::from_center_size(btn_c, Vec2::splat(16.0)),
                    if is_playing { Icon::Pause } else { Icon::Play },
                    if is_playing
                        && (0.299 * vis.wave_accent.r() as f32
                            + 0.587 * vis.wave_accent.g() as f32
                            + 0.114 * vis.wave_accent.b() as f32)
                            < 150.0
                    {
                        Color32::WHITE
                    } else {
                        SC_BG_DARK
                    },
                );

                // Subtle top-right like heart micro-pill on hover
                let liked = hub.liked_ids.contains(&track.id);
                let h_rect = Rect::from_min_size(
                    Pos2::new(art_rect.right() - 30.0, art_rect.top() + 8.0),
                    Vec2::splat(22.0),
                );
                ui.painter().circle_filled(
                    h_rect.center(),
                    11.0,
                    Color32::from_rgba_unmultiplied(12, 13, 18, (180.0 * hover_t) as u8),
                );
                draw_icon(
                    ui.painter(),
                    h_rect.shrink(4.0),
                    if liked {
                        Icon::HeartFilled
                    } else {
                        Icon::Heart
                    },
                    if liked { SC_ORANGE } else { Color32::WHITE },
                );
            }
            let mut handled = false;
            attach_track_context_menu(&resp, track, hub, audio, snap);
            if resp.clicked() {
                handled = true;
                let like_rect = Rect::from_min_size(
                    Pos2::new(art_rect.right() - 34.0, art_rect.top() + 4.0),
                    Vec2::splat(30.0),
                );
                if resp.interact_pointer_pos().is_some_and(|pos| like_rect.contains(pos)) {
                    hub.toggle_like(track);
                } else if resp.interact_pointer_pos().is_some_and(|pos| {
                    Rect::from_center_size(
                        Pos2::new(art_rect.right() - 28.0, art_rect.bottom() - 28.0),
                        Vec2::splat(48.0),
                    )
                    .contains(pos)
                }) {
                    if is_this {
                        audio.toggle_play_pause();
                    } else {
                        audio.play_queue(queue.to_vec(), idx);
                    }
                } else {
                    hub.open_track_hero(track.clone());
                }
            }

            ui.add_space(8.0);
            let title_short: String = track.title.chars().take(21).collect();
            if ui
                .add(
                    egui::Button::new(txt_semi(
                        title_short,
                        12.5,
                        if is_this {
                            vis.wave_accent
                        } else {
                            vis.text_primary
                        },
                    ))
                    .frame(false),
                )
                .on_hover_text(&track.title)
                .clicked()
            {
                handled = true;
                hub.open_track_hero(track.clone());
            }
            let artist_short: String = track.user.display_name().chars().take(20).collect();
            if ui
                .add(egui::Button::new(txt_reg(artist_short, 11.5, vis.text_secondary)).frame(false))
                .clicked()
            {
                handled = true;
                hub.open_artist(track.user.id);
            }
            handled
        });
    let card_rect = tile_resp.response.rect;
    let pointer_in_card = ui.rect_contains_pointer(card_rect);
    if pointer_in_card {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if !tile_resp.inner && pointer_in_card && ui.input(|i| i.pointer.primary_clicked()) {
        hub.open_track_hero(track.clone());
    }
}

pub(super) fn draw_borderless_playlist_row(
    ui: &mut Ui,
    salt: usize,
    playlists: &[Playlist],
    hub: &mut DataHub,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    ScrollArea::horizontal()
        .id_salt(("pl_row", salt))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (slot, pl) in playlists.iter().enumerate() {
                    ui.push_id((salt,slot), |ui| draw_borderless_playlist_tile(ui, pl, hub, images, vis));
                }
            });
        });
}

pub(super) fn draw_borderless_playlist_tile(
    ui: &mut Ui,
    pl: &Playlist,
    hub: &mut DataHub,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    let tile_resp = ui.vertical(|ui| {
        ui.set_width(146.0);
        let rnd = if vis.is_classic {
            4.0
        } else {
            (vis.card_rounding * 0.7).max(6.0)
        };
        let art_rect = draw_artwork(
            ui,
            images,
            pl.best_artwork_url().as_deref(),
            146.0,
            rnd,
            vis.accent,
            false,
        );
        let resp = ui.interact(art_rect, ui.scope_id().with(("bpl", pl.id)), Sense::click());
        if resp.hovered() && ui.rect_contains_pointer(art_rect) {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            ui.painter().rect_filled(
                art_rect,
                CornerRadius::same(rnd as u8),
                Color32::from_black_alpha(75),
            );
            ui.painter()
                .circle_filled(art_rect.center(), 24.0, Color32::WHITE);
            draw_icon(
                ui.painter(),
                Rect::from_center_size(art_rect.center(), Vec2::splat(20.0)),
                Icon::Play,
                SC_BG_DARK,
            );
        }
        ui.add_space(8.0);
        let short: String = pl.title.chars().take(21).collect();
        let lbl_click = ui
            .add(egui::Button::new(txt_semi(short, 12.5, vis.text_primary)).frame(false))
            .on_hover_text(&pl.title)
            .clicked();
        let owner = pl.user.display_name();
        let count = pl.track_count.max(pl.tracks.len() as u64);
        let description = if count > 0 {
            format!("{owner} · {count} {}", loc("tracks", "тр."))
        } else {
            owner.to_owned()
        };
        ui.label(txt_reg(description, 11.5, vis.text_secondary));
        resp.clicked() || lbl_click
    });
    let card_rect = tile_resp.response.rect;
    if matches!(hub.page, NavPage::Home) && ui.is_rect_visible(card_rect) {
        hub.request_home_playlist_details(pl);
    }
    let pointer_in_card = ui.rect_contains_pointer(card_rect);
    if pointer_in_card {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    if tile_resp.inner || (pointer_in_card && ui.input(|i| i.pointer.primary_clicked())) {
        hub.open_playlist_ref(pl);
    }
}

/// Computes the O(1) visible row slice `[start, end)` with small overscan for smooth scrolling.
#[inline]
pub(super) fn visible_row_range(
    start_y: f32,
    clip_top: f32,
    clip_bottom: f32,
    row_height: f32,
    total_rows: usize,
    overscan: usize,
) -> (usize, usize) {
    if total_rows == 0 || row_height <= 1.0 {
        return (0, 0);
    }
    let first = (((clip_top - start_y) / row_height).floor().max(0.0) as usize)
        .saturating_sub(overscan)
        .min(total_rows);
    let last = (((clip_bottom - start_y) / row_height).ceil().max(0.0) as usize)
        .saturating_add(overscan)
        .min(total_rows);
    (first, last.max(first))
}

/// O(1) virtualized track rows helper for long libraries (10,000+ tracks) with optional remove button.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_virtualized_clean_rows(
    ui: &mut Ui,
    tracks: &[Track],
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
    remove_slot: Option<&mut Option<u64>>,
) {
    draw_virtualized_clean_rows_with_sizes(
        ui,
        tracks,
        None,
        hub,
        audio,
        snap,
        images,
        vis,
        remove_slot,
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_virtualized_clean_rows_with_sizes(
    ui: &mut Ui,
    tracks: &[Track],
    file_sizes: Option<&[u64]>,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
    mut remove_slot: Option<&mut Option<u64>>,
) {
    if tracks.is_empty() {
        return;
    }
    let avail_w = ui.available_width().max(220.0);
    let row_h = 51.0_f32;
    let start_y = ui.cursor().top();
    let clip = ui.clip_rect();
    let (first, last) = visible_row_range(start_y, clip.top(), clip.bottom(), row_h, tracks.len(), 3);
    if first > 0 {
        ui.allocate_space(Vec2::new(avail_w, first as f32 * row_h));
    }
    for (idx, tr) in tracks[first..last].iter().enumerate() {
        let abs_idx = first + idx;
        let fsize = file_sizes.and_then(|s| s.get(abs_idx).copied());
        draw_clean_track_row_inner(
            ui,
            abs_idx + 1,
            tr,
            tracks,
            abs_idx,
            hub,
            audio,
            snap,
            images,
            vis,
            remove_slot.as_deref_mut(),
            fsize,
        );
    }
    let remaining = tracks.len().saturating_sub(last);
    if remaining > 0 {
        ui.allocate_space(Vec2::new(avail_w, remaining as f32 * row_h));
    }
}

pub fn draw_track_collection(
    ui: &mut Ui,
    tracks: &[Track],
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    if tracks.is_empty() {
        return;
    }
    let clip = ui.clip_rect();
    let start_y = ui.cursor().top();
    match vis.density {
        CardDensity::Grid => {
            let avail_w = ui.available_width().max(180.0);
            let tile_w = 146.0_f32;
            let gap_x = 18.0_f32;
            let cols = (((avail_w + gap_x) / (tile_w + gap_x)).floor() as usize).max(1);
            let total_rows = tracks.len().div_ceil(cols);
            let est_row_h = 230.0_f32;
            let (first_row, last_row) =
                visible_row_range(start_y, clip.top(), clip.bottom(), est_row_h, total_rows, 2);

            if first_row > 0 {
                ui.allocate_space(Vec2::new(avail_w, first_row as f32 * est_row_h));
            }
            for row_idx in first_row..last_row {
                let slice_start = row_idx * cols;
                let slice_end = (slice_start + cols).min(tracks.len());
                let chunk = &tracks[slice_start..slice_end];
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(gap_x, 22.0);
                    for (c, tr) in chunk.iter().enumerate() {
                        let idx = slice_start + c;
                        draw_borderless_track_tile(
                            ui, tr, tracks, idx, hub, audio, snap, images, vis,
                        );
                    }
                });
                ui.add_space(18.0);
            }
            let rem_rows = total_rows.saturating_sub(last_row);
            if rem_rows > 0 {
                ui.allocate_space(Vec2::new(avail_w, rem_rows as f32 * est_row_h));
            }
        }
        CardDensity::WideWave => {
            let avail_w = ui.available_width().max(220.0);
            let est_item_h = if vis.is_classic { 166.0 } else { 194.0 };
            let (first, last) =
                visible_row_range(start_y, clip.top(), clip.bottom(), est_item_h, tracks.len(), 2);
            if first > 0 {
                ui.allocate_space(Vec2::new(avail_w, first as f32 * est_item_h));
            }
            for (rel_idx, tr) in tracks[first..last].iter().enumerate() {
                let idx = first + rel_idx;
                draw_sc_stream_track(ui, tr, tracks, idx, hub, audio, snap, images, vis);
                ui.add_space(20.0);
            }
            let rem = tracks.len().saturating_sub(last);
            if rem > 0 {
                ui.allocate_space(Vec2::new(avail_w, rem as f32 * est_item_h));
            }
        }
        CardDensity::CompactRows => {
            draw_virtualized_clean_rows(ui, tracks, hub, audio, snap, images, vis, None);
        }
    }
}

/// Чистый трек ленты SoundCloud с волной — БЕЗ лишней «коробки» в Classic режиме, с воздухом и оранжево-белой волной!
#[allow(clippy::too_many_arguments)]
pub(super) fn draw_sc_stream_track(
    ui: &mut Ui,
    track: &Track,
    queue: &[Track],
    idx: usize,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    let is_this = snap.current_track.as_ref().map(|t| t.id) == Some(track.id);
    let is_playing = is_this && snap.state.is_active();
    let is_liked = hub.liked_ids.contains(&track.id);
    let peaks = hub.request_waveform(track).map(|v| v.to_vec());
    let comments = if is_this && vis.show_comments {
        hub.request_comments(track.id).map(|v| v.to_vec())
    } else {
        None
    };

    let progress = if is_this && snap.duration_secs > 0.1 {
        (snap.position_secs / snap.duration_secs).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let frame = if vis.is_classic {
        Frame::NONE
    } else {
        Frame::new()
            .fill(vis.card_bg)
            .stroke(Stroke::new(1.0, vis.card_stroke))
            .corner_radius(CornerRadius::same(vis.card_rounding as u8))
            .inner_margin(Margin::same(14))
    };

    frame.show(ui, |ui| {
        ui.horizontal_top(|ui| {
            let cov = draw_artwork(
                ui,
                images,
                track.small_artwork_url().as_deref(),
                120.0,
                if vis.is_classic {
                    4.0
                } else {
                    (vis.card_rounding * 0.6).max(6.0)
                },
                vis.wave_accent,
                is_playing,
            );
            if ui
                .interact(
                    cov,
                    ui.scope_id().with(("strm_c", track.id, idx)),
                    Sense::click(),
                )
                .clicked()
            {
                if is_this {
                    audio.toggle_play_pause();
                } else {
                    audio.play_queue(queue.to_vec(), idx);
                }
            }

            ui.add_space(16.0);

            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    // Чёрно-белая круглая кнопка Play (как на реальном сайте!)
                    if circle_play_btn(
                        ui,
                        ("strm_p", track.id, idx),
                        is_playing,
                        36.0,
                        if vis.is_classic {
                            vis.text_primary
                        } else {
                            vis.accent
                        },
                        SC_BG_DARK,
                    )
                    .clicked()
                    {
                        if is_this {
                            audio.toggle_play_pause();
                        } else {
                            audio.play_queue(queue.to_vec(), idx);
                        }
                    }

                    ui.add_space(10.0);
                    ui.vertical(|ui| {
                        if ui
                            .add(
                                egui::Button::new(txt_reg(
                                    track.user.display_name(),
                                    12.0,
                                    vis.text_secondary,
                                ))
                                .frame(false),
                            )
                            .clicked()
                        {
                            hub.open_artist(track.user.id);
                        }
                        if ui
                            .add(
                                egui::Button::new(txt_semi(
                                    &track.title,
                                    14.5,
                                    if is_this {
                                        vis.wave_accent
                                    } else {
                                        vis.text_primary
                                    },
                                ))
                                .frame(false),
                            )
                            .clicked()
                        {
                            hub.open_track_hero(track.clone());
                        }
                    });

                    ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                        if vis.show_genres
                            && let Some(ref g) = track.genre
                            && !g.trim().is_empty()
                        {
                            Frame::new()
                                .fill(vis.surface_btn)
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::symmetric(9, 3))
                                .show(ui, |ui| {
                                    ui.label(txt_med(format!("# {g}"), 11.0, vis.text_primary));
                                });
                        }
                    });
                });

                ui.add_space(10.0);

                let wave_w = ui.available_width().max(120.0);
                if let Some(sf) = draw_interactive_waveform(
                    ui,
                    Vec2::new(wave_w, 54.0),
                    WaveformParams {
                        id_salt: track.id,
                        peaks: peaks.as_deref(),
                        spectrum: &snap.spectrum,
                        progress,
                        buffered: if is_this { snap.buffered_fraction } else { 0.0 },
                        duration_ms: track.duration_ms(),
                        style: vis.wave_style,
                        accent: vis.wave_accent,
                        unplayed: vis.wave_unplayed,
                        glow: vis.glow,
                        comments: comments.as_deref(),
                        show_comments: vis.show_comments,
                        show_time_badges: true,
                        is_playing_this: is_playing,
                    },
                ) {
                    if is_this {
                        audio.seek_fraction(sf);
                    } else {
                        audio.play_queue(queue.to_vec(), idx);
                    }
                }

                ui.add_space(8.0);

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if icon_btn(
                        ui,
                        ("st_lk", track.id, idx),
                        if is_liked {
                            Icon::HeartFilled
                        } else {
                            Icon::Heart
                        },
                        Vec2::new(34.0, 26.0),
                        13.0,
                        vis.surface_btn,
                        vis.surface_hover,
                        if is_liked {
                            SC_ORANGE
                        } else {
                            vis.text_primary
                        },
                        if is_liked {
                            SC_ORANGE
                        } else {
                            vis.text_primary
                        },
                        4.0,
                    )
                    .clicked()
                    {
                        hub.toggle_like(track);
                    }
                    if icon_btn(
                        ui,
                        ("st_qu", track.id, idx),
                        Icon::Queue,
                        Vec2::new(34.0, 26.0),
                        13.0,
                        vis.surface_btn,
                        vis.surface_hover,
                        vis.text_primary,
                        vis.text_primary,
                        4.0,
                    )
                    .on_hover_text("В очередь")
                    .clicked()
                    {
                        audio.enqueue_next(track.clone());
                        hub.push_toast("Добавлено в очередь");
                    }
                    if vis.show_stats {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if let Some(plays) = track.playback_count {
                                ui.label(txt_reg(
                                    format_compact_num(plays),
                                    11.5,
                                    vis.text_secondary,
                                ));
                                let (r, _) =
                                    ui.allocate_exact_size(Vec2::splat(11.0), Sense::hover());
                                draw_icon(ui.painter(), r, Icon::Play, vis.text_secondary);
                            }
                        });
                    }
                });
            });
        });
    });
}

/// Чистая строка треклиста (1-в-1 со списком треков плейлиста `Buzzing Electronic` на `soundcloud.com`!).
#[allow(clippy::too_many_arguments)]
fn draw_clean_track_row_inner(
    ui: &mut Ui,
    num: usize,
    track: &Track,
    queue: &[Track],
    idx: usize,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
    mut offline_remove_slot: Option<&mut Option<u64>>,
    file_size_bytes: Option<u64>,
) {
    let est_rect = Rect::from_min_size(
        ui.next_widget_position(),
        Vec2::new(ui.available_width().max(240.0), 50.0),
    );
    if !ui.is_rect_visible(est_rect.expand(160.0)) {
        ui.allocate_space(Vec2::new(ui.available_width().max(240.0), 50.0));
        return;
    }

    let is_this = snap.current_track.as_ref().map(|t| t.id) == Some(track.id);
    let is_playing = is_this && snap.state.is_active();
    let is_liked = hub.liked_ids.contains(&track.id);

    let row_bg = if is_this {
        Color32::from_rgba_unmultiplied(255, 255, 255, 14)
    } else {
        Color32::TRANSPARENT
    };

    let row_resp = Frame::new()
        .fill(row_bg)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                // Мини-обложка 36x36
                let cov = draw_artwork(
                    ui,
                    images,
                    track.small_artwork_url().as_deref(),
                    36.0,
                    3.0,
                    vis.wave_accent,
                    is_playing,
                );
                if ui
                    .interact(
                        cov,
                        ui.scope_id().with(("row_c", track.id, idx)),
                        Sense::click(),
                    )
                    .clicked()
                {
                    if is_this {
                        audio.toggle_play_pause();
                    } else {
                        audio.play_queue(queue.to_vec(), idx);
                    }
                }
                ui.add_space(10.0);
                ui.label(txt_med(
                    format!("{num}"),
                    12.5,
                    if is_this {
                        vis.wave_accent
                    } else {
                        vis.text_secondary
                    },
                ));
                ui.add_space(6.0);
                if ui
                    .add(
                        egui::Button::new(txt_reg(
                            track.user.display_name(),
                            13.0,
                            if is_this {
                                vis.wave_accent
                            } else {
                                vis.text_secondary
                            },
                        ))
                        .frame(false),
                    )
                    .clicked()
                {
                    hub.open_artist(track.user.id);
                }
                ui.label(txt_reg("·", 13.0, vis.text_secondary));
                if ui
                    .add(
                        egui::Button::new(txt_semi(
                            &track.title,
                            13.0,
                            if is_this {
                                vis.wave_accent
                            } else {
                                vis.text_primary
                            },
                        ))
                        .frame(false),
                    )
                    .clicked()
                {
                    hub.open_track_hero(track.clone());
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(ref mut rm) = offline_remove_slot
                        && icon_btn(
                            ui,
                            ("rm_off", track.id, idx),
                            Icon::Trash,
                            Vec2::splat(26.0),
                            13.0,
                            Color32::TRANSPARENT,
                            Color32::from_rgba_unmultiplied(255, 85, 0, 38),
                            vis.text_secondary,
                            SC_ORANGE,
                            4.0,
                        )
                        .clicked()
                    {
                        **rm = Some(track.id);
                    }
                    if let Some(bytes) = file_size_bytes {
                        let mb = bytes as f64 / (1024.0 * 1024.0);
                        ui.label(txt_reg(format!("{mb:.1} MB"), 11.2, vis.text_secondary));
                        ui.add_space(6.0);
                    }
                    ui.label(txt_reg(
                        format_time_ms(track.duration_ms()),
                        12.0,
                        vis.text_secondary,
                    ));
                    if !track.is_local() {
                        if icon_btn(
                            ui,
                            ("row_pl_add", track.id, idx),
                            Icon::ListPlus,
                            Vec2::splat(26.0),
                            13.0,
                            Color32::TRANSPARENT,
                            vis.surface_hover,
                            vis.text_secondary,
                            vis.text_primary,
                            4.0,
                        )
                        .on_hover_text(loc("Add to playlist", "В плейлист"))
                        .clicked()
                        {
                            hub.add_to_playlist_track = Some(track.clone());
                        }
                        if hub.is_like_pending(track.id) {
                            ui.add(egui::Spinner::new().size(14.0))
                                .on_hover_text(loc("Syncing like…", "Синхронизация лайка…"));
                        } else if icon_btn(
                            ui,
                            ("row_lk", track.id, idx),
                            if is_liked {
                                Icon::HeartFilled
                            } else {
                                Icon::Heart
                            },
                            Vec2::splat(26.0),
                            13.0,
                            Color32::TRANSPARENT,
                            vis.surface_hover,
                            if is_liked {
                                SC_ORANGE
                            } else {
                                vis.text_secondary
                            },
                            if is_liked {
                                SC_ORANGE
                            } else {
                                vis.text_primary
                            },
                            4.0,
                        )
                        .clicked()
                        {
                            hub.toggle_like(track);
                        }
                    }
                });
            });
        })
        .response;
    attach_track_context_menu(&row_resp, track, hub, audio, snap);

    let sep = ui.allocate_space(Vec2::new(ui.available_width(), 1.0)).1;
    ui.painter().rect_filled(
        sep,
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(255, 255, 255, 10),
    );
}
