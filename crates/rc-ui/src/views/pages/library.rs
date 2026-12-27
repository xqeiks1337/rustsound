use super::*;

/// Единая страница `Library` (`Лайки`, `Плейлисты`, `История`, `Оффлайн`, `Локальные ПК`).
pub(super) fn render_library_page(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    images: &mut ImageStore,
    vis: &PageVisuals,
) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for tab in [
            LibraryTab::Likes,
            LibraryTab::Playlists,
            LibraryTab::History,
            LibraryTab::Offline,
            LibraryTab::Local,
        ] {
            if sc_nav_tab(
                ui,
                tab.title(),
                hub.library_tab == tab && !hub.archive_open,
                38.0,
                vis.text_primary,
                vis.text_secondary,
            )
            .clicked()
            {
                hub.archive_open = false;
                hub.library_tab = tab;
                match tab {
                    LibraryTab::History if hub.history.is_empty() => hub.load_history(),
                    LibraryTab::Offline => hub.reload_offline_list(),
                    LibraryTab::Local => hub.rescan_local_tracks(),
                    _ => {}
                }
            }
        }
        if ui.selectable_label(hub.archive_open,loc("My reposts","Мои репосты")).clicked() {
            hub.archive_open = true;
            hub.play_all_pending = None;
            if hub.archive.is_none() { hub.load_archive(); }
        }
    });
    if hub.archive_open {
        let list = hub.archive.clone().unwrap_or_default();
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{} · {}",loc("Reposted tracks","Репосты треков"),list.len()));
            if hub.archive_loading { ui.spinner(); }
            else if ui.button(loc("Refresh","Обновить")).clicked() { hub.load_archive(); }
            if !list.is_empty() && ui.button(loc("Play all","Слушать всё")).clicked() {
                audio.play_queue(list.as_ref().clone(),0);
            }
        });
        ScrollArea::vertical().id_salt("my_reposts").show(ui,|ui| {
            let sets = hub.archive_sets.clone();
            if !sets.is_empty() {
                ui.collapsing(format!("{} · {}",loc("Playlists","Плейлисты"),sets.len()), |ui| {
                    for pl in sets.iter() {
                        if ui.link(&pl.title).clicked() { hub.open_playlist_ref(pl); }
                    }
                });
            }
            draw_track_collection(ui,&list,hub,audio,snap,images,vis)
        });
        return;
    }
    let sep_rect = ui.allocate_space(Vec2::new(ui.available_width(), 1.0)).1;
    ui.painter()
        .rect_filled(sep_rect, CornerRadius::ZERO, vis.card_stroke);
    ui.add_space(16.0);

    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| match hub.library_tab {
            LibraryTab::Likes => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(txt_bold(
                        format!("{} ({})", loc("Liked Tracks", "Лайкнутые треки"), hub.likes.len()),
                        19.0,
                        vis.text_primary,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let missing_likes = hub.count_missing_offline(&hub.likes);
                        if !hub.likes.is_empty()
                            && pill_btn(
                                ui,
                                "likes_dl_all",
                                &if missing_likes == 0 {
                                    loc("All offline ✓", "Всё оффлайн ✓").to_string()
                                } else {
                                    format!(
                                        "{} ({missing_likes})",
                                        loc("Download all", "Скачать все")
                                    )
                                },
                                Some(Icon::Download),
                                Vec2::new(152.0, 28.0),
                                vis.surface_btn,
                                vis.surface_hover,
                                vis.text_primary,
                                None,
                                14.0,
                            )
                            .clicked()
                        {
                            let list = hub.filtered_likes_arc().as_ref().clone();
                            hub.download_playlist_offline(
                                audio,
                                list,
                                loc("Likes", "Лайки"),
                            );
                        }
                        if hub.play_all_pending.is_some() {
                            if ui.button(loc("Cancel", "Отмена")).clicked() {
                                hub.play_all_pending = None;
                            }
                            ui.spinner();
                        } else if !hub.likes.is_empty() && ui.button(loc("Play all", "Слушать всё")).clicked() {
                            hub.play_all_pending = Some((audio.radio_generation(), hub.likes_filter_query.clone(), hub.likes_sort));
                            hub.tick_play_all(audio);
                        }
                    });
                });

                // Мгновенный поиск и сортировка ВНУТРИ своих лайков!
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut hub.likes_filter_query)
                            .desired_width(240.0)
                            .hint_text(loc("Filter in likes (title, artist, genre)...", "Поиск в лайках (трек, артист, жанр)...")),
                    );
                    for (mode, lbl) in [
                        (TrackSortMode::Newest, loc("Newest", "Новые")),
                        (TrackSortMode::Oldest, loc("Oldest", "Старые")),
                        (TrackSortMode::Title, loc("A–Z", "Название")),
                        (TrackSortMode::Artist, loc("Artist", "Артист")),
                        (TrackSortMode::Duration, loc("Length", "Длительность")),
                    ] {
                        let act = hub.likes_sort == mode;
                        let bg = if act { Color32::WHITE } else { vis.surface_btn };
                        if pill_btn(
                            ui,
                            ("lk_sort", mode as u8),
                            lbl,
                            None,
                            Vec2::new(66.0, 26.0),
                            bg,
                            vis.surface_hover,
                            if act { contrast_fg(bg) } else { vis.text_primary },
                            None,
                            13.0,
                        )
                        .clicked()
                        {
                            hub.likes_sort = mode;
                        }
                    }
                });

                ui.add_space(14.0);
                if hub.loading_likes && hub.likes.is_empty() {
                    ui.spinner();
                } else {
                    let list = hub.filtered_likes_arc();
                    draw_track_collection(ui, &list, hub, audio, snap, images, vis);

                    if hub.likes_next_href.is_some() {
                        ui.add_space(14.0);
                        ui.vertical_centered(|ui| {
                            if pill_btn(
                                ui,
                                "likes_load_more",
                                if hub.loading_likes { loc("Loading...", "Загружаем...") } else { loc("Load more likes", "Загрузить ещё лайки") },
                                None,
                                Vec2::new(180.0, 34.0),
                                vis.surface_btn,
                                vis.surface_hover,
                                vis.text_primary,
                                None,
                                17.0,
                            )
                            .clicked()
                            {
                                hub.load_more_likes();
                            }
                        });
                    }
                }
                ui.add_space(96.0);
            }
            LibraryTab::Playlists => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(txt_bold(
                        format!("{} ({})", loc("Playlists & Albums", "Плейлисты и альбомы"), hub.playlists.len()),
                        19.0,
                        vis.text_primary,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if pill_btn(
                            ui,
                            "lib_import_vk_btn",
                            loc("Import (VK / Spotify / Yandex)", "Импорт (VK / Spotify / Яндекс)"),
                            Some(Icon::Download),
                            Vec2::new(208.0, 30.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            15.0,
                        )
                        .clicked()
                        {
                            hub.open_import_panel();
                        }
                        if pill_btn(
                            ui,
                            "lib_create_local_pl_go",
                            loc("Local Playlist (Offline)", "Локальный плейлист"),
                            Some(Icon::Folder),
                            Vec2::new(168.0, 30.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            15.0,
                        )
                        .clicked()
                            && !hub.new_playlist_title.trim().is_empty()
                        {
                            let title = std::mem::take(&mut hub.new_playlist_title);
                            hub.create_local_playlist(title, Vec::new());
                        }
                        if pill_btn(
                            ui,
                            "lib_create_pl_go",
                            loc("Create Playlist", "Создать в SoundCloud"),
                            Some(Icon::Plus),
                            Vec2::new(168.0, 30.0),
                            Color32::WHITE,
                            Color32::from_rgb(232, 232, 238),
                            contrast_fg(Color32::WHITE),
                            None,
                            15.0,
                        )
                        .clicked()
                            && !hub.new_playlist_title.trim().is_empty()
                        {
                            let title = hub.new_playlist_title.clone();
                            hub.create_playlist_with_tracks(title, Vec::new(), hub.new_playlist_public);
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut hub.new_playlist_title)
                                .desired_width(190.0)
                                .hint_text(loc("New playlist name...", "Название нового плейлиста...")),
                        );
                    });
                });
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut hub.playlists_filter_query)
                            .desired_width(240.0)
                            .hint_text(loc("Find playlist (title, author)...", "Найти плейлист (название, автор)...")),
                    );
                    ui.checkbox(
                        &mut hub.playlists_mine_only,
                        loc("Mine only", "Только мои"),
                    );
                    for (mode, lbl) in [
                        (0u8, loc("Default", "По порядку")),
                        (1u8, loc("A–Z", "Название")),
                        (2u8, loc("Tracks", "Треков")),
                    ] {
                        let act = hub.playlists_sort_mode == mode;
                        let bg = if act { Color32::WHITE } else { vis.surface_btn };
                        if pill_btn(
                            ui,
                            ("pl_sort", mode),
                            lbl,
                            None,
                            Vec2::new(76.0, 26.0),
                            bg,
                            vis.surface_hover,
                            if act { contrast_fg(bg) } else { vis.text_primary },
                            None,
                            13.0,
                        )
                        .clicked()
                        {
                            hub.playlists_sort_mode = mode;
                        }
                    }
                    if pill_btn(
                        ui,
                        "lib_pl_refresh",
                        loc("Refresh", "Обновить"),
                        Some(Icon::Refresh),
                        Vec2::new(112.0, 26.0),
                        vis.surface_btn,
                        vis.surface_hover,
                        vis.text_primary,
                        None,
                        13.0,
                    )
                    .clicked()
                    {
                        hub.load_playlists();
                    }
                });
                if let Some(ref pl_err) = hub.playlists_error.clone() {
                    ui.add_space(10.0);
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(248, 113, 113, 28))
                        .stroke(Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(248, 113, 113, 120),
                        ))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(txt_reg(
                                    format!("{}: {pl_err}", loc("Playlists failed to load", "Ошибка загрузки плейлистов")),
                                    12.0,
                                    Color32::from_rgb(252, 165, 165),
                                ));
                                if ui.button(loc("Retry", "Повторить")).clicked() {
                                    hub.load_playlists();
                                }
                            });
                        });
                }
                ui.add_space(14.0);
                if hub.loading_playlists && hub.playlists.is_empty() {
                    ui.spinner();
                } else {
                    let q = hub.playlists_filter_query.trim().to_lowercase();
                    let my_id = hub.api.current_profile().map(|p| p.id).unwrap_or(0);
                    let mut pls: Vec<_> = hub
                        .playlists
                        .iter()
                        .filter(|pl| {
                            if hub.playlists_mine_only && my_id != 0 && pl.user.id != my_id {
                                return false;
                            }
                            if q.is_empty() {
                                return true;
                            }
                            pl.title.to_lowercase().contains(&q)
                                || pl.user.display_name().to_lowercase().contains(&q)
                        })
                        .cloned()
                        .collect();
                    match hub.playlists_sort_mode {
                        1 => pls.sort_by_key(|a| a.title.to_lowercase()),
                        2 => pls.sort_by_key(|a| std::cmp::Reverse(a.track_count)),
                        _ => {}
                    }
                    if pls.is_empty() {
                        ui.label(txt_reg(
                            if q.is_empty() && !hub.playlists_mine_only {
                                loc(
                                    "No playlists found. Create one, refresh, or import from VK / Spotify.",
                                    "Плейлистов пока нет. Создай свой, нажми «Обновить» или импортируй из VK / Spotify.",
                                )
                            } else {
                                loc("No playlists match this filter", "По этому фильтру плейлисты не найдены")
                            },
                            13.0,
                            vis.text_secondary,
                        ));
                    } else {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(18.0, 22.0);
                            for pl in pls {
                                draw_borderless_playlist_tile(ui, &pl, hub, images, vis);
                            }
                        });
                    }
                }
                if let Some(ref corrupt_err) = hub.local_playlists_corrupt_error.clone() {
                    ui.add_space(12.0);
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(248, 113, 113, 28))
                        .stroke(Stroke::new(
                            1.0,
                            Color32::from_rgba_unmultiplied(248, 113, 113, 120),
                        ))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.label(txt_semi(
                                loc(
                                    "Corrupted local playlists storage detected (backup saved)",
                                    "Обнаружено повреждение локальных плейлистов (резервная копия сохранена)",
                                ),
                                13.0,
                                Color32::from_rgb(252, 165, 165),
                            ));
                            ui.label(txt_reg(corrupt_err, 11.5, vis.text_secondary));
                            ui.add_space(6.0);
                            if ui
                                .button(loc(
                                    "Reset corrupted local playlists list",
                                    "Сбросить повреждённый список (после бэкапа)",
                                ))
                                .clicked()
                            {
                                hub.reset_corrupt_local_playlists();
                            }
                        });
                }
                if !hub.local_playlists.is_empty() {
                    ui.add_space(18.0);
                    ui.label(txt_bold(
                        format!(
                            "{} ({})",
                            loc("Local Playlists (Offline)", "Локальные плейлисты (офлайн)"),
                            hub.local_playlists.len()
                        ),
                        16.0,
                        vis.text_primary,
                    ));
                    ui.add_space(8.0);
                    let local_pls = hub.local_playlists.clone();
                    for lp in local_pls {
                        Frame::new()
                            .fill(vis.surface_btn)
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(txt_semi(&lp.title, 13.5, vis.text_primary));
                                    ui.label(txt_reg(
                                        format!("· Локальный · {} треков", lp.tracks.len()),
                                        11.5,
                                        vis.text_secondary,
                                    ));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if pill_btn(
                                            ui,
                                            ("lp_del", lp.id),
                                            loc("Delete", "Удалить"),
                                            None,
                                            Vec2::new(78.0, 26.0),
                                            Color32::from_rgba_unmultiplied(220, 65, 75, 42),
                                            Color32::from_rgba_unmultiplied(220, 65, 75, 80),
                                            Color32::from_rgb(248, 130, 138),
                                            None,
                                            6.0,
                                        )
                                        .clicked()
                                        {
                                            hub.delete_local_playlist(lp.id);
                                        }
                                        if pill_btn(
                                            ui,
                                            ("lp_sync", lp.id),
                                            loc("Sync to SC", "В SoundCloud"),
                                            None,
                                            Vec2::new(104.0, 26.0),
                                            vis.surface_hover,
                                            vis.surface_hover,
                                            vis.text_primary,
                                            None,
                                            6.0,
                                        )
                                        .clicked()
                                        {
                                            hub.sync_local_playlist_to_soundcloud(lp.id);
                                        }
                                        if !lp.tracks.is_empty()
                                            && pill_btn(
                                                ui,
                                                ("lp_dl", lp.id),
                                                loc("Offline", "Скачать"),
                                                Some(Icon::Download),
                                                Vec2::new(92.0, 26.0),
                                                vis.surface_hover,
                                                vis.surface_hover,
                                                vis.text_primary,
                                                None,
                                                6.0,
                                            )
                                            .clicked()
                                        {
                                            hub.download_playlist_offline(
                                                audio,
                                                lp.tracks.clone(),
                                                &lp.title,
                                            );
                                        }
                                        if !lp.tracks.is_empty()
                                            && pill_btn(
                                                ui,
                                                ("lp_play", lp.id),
                                                loc("Play", "Слушать"),
                                                Some(Icon::Play),
                                                Vec2::new(92.0, 26.0),
                                                vis.wave_accent,
                                                vis.wave_accent,
                                                Color32::WHITE,
                                                None,
                                                6.0,
                                            )
                                            .clicked()
                                        {
                                            audio.play_queue(lp.tracks.clone(), 0);
                                        }
                                    });
                                });
                            });
                        ui.add_space(6.0);
                    }
                }
                ui.add_space(96.0);
            }
            LibraryTab::History => {
                ui.label(txt_bold(loc("Recently Played", "Недавно прослушанные"), 19.0, vis.text_primary));
                ui.add_space(14.0);
                if hub.loading_history && hub.history.is_empty() {
                    ui.spinner();
                } else {
                    let h = hub.history_arc();
                    let key = ui.scope_id().with("history_mix");
                    let mut mode = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or_default();
                    ui.horizontal_wrapped(|ui| {
                        for (n, name) in [loc("All", "Все"), loc("Liked", "Любимые"),
                            loc("Rediscover", "Не в лайках"), loc("Long mixes", "Миксы от 15 мин"),
                            loc("Artist mix", "По одному от артиста")].iter().enumerate() {
                            ui.selectable_value(&mut mode, n, *name);
                        }
                    });
                    ui.data_mut(|d| d.insert_temp(key,mode));
                    ui.add_space(10.0);
                    if mode == 0 {
                        draw_track_collection(ui, &h, hub, audio, snap, images, vis);
                    } else {
                        let mut artists = std::collections::HashSet::new();
                        let tracks: Vec<_> = h.iter().filter(|t| match mode {
                            1 => hub.liked_ids.contains(&t.id),
                            2 => !hub.liked_ids.contains(&t.id),
                            3 => t.duration >= 900_000,
                            _ => artists.insert(t.user.id),
                        }).cloned().collect();
                        if tracks.is_empty() { ui.label(loc("No matches", "Нет подходящих треков")); }
                        draw_track_collection(ui, &tracks, hub, audio, snap, images, vis);
                    }
                }
                ui.add_space(96.0);
            }
            LibraryTab::Offline => {
                let total_mb = hub.offline_total_bytes as f64 / (1024.0 * 1024.0);
                ui.horizontal(|ui| {
                    ui.label(txt_bold(
                        format!(
                            "{} ({} · {:.1} MB)",
                            loc("Saved Offline", "Скачано для оффлайна"),
                            hub.offline.len(),
                            total_mb
                        ),
                        19.0,
                        vis.text_primary,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if pill_btn(
                            ui,
                            "off_open_dir",
                            loc("Open Folder", "Открыть папку"),
                            Some(Icon::Folder),
                            Vec2::new(138.0, 30.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            6.0,
                        )
                        .clicked()
                            && let Err(error) =
                                crate::platform::open_directory(&hub.api.storage().paths().downloads_dir)
                        {
                            hub.push_toast(format!(
                                "{}: {error}",
                                loc("Could not open downloads", "Не удалось открыть папку загрузок")
                            ));
                        }
                    });
                });
                crate::views::queue_modals::render_download_status(ui, hub, audio, snap, vis.text_secondary);
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut hub.offline_filter)
                        .hint_text(loc("Find saved tracks", "Поиск по скачанному")));
                    ui.checkbox(&mut hub.offline_sort_by_size, loc("Largest first", "Сначала большие"));
                    if ui.button(loc("Check files", "Проверить файлы")).clicked() {
                        hub.verify_offline_files();
                    }
                });
                ui.add_space(14.0);
                if hub.offline.is_empty() {
                    ui.label(txt_reg(
                        loc("No saved tracks", "Нет сохранённых треков"),
                        13.0,
                        vis.text_secondary,
                    ));
                } else {
                    let (queue, sizes) = hub.offline_visible_tracks();
                    if queue.is_empty() {
                        ui.label(loc("No saved tracks match the search", "Скачанные треки не найдены"));
                    }
                    let mut remove_id = None;
                    draw_virtualized_clean_rows_with_sizes(
                        ui,
                        &queue,
                        Some(sizes.as_slice()),
                        hub,
                        audio,
                        snap,
                        images,
                        vis,
                        Some(&mut remove_id),
                    );
                    if let Some(tid) = remove_id {
                        hub.remove_offline_track(tid);
                    }
                }
                ui.add_space(96.0);
            }
            LibraryTab::Local => {
                ui.horizontal(|ui| {
                    ui.label(txt_bold(
                        format!("{} ({})", loc("Local PC Music", "Локальные треки с ПК"), hub.local_tracks.len()),
                        19.0,
                        vis.text_primary,
                    ));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !hub.local_tracks.is_empty()
                            && pill_btn(
                                ui,
                                "play_all_local",
                                loc("Play All", "Слушать всё"),
                                Some(Icon::Play),
                                Vec2::new(124.0, 30.0),
                                Color32::WHITE,
                                Color32::from_rgb(232, 232, 238),
                                contrast_fg(Color32::WHITE),
                                None,
                                15.0,
                            )
                            .clicked()
                        {
                            audio.play_queue(hub.local_tracks.clone(), 0);
                        }
                        if pill_btn(
                            ui,
                            "lib_add_local_dir",
                            loc("Add Folder...", "Добавить папку..."),
                            Some(Icon::Folder),
                            Vec2::new(146.0, 30.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_primary,
                            None,
                            15.0,
                        )
                        .clicked()
                            && let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                let p = dir.to_string_lossy().to_string();
                                if !hub.prefs.local_music_folders.contains(&p) {
                                    hub.prefs.local_music_folders.push(p);
                                    hub.save_prefs();
                                    hub.rescan_local_tracks();
                                }
                            }
                    });
                });
                ui.add_space(14.0);
                if hub.local_tracks.is_empty() {
                    ui.label(txt_reg(
                        loc(
                            "Click «Add Folder...» to include your local MP3 / FLAC / WAV / M4A files in Rustsound.",
                            "Нажми «Добавить папку...», чтобы подключить локальные MP3 / FLAC / WAV / M4A с компьютера и слушать их с DSP.",
                        ),
                        13.0,
                        vis.text_secondary,
                    ));
                } else {
                    let list = hub.local_tracks_arc();
                    draw_virtualized_clean_rows(ui, &list, hub, audio, snap, images, vis, None);
                }
                ui.add_space(96.0);
            }
        });
}

/// Поиск SoundCloud.
pub(super) fn render_search_page(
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
            ui.label(txt_bold("Поиск", 24.0, vis.text_primary));
            ui.add_space(12.0);
            let s_out = sc_search_box(
                ui,
                &mut hub.search_query,
                "Искать треки, артистов, плейлисты...",
                ui.available_width().min(540.0),
                vis.surface_btn,
                vis.text_primary,
                vis.text_secondary,
                if vis.is_classic { 4.0 } else { 10.0 },
            );
            if s_out.changed {
                hub.notify_search_edited();
                hub.search_anchor_rect = Some(s_out.rect);
            }
            if s_out.submitted {
                hub.run_search();
            }

            let history = hub.recent_searches.clone();
            if !history.is_empty() && hub.search_results.tracks.is_empty() {
                ui.add_space(12.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for q in history {
                        if pill_btn(
                            ui,
                            ("sh_q", &q),
                            &q,
                            None,
                            Vec2::new(40.0, 26.0),
                            vis.surface_btn,
                            vis.surface_hover,
                            vis.text_secondary,
                            None,
                            13.0,
                        )
                        .clicked()
                        {
                            hub.search_query = q;
                            hub.run_search();
                        }
                    }
                });
            }

            ui.add_space(18.0);
            if hub.loading_search {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(loc("Searching SoundCloud…", "Ищем в SoundCloud…"));
                });
            }

            let filter_id = ui.make_persistent_id("search_result_filters");
            let (mut category, mut playable_only) = ui.ctx().data_mut(|data| {
                data.get_temp::<(usize, bool)>(filter_id)
                    .unwrap_or_default()
            });
            ui.horizontal_wrapped(|ui| {
                for (idx, title) in [
                    loc("All", "Всё"),
                    loc("Tracks", "Треки"),
                    loc("Artists", "Исполнители"),
                    loc("Playlists", "Плейлисты"),
                ]
                .into_iter()
                .enumerate()
                {
                    ui.selectable_value(&mut category, idx, title);
                }
                if category <= 1 {
                    ui.checkbox(
                        &mut playable_only,
                        loc("Full tracks only", "Только полные треки"),
                    );
                }
            });
            ui.ctx()
                .data_mut(|data| data.insert_temp(filter_id, (category, playable_only)));
            ui.add_space(12.0);

            let artists = hub.search_results.artists.clone();
            if (category == 0 || category == 2) && !artists.is_empty() {
                ui.label(txt_bold("Артисты", 17.5, vis.text_primary));
                ui.add_space(10.0);
                ScrollArea::horizontal().id_salt("srch_art").show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 18.0;
                        for art in artists {
                            ui.vertical_centered(|ui| {
                                ui.set_width(116.0);
                                let r = draw_artwork(
                                    ui,
                                    images,
                                    art.avatar_hq().as_deref(),
                                    96.0,
                                    48.0,
                                    vis.accent,
                                    false,
                                );
                                ui.add_space(8.0);
                                let resp = ui.interact(
                                    r,
                                    ui.scope_id().with(("sa", art.id)),
                                    Sense::click(),
                                );
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                }
                                let short: String = art.display_name().chars().take(16).collect();
                                let lbl_click = ui
                                    .add(
                                        egui::Button::new(txt_semi(short, 12.5, vis.text_primary))
                                            .frame(false),
                                    )
                                    .clicked();
                                if resp.clicked() || lbl_click {
                                    hub.open_artist(art.id);
                                }
                                ui.label(txt_reg(
                                    format!("{} подп.", format_compact_num(art.followers_count)),
                                    11.0,
                                    vis.text_secondary,
                                ));
                            });
                        }
                    });
                });
                ui.add_space(22.0);
            }

            let pls = hub.search_results.playlists.clone();
            if (category == 0 || category == 3) && !pls.is_empty() {
                ui.label(txt_bold("Плейлисты и альбомы", 17.5, vis.text_primary));
                ui.add_space(10.0);
                draw_borderless_playlist_row(ui, 777, &pls, hub, images, vis);
                ui.add_space(22.0);
            }

            let library = Arc::clone(&hub.library_search_results);
            let has_library = category <= 1 && !library.is_empty();
            if has_library {
                ui.label(txt_bold(loc("On this device", "На этом устройстве"), 17.5, vis.text_primary));
                ui.add_space(10.0);
                draw_track_collection(ui, library.as_slice(), hub, audio, snap, images, vis);
                ui.add_space(18.0);
            }
            let mut tracks = hub.search_results.tracks.clone();
            if playable_only {
                tracks.retain(|track| !track.is_snip() && !track.is_geo_blocked());
            }
            if (category == 0 || category == 1) && !tracks.is_empty() {
                ui.label(txt_bold(
                    format!("Треки ({})", tracks.len()),
                    17.5,
                    vis.text_primary,
                ));
                ui.add_space(12.0);
                draw_track_collection(ui, &tracks, hub, audio, snap, images, vis);
            }
            let has_tracks = category <= 1 && !tracks.is_empty();
            let has_artists =
                (category == 0 || category == 2) && !hub.search_results.artists.is_empty();
            let has_playlists = (category == 0 || category == 3) && !pls.is_empty();
            if !has_library && !has_tracks && !has_artists && !has_playlists && !hub.search_results.query.is_empty()
            {
                ui.label(loc(
                    "No matches for these filters",
                    "По этим фильтрам ничего не найдено",
                ));
            }
            ui.add_space(28.0);
        });
}

