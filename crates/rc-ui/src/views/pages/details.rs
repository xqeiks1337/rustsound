use super::*;

/// ФИРМЕННЫЙ HERO-ЭКРАН ТРЕКА (1-в-1 со скриншотом `final_step_30.png` на `soundcloud.com`!):
/// тёплый градиент от обложки, чёрная 64x64 кнопка Play с белой иконкой, `#121212` плашка заголовка,
/// крупная правая обложка, плотная оранжево-белая волна с аватарками и `#303030` ряд кнопок действий!
pub(super) fn render_track_hero_page(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    let Some(track) = hub.current_track_detail.clone() else {
        ui.label(txt_reg("Трек не выбран", 13.0, vis.text_secondary));
        return;
    };
    let is_this = snap.current_track.as_ref().map(|t| t.id) == Some(track.id);
    let is_playing = is_this && snap.state.is_active();
    let is_liked = hub.liked_ids.contains(&track.id);
    let peaks = hub.request_waveform(&track).map(|v| v.to_vec());
    let comments = hub.request_comments(track.id).map(|v| v.to_vec());

    // Вычисляем тёплый оттенок Hero-баннера от обложки трека
    let hero_tint = track
        .best_artwork_url()
        .and_then(|u| images.accent_for_url(&u))
        .map(|c| {
            Color32::from_rgb(
                ((c[0] as f32 * 0.48) as u8).clamp(48, 128),
                ((c[1] as f32 * 0.44) as u8).clamp(42, 108),
                ((c[2] as f32 * 0.42) as u8).clamp(38, 105),
            )
        })
        .unwrap_or(Color32::from_rgb(98, 72, 56));

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // 1. HERO-БАННЕР 320px
            let hero_w = ui.available_width();
            let (hero_rect, _) = ui.allocate_exact_size(Vec2::new(hero_w, 316.0), Sense::hover());
            let hp = ui.painter_at(hero_rect);
            let cr = CornerRadius::same(if vis.is_classic {
                2
            } else {
                vis.card_rounding as u8
            });
            hp.rect_filled(hero_rect, cr, hero_tint);
            // Мягкое затемнение к нижнему краю баннера
            hp.rect_filled(
                Rect::from_min_max(
                    Pos2::new(hero_rect.left(), hero_rect.center().y),
                    hero_rect.max,
                ),
                cr,
                Color32::from_black_alpha(48),
            );

            // Внутренний слой баннера
            let inner_hero = hero_rect.shrink(22.0);
            let mut hero_ui = ui.new_child(egui::UiBuilder::new().max_rect(inner_hero));
            hero_ui.horizontal(|ui| {
                // Левая колонка Hero: Play 60x60 + #121212 плашки названия/артиста + огромная волна
                let left_w = (inner_hero.width() - 296.0).max(260.0);
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    ui.horizontal(|ui| {
                        // Фирменная ЧЁРНАЯ 60x60 круглая кнопка Play с БЕЛОЙ иконкой!
                        if circle_play_btn(
                            ui,
                            ("hero_play", track.id),
                            is_playing,
                            60.0,
                            SC_BG_DARK,
                            Color32::WHITE,
                        )
                        .clicked()
                        {
                            if is_this {
                                audio.toggle_play_pause();
                            } else {
                                audio.play_single((*track).clone());
                            }
                        }

                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(18, 18, 18, 232))
                                .inner_margin(Margin::symmetric(10, 5))
                                .show(ui, |ui| {
                                    ui.label(txt_bold(&track.title, 20.0, Color32::WHITE));
                                });
                            ui.add_space(4.0);
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(18, 18, 18, 220))
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    if ui
                                        .add(
                                            egui::Button::new(txt_med(
                                                track.user.display_name(),
                                                13.5,
                                                Color32::from_rgb(190, 190, 195),
                                            ))
                                            .frame(false),
                                        )
                                        .clicked()
                                    {
                                        hub.open_artist(track.user.id);
                                    }
                                });
                        });

                        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                            if let Some(ref g) = track.genre
                                && !g.trim().is_empty()
                            {
                                Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(24, 24, 28, 210))
                                    .corner_radius(CornerRadius::same(12))
                                    .inner_margin(Margin::symmetric(10, 4))
                                    .show(ui, |ui| {
                                        ui.label(txt_med(format!("# {g}"), 11.5, Color32::WHITE));
                                    });
                            }
                        });
                    });

                    ui.add_space(86.0);

                    let progress = if is_this && snap.duration_secs > 0.1 {
                        (snap.position_secs / snap.duration_secs).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };
                    if let Some(sf) = draw_interactive_waveform(
                        ui,
                        Vec2::new(left_w, 102.0),
                        WaveformParams {
                            id_salt: track.id ^ 0x4242,
                            peaks: peaks.as_deref(),
                            spectrum: &snap.spectrum,
                            progress,
                            buffered: if is_this { snap.buffered_fraction } else { 0.0 },
                            duration_ms: track.duration_ms(),
                            style: vis.wave_style,
                            accent: vis.wave_accent,
                            unplayed: Color32::from_rgba_unmultiplied(255, 255, 255, 225),
                            glow: vis.glow,
                            comments: comments.as_deref(),
                            show_comments: true,
                            show_time_badges: true,
                            is_playing_this: is_playing,
                        },
                    ) {
                        if is_this {
                            audio.seek_fraction(sf);
                        } else {
                            audio.play_single((*track).clone());
                        }
                    }
                });

                ui.add_space(20.0);

                // Правая крупная обложка 272x272
                draw_artwork(
                    ui,
                    images,
                    track.best_artwork_url().as_deref(),
                    272.0,
                    if vis.is_classic {
                        4.0
                    } else {
                        vis.card_rounding
                    },
                    vis.accent,
                    false,
                );
            });

            ui.add_space(18.0);

            // 2. РЯД КВАДРАТНЫХ `#303030` КНОПОК ДЕЙСТВИЙ + СЧЁТЧИКИ (1-в-1 к сайту!)
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if icon_btn(
                    ui,
                    ("hero_like", track.id),
                    if is_liked {
                        Icon::HeartFilled
                    } else {
                        Icon::Heart
                    },
                    Vec2::new(40.0, 32.0),
                    15.0,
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
                .on_hover_text("Лайк")
                .clicked()
                {
                    hub.toggle_like(&track);
                }

                if icon_btn(
                    ui,
                    ("hero_queue", track.id),
                    Icon::Queue,
                    Vec2::new(40.0, 32.0),
                    15.0,
                    vis.surface_btn,
                    vis.surface_hover,
                    vis.text_primary,
                    vis.text_primary,
                    4.0,
                )
                .on_hover_text("Добавить следующим в очередь")
                .clicked()
                {
                    audio.enqueue_next((*track).clone());
                    hub.push_toast("Добавлено в очередь");
                }

                if let Some(ref perm) = track.permalink_url
                    && icon_btn(
                        ui,
                        ("hero_copy", track.id),
                        Icon::Link,
                        Vec2::new(40.0, 32.0),
                        15.0,
                        vis.surface_btn,
                        vis.surface_hover,
                        vis.text_primary,
                        vis.text_primary,
                        4.0,
                    )
                    .on_hover_text("Скопировать ссылку SoundCloud")
                    .clicked()
                {
                    ui.ctx().copy_text(perm.clone());
                    hub.push_toast("Ссылка скопирована");
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(lc) = track.likes_count {
                        ui.label(txt_reg(format_compact_num(lc), 12.0, vis.text_secondary));
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                        draw_icon(ui.painter(), r, Icon::HeartFilled, vis.text_secondary);
                        ui.add_space(10.0);
                    }
                    if let Some(pl) = track.playback_count {
                        ui.label(txt_reg(format_compact_num(pl), 12.0, vis.text_secondary));
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                        draw_icon(ui.painter(), r, Icon::Play, vis.text_secondary);
                    }
                });
            });

            ui.add_space(22.0);

            // 3. НИЖНЯЯ ЗОНА: КОЛОНКА АРТИСТА СЛЕВА + ОПИСАНИЕ И КОММЕНТАРИИ СПРАВА
            ui.horizontal_top(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(136.0);
                    draw_artwork(
                        ui,
                        images,
                        track.user.avatar_hq().as_deref(),
                        116.0,
                        58.0,
                        vis.accent,
                        false,
                    );
                    ui.add_space(10.0);
                    if ui
                        .add(
                            egui::Button::new(txt_semi(
                                track.user.display_name(),
                                13.5,
                                vis.text_primary,
                            ))
                            .frame(false),
                        )
                        .clicked()
                    {
                        hub.open_artist(track.user.id);
                    }
                    ui.label(txt_reg(
                        format!("{} подп.", format_compact_num(track.user.followers_count)),
                        11.5,
                        vis.text_secondary,
                    ));
                    ui.add_space(10.0);
                    let following = hub.followed_ids.contains(&track.user.id);
                    let f_bg = if following {
                        vis.surface_btn
                    } else {
                        Color32::WHITE
                    };
                    if pill_btn(
                        ui,
                        ("hero_artist_follow", track.user.id),
                        if following {
                            loc("Following", "Вы подписаны")
                        } else {
                            loc("Follow", "Подписаться")
                        },
                        None,
                        Vec2::new(116.0, 30.0),
                        f_bg,
                        vis.surface_hover,
                        if following {
                            vis.text_secondary
                        } else {
                            contrast_fg(f_bg)
                        },
                        None,
                        6.0,
                    )
                    .clicked()
                    {
                        hub.toggle_follow(track.user.id, track.user.display_name());
                    }
                    ui.add_space(6.0);
                    if pill_btn(
                        ui,
                        ("hero_artist_open", track.user.id),
                        loc("Profile", "Профиль"),
                        None,
                        Vec2::new(116.0, 28.0),
                        vis.surface_btn,
                        vis.surface_hover,
                        vis.text_primary,
                        None,
                        6.0,
                    )
                    .clicked()
                    {
                        hub.open_artist(track.user.id);
                    }
                });

                ui.add_space(22.0);

                ui.vertical(|ui| {
                    // Быстрые действия: Репост, В плейлист, Включить следующим, Поделиться карточкой / таймкодом
                    ui.horizontal_wrapped(|ui| {
                        let reposted = hub.reposted_ids.contains(&track.id);
                        if pill_btn(
                            ui,
                            ("hero_repost", track.id),
                            if reposted {
                                loc("Reposted", "Репостнут")
                            } else {
                                loc("Repost", "Репост")
                            },
                            Some(Icon::Repost),
                            Vec2::new(104.0, 30.0),
                            if reposted { SC_ORANGE } else { vis.surface_btn },
                            vis.surface_hover,
                            if reposted {
                                Color32::WHITE
                            } else {
                                vis.text_primary
                            },
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            hub.toggle_repost(&track);
                        }
                        if pill_btn(
                            ui,
                            ("hero_add_pl", track.id),
                            loc("+ Playlist", "+ В плейлист"),
                            Some(Icon::ListPlus),
                            Vec2::new(124.0, 30.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            hub.add_to_playlist_track = Some((*track).clone());
                        }
                        if pill_btn(
                            ui,
                            ("hero_play_next", track.id),
                            loc("Play Next", "Следующим"),
                            Some(Icon::Queue),
                            Vec2::new(112.0, 30.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            8.0,
                        )
                        .clicked()
                        {
                            audio.enqueue_next((*track).clone());
                            hub.push_toast(loc("Added to play next", "Включим следующим"));
                        }
                        if pill_btn(
                            ui,
                            ("hero_share_card", track.id),
                            loc("Copy Card PNG", "Карточка PNG"),
                            Some(Icon::Copy),
                            Vec2::new(134.0, 30.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            8.0,
                        )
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
                            hub.copy_share_card_to_clipboard(&track, pos, dur);
                        }
                        if let Some(ref url) = track.permalink_url {
                            let is_cur = snap
                                .current_track
                                .as_ref()
                                .is_some_and(|c| c.id == track.id);
                            let pos = if is_cur { snap.position_secs } else { 0.0 };
                            if pill_btn(
                                ui,
                                ("hero_share_ts", track.id),
                                loc("Link + Time", "Ссылка с таймкодом"),
                                Some(Icon::Link),
                                Vec2::new(152.0, 30.0),
                                vis.surface_btn,
                                vis.surface_hover,
                                vis.text_primary,
                                None,
                                8.0,
                            )
                            .clicked()
                            {
                                let clean = url.split('?').next().unwrap_or(url);
                                let link = if pos > 2.0 {
                                    format!(
                                        "{clean}#t={}:{:02}",
                                        (pos as u64) / 60,
                                        (pos as u64) % 60
                                    )
                                } else {
                                    clean.to_string()
                                };
                                ui.ctx().copy_text(link);
                                hub.push_toast(loc("Link copied!", "Ссылка скопирована!"));
                            }
                        }
                    });
                    ui.add_space(14.0);

                    // Кликабельные таймкоды / Главы микса (автоматический парсер описания!)
                    if let Some(ref desc) = track.description {
                        let chapters = rc_core::parse_track_chapters(
                            desc,
                            track.duration_ms() as f64 / 1000.0,
                        );
                        if !chapters.is_empty() {
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                                .stroke(Stroke::new(1.0, vis.card_stroke))
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.label(txt_semi(
                                        format!(
                                            "{} ({})",
                                            loc("Tracklist / Chapters", "Таймкоды / Главы микса"),
                                            chapters.len()
                                        ),
                                        13.5,
                                        vis.text_primary,
                                    ));
                                    ui.add_space(6.0);
                                    for (ci, ch) in chapters.iter().enumerate() {
                                        let ts = crate::widgets::format_time_secs(ch.time_secs);
                                        ui.horizontal(|ui| {
                                            if pill_btn(
                                                ui,
                                                ("ch_seek", ci),
                                                &ts,
                                                None,
                                                Vec2::new(56.0, 22.0),
                                                Color32::from_rgba_unmultiplied(255, 85, 0, 36),
                                                Color32::from_rgba_unmultiplied(255, 85, 0, 74),
                                                SC_ORANGE,
                                                None,
                                                6.0,
                                            )
                                            .clicked()
                                            {
                                                let is_cur = snap
                                                    .current_track
                                                    .as_ref()
                                                    .is_some_and(|c| c.id == track.id);
                                                if is_cur {
                                                    audio.seek_seconds(ch.time_secs);
                                                } else {
                                                    audio.play_at_offset(
                                                        vec![(*track).clone()],
                                                        0,
                                                        ch.time_secs,
                                                    );
                                                }
                                            }
                                            ui.label(txt_reg(&ch.label, 12.5, vis.text_primary));
                                        });
                                        ui.add_space(3.0);
                                    }
                                });
                            ui.add_space(14.0);
                        } else if !desc.trim().is_empty() {
                            let short: String = desc.chars().take(340).collect();
                            ui.label(txt_reg(short, 13.0, vis.text_primary));
                            ui.add_space(16.0);
                        }
                    }

                    // Написание тайм-комментария прямо на волну трека!
                    let comm_list = comments.unwrap_or_default();
                    ui.label(txt_semi(
                        format!("Комментарии ({})", comm_list.len()),
                        14.5,
                        vis.text_primary,
                    ));
                    ui.add_space(8.0);
                    let is_cur = snap
                        .current_track
                        .as_ref()
                        .is_some_and(|c| c.id == track.id);
                    let cur_ms = if is_cur {
                        (snap.position_secs * 1000.0) as u64
                    } else {
                        0
                    };
                    ui.horizontal(|ui| {
                        let ed = ui.add(
                            egui::TextEdit::singleline(&mut hub.comment_draft)
                                .desired_width((ui.available_width() - 180.0).max(160.0))
                                .hint_text(format!(
                                    "{} {}...",
                                    loc("Write a timed comment at", "Комментарий на"),
                                    format_time_ms(cur_ms)
                                )),
                        );
                        let enter =
                            ed.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        if (pill_btn(
                            ui,
                            "post_comm_btn",
                            &format!("{} {}", loc("Send at", "На"), format_time_ms(cur_ms)),
                            Some(Icon::MessageSquare),
                            Vec2::new(136.0, 28.0),
                            Color32::WHITE,
                            Color32::from_rgb(232, 232, 238),
                            contrast_fg(Color32::WHITE),
                            None,
                            8.0,
                        )
                        .clicked()
                            || enter)
                            && !hub.comment_draft.trim().is_empty()
                        {
                            let body = std::mem::take(&mut hub.comment_draft);
                            hub.post_comment(track.id, body, cur_ms);
                        }
                    });
                    ui.add_space(10.0);
                    if comm_list.is_empty() {
                        ui.label(txt_reg("Комментариев пока нет.", 12.5, vis.text_secondary));
                    } else {
                        for c in comm_list.iter().take(40) {
                            ui.horizontal(|ui| {
                                ui.label(txt_semi(&c.user_name, 12.5, vis.text_primary));
                                if ui
                                    .add(
                                        egui::Button::new(txt_med(
                                            format!("на {}", format_time_ms(c.timestamp_ms)),
                                            11.5,
                                            SC_ORANGE,
                                        ))
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    let sec = c.timestamp_ms as f64 / 1000.0;
                                    if is_cur {
                                        audio.seek_seconds(sec);
                                    } else {
                                        audio.play_at_offset(vec![(*track).clone()], 0, sec);
                                    }
                                }
                            });
                            ui.label(txt_reg(&c.body, 13.0, vis.text_primary));
                            ui.add_space(10.0);
                        }
                    }
                });
            });

            ui.add_space(96.0);
        });
}

/// ФИРМЕННЫЙ HERO-ЭКРАН ПЛЕЙЛИСТА (1-в-1 со скриншотом `step_16.png` на `soundcloud.com`!).
pub(super) fn render_playlist_hero_page(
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
            if hub.loading_playlist_detail {
                ui.spinner();
                return;
            }
            let Some(pl) = hub.current_playlist.clone() else {
                ui.label(txt_reg("Плейлист не выбран", 13.0, vis.text_secondary));
                return;
            };

            let hero_tint = pl
                .best_artwork_url()
                .and_then(|u| images.accent_for_url(&u))
                .map(|c| {
                    Color32::from_rgb(
                        ((c[0] as f32 * 0.46) as u8).clamp(44, 120),
                        ((c[1] as f32 * 0.42) as u8).clamp(40, 105),
                        ((c[2] as f32 * 0.42) as u8).clamp(38, 105),
                    )
                })
                .unwrap_or(Color32::from_rgb(84, 66, 54));

            let hero_w = ui.available_width();
            let (hero_rect, _) = ui.allocate_exact_size(Vec2::new(hero_w, 290.0), Sense::hover());
            let hp = ui.painter_at(hero_rect);
            let cr = CornerRadius::same(if vis.is_classic {
                2
            } else {
                vis.card_rounding as u8
            });
            hp.rect_filled(hero_rect, cr, hero_tint);

            let inner = hero_rect.shrink(22.0);
            let mut hui = ui.new_child(egui::UiBuilder::new().max_rect(inner));
            hui.horizontal(|ui| {
                let left_w = (inner.width() - 270.0).max(240.0);
                ui.vertical(|ui| {
                    ui.set_width(left_w);
                    ui.horizontal(|ui| {
                        let first_playing = pl
                            .tracks
                            .iter()
                            .any(|t| snap.current_track.as_ref().map(|c| c.id) == Some(t.id))
                            && snap.state.is_active();
                        if circle_play_btn(
                            ui,
                            ("pl_hero_play", pl.id),
                            first_playing,
                            60.0,
                            SC_BG_DARK,
                            Color32::WHITE,
                        )
                        .clicked()
                        {
                            if first_playing {
                                audio.pause();
                            } else if !pl.tracks.is_empty() {
                                audio.play_queue(pl.tracks.clone(), 0);
                            }
                        }
                        ui.add_space(12.0);
                        ui.vertical(|ui| {
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(18, 18, 18, 232))
                                .inner_margin(Margin::symmetric(10, 5))
                                .show(ui, |ui| {
                                    ui.label(txt_bold(&pl.title, 20.0, Color32::WHITE));
                                });
                            ui.add_space(4.0);
                            Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(18, 18, 18, 220))
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.label(txt_med(
                                        format!(
                                            "{}  ·  {} треков",
                                            pl.user.display_name(),
                                            pl.tracks.len()
                                        ),
                                        12.5,
                                        Color32::from_rgb(195, 195, 200),
                                    ));
                                });
                        });
                    });
                });

                ui.add_space(18.0);
                draw_artwork(
                    ui,
                    images,
                    pl.best_artwork_url().as_deref(),
                    246.0,
                    if vis.is_classic {
                        4.0
                    } else {
                        vis.card_rounding
                    },
                    vis.accent,
                    false,
                );
            });

            ui.add_space(14.0);
            let is_my_playlist = hub
                .api
                .current_profile()
                .is_some_and(|me| me.id != 0 && me.id == pl.user.id);

            let missing_offline = hub.count_missing_offline(&pl.tracks);
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut hub.playlist_filter_query)
                        .desired_width(240.0)
                        .hint_text(loc("Filter tracks in playlist...", "Поиск в плейлисте...")),
                );
                if !pl.tracks.is_empty()
                    && pill_btn(
                        ui,
                        ("pl_dl_btn", pl.id),
                        &if missing_offline == 0 {
                            loc("All saved offline ✓", "Всё скачано ✓").to_string()
                        } else {
                            format!(
                                "{} ({missing_offline})",
                                loc("Download playlist", "Скачать плейлист")
                            )
                        },
                        Some(Icon::Download),
                        Vec2::new(196.0, 30.0),
                        Color32::WHITE,
                        Color32::from_rgb(232, 232, 238),
                        contrast_fg(Color32::WHITE),
                        None,
                        15.0,
                    )
                    .clicked()
                {
                    hub.download_playlist_offline(audio, pl.tracks.clone(), &pl.title);
                }
                if is_my_playlist
                    && pill_btn(
                        ui,
                        ("pl_del_btn", pl.id),
                        loc("Delete Playlist", "Удалить плейлист"),
                        Some(Icon::Trash),
                        Vec2::new(142.0, 30.0),
                        Color32::from_rgba_unmultiplied(255, 85, 0, 36),
                        Color32::from_rgba_unmultiplied(255, 85, 0, 74),
                        SC_ORANGE,
                        None,
                        15.0,
                    )
                    .clicked()
                {
                    hub.delete_playlist_by_id(pl.id);
                }
            });
            crate::views::queue_modals::render_download_status(
                ui,
                hub,
                audio,
                snap,
                vis.text_secondary,
            );

            ui.add_space(12.0);
            let filtered_tracks = hub.filtered_playlist_arc();
            let mut remove_track_id = None;
            draw_virtualized_clean_rows(
                ui,
                &filtered_tracks,
                hub,
                audio,
                snap,
                images,
                vis,
                if is_my_playlist {
                    Some(&mut remove_track_id)
                } else {
                    None
                },
            );
            if let Some(tid) = remove_track_id {
                hub.remove_track_from_playlist(pl.id, tid);
            }
            ui.add_space(96.0);
        });
}

pub(super) fn render_artist_page(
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
            if hub.loading_artist {
                ui.spinner();
                return;
            }
            let Some(artist) = hub.current_artist.clone() else {
                ui.label(txt_reg("Артист не выбран", 13.0, vis.text_secondary));
                return;
            };

            ui.horizontal(|ui| {
                draw_artwork(
                    ui,
                    images,
                    artist.profile.avatar_hq().as_deref(),
                    118.0,
                    59.0,
                    vis.accent,
                    false,
                );
                ui.add_space(18.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(txt_bold(
                            artist.profile.display_name(),
                            24.0,
                            vis.text_primary,
                        ));
                        ui.add_space(12.0);
                        let is_me = hub
                            .api
                            .current_profile()
                            .is_some_and(|me| me.id == artist.profile.id);
                        if !is_me {
                            let following = hub.followed_ids.contains(&artist.profile.id);
                            let f_bg = if following {
                                vis.surface_btn
                            } else {
                                Color32::WHITE
                            };
                            if pill_btn(
                                ui,
                                ("art_follow", artist.profile.id),
                                if following {
                                    loc("Following", "Вы подписаны")
                                } else {
                                    loc("Follow", "Подписаться")
                                },
                                None,
                                Vec2::new(118.0, 32.0),
                                f_bg,
                                vis.surface_hover,
                                if following {
                                    vis.text_secondary
                                } else {
                                    contrast_fg(f_bg)
                                },
                                None,
                                16.0,
                            )
                            .clicked()
                            {
                                hub.toggle_follow(artist.profile.id, artist.profile.display_name());
                            }
                        }
                    });
                    ui.add_space(4.0);
                    ui.label(txt_reg(
                        format!(
                            "{} подписчиков  ·  {} треков",
                            format_compact_num(artist.profile.followers_count),
                            artist.profile.track_count
                        ),
                        13.0,
                        vis.text_secondary,
                    ));
                    if let Some(ref desc) = artist.profile.description {
                        let short: String = desc.chars().take(200).collect();
                        if !short.trim().is_empty() {
                            ui.add_space(6.0);
                            ui.label(txt_reg(short, 12.5, vis.text_secondary));
                        }
                    }
                });
            });

            ui.add_space(22.0);
            if !artist.top_tracks.is_empty() {
                ui.label(txt_bold("Популярные треки", 18.0, vis.text_primary));
                ui.add_space(12.0);
                draw_track_collection(ui, &artist.top_tracks, hub, audio, snap, images, vis);
                ui.add_space(22.0);
            }
            if !artist.playlists.is_empty() {
                ui.label(txt_bold("Плейлисты и альбомы", 18.0, vis.text_primary));
                ui.add_space(12.0);
                draw_borderless_playlist_row(ui, 888, &artist.playlists, hub, images, vis);
            }
            ui.add_space(28.0);
        });
}

