use crate::app::RustsoundGpuiApp;
use crate::text_input::ActiveTextField;
use crate::theme::GpuiPalette;
use crate::views::{action_pill, artwork_box, format_compact_num, format_time_ms, section_card, text_box_display};
use gpui::{AnyElement, Context, div, prelude::*, px, uniform_list};
use rc_audio::PlaybackSnapshot;
use rc_core::Track;
use rc_ui_core::i18n::{loc, tr};
use rc_ui_core::prefs::{FeedDurationFilter, LibraryTab, NavPage, TrackSortMode};
use std::sync::Arc;

pub fn render_active_page(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    match app.hub.page {
        NavPage::Home => render_home(app, snap, pal, cx),
        NavPage::Feed => render_feed(app, snap, pal, cx),
        NavPage::Search => render_search(app, snap, pal, cx),
        NavPage::Library => render_library(app, snap, pal, cx),
        NavPage::TrackDetail => render_track_detail(app, snap, pal, cx),
        NavPage::Artist => render_artist(app, snap, pal, cx),
        NavPage::PlaylistDetail => render_playlist_detail(app, snap, pal, cx),
        NavPage::Reels => render_reels(app, snap, pal, cx),
        NavPage::Friends => render_friends(app, snap, pal, cx),
        NavPage::Stats => render_stats(app, pal),
        NavPage::Settings => crate::views::settings::render_settings(app, snap, pal, cx),
    }
}

fn render_virtualized_track_list(
    id: &'static str,
    tracks: Arc<Vec<Track>>,
    file_sizes: Option<Arc<Vec<u64>>>,
    allow_offline_delete: bool,
    snap: &PlaybackSnapshot,
    pal: GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let count = tracks.len();
    let cur_id = snap.current_track.as_ref().map(|t| t.id);
    let is_active = snap.state.is_active();
    let entity = cx.entity().clone();

    uniform_list(id, count, move |range, _window, cx| {
        let mut out = Vec::with_capacity(range.len());
        let liked_snap: std::collections::HashSet<u64> =
            entity.read(cx).hub.liked_ids.clone();
        for idx in range {
            let tr = &tracks[idx];
            let this_playing = cur_id == Some(tr.id);
            let liked = liked_snap.contains(&tr.id);
            let q_clone = Arc::clone(&tracks);
            let tr_like = tr.clone();
            let tr_pl = tr.clone();
            let tr_hero = tr.clone();
            let tid = tr.id;
            let size_label = file_sizes
                .as_ref()
                .and_then(|s| s.get(idx).copied())
                .map(|b| format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)));
            let e_play = entity.clone();
            let e_hero = entity.clone();
            let e_like = entity.clone();
            let e_pl = entity.clone();
            let e_del = entity.clone();
            let e_next = entity.clone();

            let mut right = div().flex().items_center().gap(px(6.0));
            if let Some(sz) = size_label {
                right = right.child(div().text_xs().text_color(pal.text_secondary).child(sz));
            }
            right = right
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.text_secondary)
                        .child(format_time_ms(tr.duration_ms())),
                )
                .child(
                    action_pill(("vl_next", idx), "Next", pal.surface, pal.text_secondary, &pal)
                        .on_click(move |_, _, cx| {
                            let t = q_clone[idx].clone();
                            e_next.update(cx, |this, cx| {
                                this.audio.enqueue_next(t);
                                this.hub.push_toast(loc("Queued next", "Будет играть следующим"));
                                cx.notify();
                            });
                        }),
                )
                .child(
                    action_pill(
                        ("vl_like", idx),
                        if liked { "♥" } else { "♡" },
                        pal.surface,
                        if liked { pal.sc_orange } else { pal.text_secondary },
                        &pal,
                    )
                    .on_click(move |_, _, cx| {
                        e_like.update(cx, |this, cx| {
                            this.hub.toggle_like(&tr_like);
                            cx.notify();
                        });
                    }),
                )
                .child(
                    action_pill(("vl_pl", idx), "+", pal.surface, pal.text_secondary, &pal)
                        .on_click(move |_, _, cx| {
                            e_pl.update(cx, |this, cx| {
                                this.hub.add_to_playlist_track = Some(tr_pl.clone());
                                cx.notify();
                            });
                        }),
                );

            if allow_offline_delete {
                right = right.child(
                    action_pill(("vl_del", idx), "✕", pal.surface, pal.err_red, &pal).on_click(
                        move |_, _, cx| {
                            e_del.update(cx, |this, cx| {
                                this.hub.remove_offline_track(tid);
                                cx.notify();
                            });
                        },
                    ),
                );
            }

            let q_play = Arc::clone(&tracks);
            out.push(
                div()
                    .id(("vrow", idx))
                    .h(px(48.0))
                    .w_full()
                    .px(px(10.0))
                    .mb(px(4.0))
                    .rounded(px(6.0))
                    .bg(if this_playing { pal.card_hover } else { pal.card })
                    .border_1()
                    .border_color(if this_playing { pal.sc_orange } else { pal.border })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .flex_1()
                            .overflow_hidden()
                            .child(
                                action_pill(
                                    ("vl_play", idx),
                                    if this_playing && is_active { "⏸" } else { "▶" },
                                    if this_playing { pal.sc_orange } else { pal.surface },
                                    if this_playing { pal.accent_fg } else { pal.text_primary },
                                    &pal,
                                )
                                .on_click(move |_, _, cx| {
                                    e_play.update(cx, |this, cx| {
                                        if this_playing {
                                            this.audio.toggle_play_pause();
                                        } else {
                                            this.audio.play_queue((*q_play).clone(), idx);
                                        }
                                        cx.notify();
                                    });
                                }),
                            )
                            .child(
                                div()
                                    .w(px(28.0))
                                    .text_xs()
                                    .text_color(pal.text_secondary)
                                    .child(format!("{}", idx + 1)),
                            )
                            .child(
                                div()
                                    .id(("vl_title", idx))
                                    .flex_1()
                                    .overflow_hidden()
                                    .cursor_pointer()
                                    .on_click(move |_, _, cx| {
                                        e_hero.update(cx, |this, cx| {
                                            this.hub.open_track_hero(tr_hero.clone());
                                            cx.notify();
                                        });
                                    })
                                    .child(
                                        div()
                                            .text_sm()
                                            .text_color(if this_playing {
                                                pal.sc_orange
                                            } else {
                                                pal.text_primary
                                            })
                                            .child(tr.title.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(pal.text_secondary)
                                            .child(tr.user.display_name().to_string()),
                                    ),
                            ),
                    )
                    .child(right),
            );
        }
        out
    })
    .size_full()
    .into_any_element()
}

fn render_home(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let mut body = div()
        .id("home_scroll")
        .size_full()
        .overflow_y_scroll()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(16.0));

    body = body.child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .child(div().text_xl().text_color(pal.text_primary).child(tr("nav.home")))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        action_pill("home_wave", loc("Personal Wave", "Моя Волна"), pal.sc_orange, pal.accent_fg, pal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let seed = this.audio.current_track().map(|t| t.id);
                                this.audio.start_personal_wave(seed);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_pill("home_refresh", loc("Refresh", "Обновить"), pal.surface, pal.text_primary, pal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hub.load_home();
                                cx.notify();
                            })),
                    ),
            ),
    );

    if let Some(ref err) = app.hub.home_error {
        body = body.child(div().text_xs().text_color(pal.err_red).child(err.clone()));
    }
    if app.hub.loading_home && app.hub.home_shelves.is_empty() {
        body = body.child(
            div()
                .text_sm()
                .text_color(pal.text_secondary)
                .child(loc("Loading SoundCloud Home…", "Загрузка главной SoundCloud…")),
        );
    }

    let shelves = app.hub.home_shelves.clone();
    for (s_idx, shelf) in shelves.into_iter().enumerate() {
        let mut sec = section_card(pal).child(
            div()
                .text_base()
                .text_color(pal.text_primary)
                .child(shelf.title.clone()),
        );
        if !shelf.playlists.is_empty() {
            let mut row = div().flex().flex_wrap().gap(px(10.0));
            for (p_idx, pl) in shelf.playlists.iter().take(8).enumerate() {
                let art = app
                    .images
                    .get_or_load(pl.best_artwork_url().as_deref().unwrap_or(""));
                let pl_open = pl.clone();
                row = row.child(
                    div()
                        .id(("home_pl", s_idx * 100 + p_idx))
                        .w(px(156.0))
                        .p(px(10.0))
                        .rounded(px(pal.card_rounding))
                        .bg(pal.surface)
                        .border_1()
                        .border_color(pal.border)
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hub.open_playlist_ref(&pl_open);
                            cx.notify();
                        }))
                        .child(artwork_box(art, 134.0, 6.0, pal))
                        .child(div().text_xs().text_color(pal.text_primary).child(pl.title.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(pal.text_secondary)
                                .child(format!("{} треков", pl.track_count)),
                        ),
                );
            }
            sec = sec.child(row);
        }
        if !shelf.tracks.is_empty() {
            let mut row = div().flex().flex_wrap().gap(px(10.0));
            let queue = shelf.tracks.clone();
            for (t_idx, trk) in shelf.tracks.iter().take(10).enumerate() {
                let art = app
                    .images
                    .get_or_load(trk.small_artwork_url().as_deref().unwrap_or(""));
                let q_play = queue.clone();
                let active = snap.current_track.as_ref().is_some_and(|c| c.id == trk.id);
                row = row.child(
                    div()
                        .id(("home_trk", s_idx * 100 + t_idx))
                        .w(px(156.0))
                        .p(px(10.0))
                        .rounded(px(pal.card_rounding))
                        .bg(if active { pal.card_hover } else { pal.surface })
                        .border_1()
                        .border_color(if active { pal.sc_orange } else { pal.border })
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.audio.play_queue(q_play.clone(), t_idx);
                            cx.notify();
                        }))
                        .child(artwork_box(art, 134.0, 6.0, pal))
                        .child(div().text_xs().text_color(pal.text_primary).child(trk.title.clone()))
                        .child(
                            div()
                                .text_xs()
                                .text_color(pal.text_secondary)
                                .child(trk.user.display_name().to_string()),
                        ),
                );
            }
            sec = sec.child(row);
        }
        body = body.child(sec);
    }

    body.into_any_element()
}

fn render_feed(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let hide_rep = app.hub.feed_hide_reposts;
    let dur_f = app.hub.feed_dur_filter;
    let tracks: Vec<Track> = app
        .hub
        .stream_items
        .iter()
        .filter(|i| !hide_rep || !i.is_repost)
        .filter(|i| match dur_f {
            FeedDurationFilter::All => true,
            FeedDurationFilter::TracksUnder10m => i.track.duration_ms() <= 600_000,
            FeedDurationFilter::MixesOver15m => i.track.duration_ms() >= 900_000,
        })
        .map(|i| i.track.clone())
        .collect();

    div()
        .size_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_xl().text_color(pal.text_primary).child(tr("nav.feed")))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(
                            action_pill(
                                "feed_repost_filter",
                                if hide_rep { "Без репостов: ВКЛ" } else { "Скрыть репосты" },
                                if hide_rep { pal.sc_orange } else { pal.surface },
                                if hide_rep { pal.accent_fg } else { pal.text_primary },
                                pal,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hub.feed_hide_reposts = !this.hub.feed_hide_reposts;
                                cx.notify();
                            })),
                        )
                        .child(
                            action_pill("feed_refresh", loc("Refresh", "Обновить"), pal.surface, pal.text_primary, pal)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.hub.load_stream();
                                    cx.notify();
                                })),
                        ),
                ),
        )
        .child(
            div()
                .flex_1()
                .child(render_virtualized_track_list(
                    "feed_vlist",
                    Arc::new(tracks),
                    None,
                    false,
                    snap,
                    *pal,
                    cx,
                )),
        )
        .into_any_element()
}

fn render_search(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let tracks = Arc::new(app.hub.search_results.tracks.clone());
    let users = app.hub.search_results.artists.clone();
    let playlists = app.hub.search_results.playlists.clone();
    let recent = app.hub.recent_searches.clone();

    let mut root = div()
        .size_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_xl().text_color(pal.text_primary).child(tr("nav.search")))
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.text_secondary)
                        .child(if app.hub.loading_search {
                            loc("Searching…", "Поиск…").to_string()
                        } else {
                            format!(
                                "{} tracks · {} artists · {} playlists",
                                tracks.len(),
                                users.len(),
                                playlists.len()
                            )
                        }),
                ),
        );

    if !recent.is_empty() && tracks.is_empty() {
        let mut rrow = div().flex().flex_wrap().gap(px(6.0));
        for (i, q) in recent.into_iter().enumerate() {
            let q_click = q.clone();
            rrow = rrow.child(
                action_pill(("recent_q", i), q, pal.surface, pal.text_secondary, pal)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hub.search_query = q_click.clone();
                        this.hub.submit_search();
                        cx.notify();
                    })),
            );
        }
        root = root.child(rrow);
    }

    if !users.is_empty() {
        let mut arow = div().flex().flex_wrap().gap(px(8.0));
        for (i, u) in users.iter().take(6).enumerate() {
            let uid = u.id;
            arow = arow.child(
                action_pill(
                    ("sr_artist", i),
                    format!("👤 {}", u.display_name()),
                    pal.surface,
                    pal.text_primary,
                    pal,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.open_artist(uid);
                    cx.notify();
                })),
            );
        }
        root = root.child(arow);
    }

    if !playlists.is_empty() {
        let mut prow = div().flex().flex_wrap().gap(px(8.0));
        for (i, pl) in playlists.iter().take(6).enumerate() {
            let pl_c = pl.clone();
            prow = prow.child(
                action_pill(
                    ("sr_pl", i),
                    format!("💿 {}", pl.title),
                    pal.surface,
                    pal.text_primary,
                    pal,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.open_playlist_ref(&pl_c);
                    cx.notify();
                })),
            );
        }
        root = root.child(prow);
    }

    root = root.child(div().flex_1().child(render_virtualized_track_list(
        "search_vlist",
        tracks,
        None,
        false,
        snap,
        *pal,
        cx,
    )));
    root.into_any_element()
}

fn render_library(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let tab = app.hub.library_tab;
    let mut tabs_row = div().flex().gap(px(6.0));
    for t in [
        LibraryTab::Likes,
        LibraryTab::Playlists,
        LibraryTab::History,
        LibraryTab::Offline,
        LibraryTab::Local,
    ] {
        let active = tab == t;
        tabs_row = tabs_row.child(
            action_pill(
                ("lib_tab", t as usize),
                t.title(),
                if active { pal.sc_orange } else { pal.surface },
                if active { pal.accent_fg } else { pal.text_primary },
                pal,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.hub.library_tab = t;
                cx.notify();
            })),
        );
    }

    let mut root = div()
        .size_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().text_xl().text_color(pal.text_primary).child(tr("nav.library")))
                .child(tabs_row),
        );

    match tab {
        LibraryTab::Likes => {
            let filter_focused = app.active_field == ActiveTextField::LikesFilter;
            let likes_arc = app.hub.filtered_likes_arc();
            let cur_sort = app.hub.likes_sort;
            let mut sort_row = div().flex().items_center().gap(px(6.0)).child(
                text_box_display(
                    "likes_filter_input",
                    &app.hub.likes_filter_query,
                    loc("Filter likes…", "Фильтр лайков…"),
                    filter_focused,
                    false,
                    pal,
                )
                .w(px(240.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.active_field = ActiveTextField::LikesFilter;
                    cx.notify();
                })),
            );
            for (s, lbl) in [
                (TrackSortMode::Newest, "Новые"),
                (TrackSortMode::Oldest, "Старые"),
                (TrackSortMode::Title, "А-Я"),
                (TrackSortMode::Duration, "Длительность"),
            ] {
                sort_row = sort_row.child(
                    action_pill(
                        ("lk_sort", s as usize),
                        lbl,
                        if cur_sort == s { pal.sc_orange } else { pal.surface },
                        if cur_sort == s { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hub.likes_sort = s;
                        cx.notify();
                    })),
                );
            }
            root = root.child(sort_row).child(div().flex_1().child(
                render_virtualized_track_list("likes_vlist", likes_arc, None, false, snap, *pal, cx),
            ));
        }
        LibraryTab::Playlists => {
            let focused = app.active_field == ActiveTextField::NewPlaylistTitle;
            let mut body = div()
                .id("pl_scroll")
                .flex_1()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(12.0));

            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        text_box_display(
                            "lib_new_pl_title",
                            &app.hub.new_playlist_title,
                            loc("New playlist title…", "Название нового плейлиста…"),
                            focused,
                            false,
                            pal,
                        )
                        .w(px(260.0))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_field = ActiveTextField::NewPlaylistTitle;
                            cx.notify();
                        })),
                    )
                    .child(
                        action_pill("lib_create_pl", loc("Create", "Создать"), pal.sc_orange, pal.accent_fg, pal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let title = this.hub.new_playlist_title.clone();
                                this.hub.create_playlist_with_tracks(title, vec![], this.hub.new_playlist_public);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_pill("lib_create_local_pl", loc("Local", "Локальный"), pal.surface, pal.text_primary, pal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let title = this.hub.new_playlist_title.clone();
                                this.hub.create_local_playlist(title, vec![]);
                                cx.notify();
                            })),
                    )
                    .child(
                        action_pill("lib_refresh_pls", loc("Refresh", "Обновить"), pal.surface, pal.text_primary, pal)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.hub.load_playlists();
                                cx.notify();
                            })),
                    ),
            );

            if let Some(ref err) = app.hub.local_playlists_corrupt_error {
                body = body.child(
                    section_card(pal)
                        .child(
                            div()
                                .text_xs()
                                .text_color(pal.err_red)
                                .child(format!("Локальные плейлисты повреждены (бэкап сохранён): {err}")),
                        )
                        .child(
                            action_pill("reset_corrupt_lp", "Сбросить повреждённый список", pal.err_red, pal.accent_fg, pal)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.hub.reset_corrupt_local_playlists();
                                    cx.notify();
                                })),
                        ),
                );
            }

            let pls = app.hub.playlists.clone();
            let mut grid = div().flex().flex_wrap().gap(px(10.0));
            for (i, pl) in pls.into_iter().enumerate() {
                let pl_open = pl.clone();
                let art = app.images.get_or_load(pl.best_artwork_url().as_deref().unwrap_or(""));
                grid = grid.child(
                    div()
                        .id(("lib_pl_card", i))
                        .w(px(164.0))
                        .p(px(10.0))
                        .rounded(px(pal.card_rounding))
                        .bg(pal.card)
                        .border_1()
                        .border_color(pal.border)
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hub.open_playlist_ref(&pl_open);
                            cx.notify();
                        }))
                        .child(artwork_box(art, 142.0, 6.0, pal))
                        .child(div().text_xs().text_color(pal.text_primary).child(pl.title))
                        .child(div().text_xs().text_color(pal.text_secondary).child(format!("{} треков", pl.track_count))),
                );
            }
            body = body.child(grid);

            let local_pls = app.hub.local_playlists.clone();
            if !local_pls.is_empty() {
                body = body.child(div().text_sm().text_color(pal.text_primary).child("Локальные плейлисты (офлайн)"));
                for (i, lp) in local_pls.into_iter().enumerate() {
                    let tracks = lp.tracks.clone();
                    let lpid = lp.id;
                    body = body.child(
                        div()
                            .p(px(10.0))
                            .rounded(px(8.0))
                            .bg(pal.card)
                            .border_1()
                            .border_color(pal.border)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_sm().text_color(pal.text_primary).child(format!("{} ({} треков)", lp.title, tracks.len())))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.0))
                                    .child(action_pill(("lp_play", i), "▶", pal.sc_orange, pal.accent_fg, pal).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.audio.play_queue(tracks.clone(), 0);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(action_pill(("lp_del", i), "✕", pal.surface, pal.err_red, pal).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.hub.delete_local_playlist(lpid);
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    );
                }
            }
            root = root.child(body);
        }
        LibraryTab::History => {
            let h = app.hub.history_arc();
            root = root.child(div().flex_1().child(render_virtualized_track_list(
                "history_vlist",
                h,
                None,
                false,
                snap,
                *pal,
                cx,
            )));
        }
        LibraryTab::Offline => {
            let total_mb = app.hub.offline.iter().map(|e| e.file_size_bytes).sum::<u64>() as f64 / (1024.0 * 1024.0);
            let sizes = Arc::new(app.hub.offline.iter().map(|e| e.file_size_bytes).collect::<Vec<_>>());
            let q = app.hub.offline_queue_arc();
            root = root
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.text_secondary)
                        .child(format!("Оффлайн треков: {} · Занято {:.1} MB", q.len(), total_mb)),
                )
                .child(div().flex_1().child(render_virtualized_track_list(
                    "offline_vlist",
                    q,
                    Some(sizes),
                    true,
                    snap,
                    *pal,
                    cx,
                )));
        }
        LibraryTab::Local => {
            let list = app.hub.local_tracks_arc();
            root = root
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            action_pill("local_add_dir", loc("Add Music Folder…", "Добавить папку с музыкой…"), pal.sc_orange, pal.accent_fg, pal)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                        let p = dir.to_string_lossy().to_string();
                                        if !this.hub.prefs.local_music_folders.contains(&p) {
                                            this.hub.prefs.local_music_folders.push(p);
                                            this.hub.save_prefs();
                                            this.hub.rescan_local_tracks();
                                        }
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(
                            action_pill("local_rescan", loc("Rescan", "Пересканировать"), pal.surface, pal.text_primary, pal)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.hub.rescan_local_tracks();
                                    cx.notify();
                                })),
                        ),
                )
                .child(div().flex_1().child(render_virtualized_track_list(
                    "local_vlist",
                    list,
                    None,
                    false,
                    snap,
                    *pal,
                    cx,
                )));
        }
    }
    root.into_any_element()
}

fn render_track_detail(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let Some(track_arc) = app.hub.current_track_detail.clone() else {
        return div()
            .p(px(24.0))
            .text_sm()
            .text_color(pal.text_secondary)
            .child(loc("Select a track to view details.", "Выбери трек для просмотра."))
            .into_any_element();
    };
    let tr = (*track_arc).clone();
    let art = app.images.get_or_load(tr.best_artwork_url().as_deref().unwrap_or(""));
    let comments = app.hub.comments.get(&tr.id).cloned().unwrap_or_default();
    let comment_focused = app.active_field == ActiveTextField::CommentDraft;
    let tid = tr.id;
    let tr_play = tr.clone();
    let tr_radio = tr.clone();
    let tr_like = tr.clone();
    let tr_pl = tr.clone();
    let tr_dl = tr.clone();
    let pos_ms = (snap.position_secs * 1000.0) as u64;

    let mut body = div()
        .id("td_scroll")
        .size_full()
        .overflow_y_scroll()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            section_card(pal).child(
                div()
                    .flex()
                    .gap(px(16.0))
                    .child(artwork_box(art, 148.0, 10.0, pal))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(div().text_xl().text_color(pal.text_primary).child(tr.title.clone()))
                            .child(div().text_sm().text_color(pal.text_secondary).child(tr.user.display_name().to_string()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(pal.text_secondary)
                                    .child(format!(
                                        "▶ {}  ·  ♥ {}  ·  {}",
                                        format_compact_num(tr.playback_count.unwrap_or(0)),
                                        format_compact_num(tr.likes_count.unwrap_or(0)),
                                        format_time_ms(tr.duration_ms())
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .child(action_pill("td_play", "▶ Слушать", pal.sc_orange, pal.accent_fg, pal).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.audio.play_single(tr_play.clone());
                                            cx.notify();
                                        }),
                                    ))
                                    .child(action_pill("td_radio", "📡 Радио", pal.surface, pal.text_primary, pal).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            let a = this.audio.clone();
                                            this.hub.start_track_radio(tr_radio.clone(), a);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(action_pill("td_like", "♥ Лайк", pal.surface, pal.text_primary, pal).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.hub.toggle_like(&tr_like);
                                            cx.notify();
                                        }),
                                    ))
                                    .child(action_pill("td_pl", "+ Плейлист", pal.surface, pal.text_primary, pal).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.hub.add_to_playlist_track = Some(tr_pl.clone());
                                            cx.notify();
                                        }),
                                    ))
                                    .child(action_pill("td_dl", "⬇ Оффлайн", pal.surface, pal.text_primary, pal).on_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.audio.download_offline(tr_dl.clone(), None, |_| {});
                                            this.hub.push_toast("Скачивание в оффлайн запущено");
                                            cx.notify();
                                        }),
                                    )),
                            ),
                    ),
            ),
        );

    let mut c_sec = section_card(pal)
        .child(div().text_base().text_color(pal.text_primary).child(format!("Комментарии ({})", comments.len())))
        .child(
            div()
                .flex()
                .gap(px(8.0))
                .child(
                    text_box_display(
                        "td_comment_box",
                        &app.hub.comment_draft,
                        loc("Write a timed comment…", "Напиши комментарий…"),
                        comment_focused,
                        false,
                        pal,
                    )
                    .flex_1()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveTextField::CommentDraft;
                        cx.notify();
                    })),
                )
                .child(
                    action_pill("td_post_c", loc("Send", "Отправить"), pal.sc_orange, pal.accent_fg, pal)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let body = std::mem::take(&mut this.hub.comment_draft);
                            this.hub.post_comment(tid, body, pos_ms);
                            cx.notify();
                        })),
                ),
        );
    for c in comments.iter().take(40) {
        c_sec = c_sec.child(
            div()
                .p(px(8.0))
                .rounded(px(6.0))
                .bg(pal.surface)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.sc_orange)
                        .child(format!("{} · {}", c.user_name, format_time_ms(c.timestamp_ms))),
                )
                .child(div().text_xs().text_color(pal.text_primary).child(c.body.clone())),
        );
    }
    body = body.child(c_sec);
    body.into_any_element()
}

fn render_artist(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    if app.hub.loading_artist && app.hub.current_artist.is_none() {
        return div().p(px(24.0)).text_sm().text_color(pal.text_secondary).child("Загрузка профиля артиста…").into_any_element();
    }
    let Some(artist) = app.hub.current_artist.clone() else {
        return div().p(px(24.0)).text_sm().text_color(pal.text_secondary).child("Профиль не выбран").into_any_element();
    };
    let mut combined = artist.top_tracks.clone();
    let seen: std::collections::HashSet<u64> = combined.iter().map(|t| t.id).collect();
    for tr in &artist.recent_tracks {
        if !seen.contains(&tr.id) {
            combined.push(tr.clone());
        }
    }
    let tracks = Arc::new(combined);
    div()
        .size_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            section_card(pal)
                .child(div().text_xl().text_color(pal.text_primary).child(artist.profile.display_name().to_string()))
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.text_secondary)
                        .child(format!(
                            "Подписчиков: {} · Треков: {}",
                            format_compact_num(artist.profile.followers_count),
                            tracks.len()
                        )),
                ),
        )
        .child(div().flex_1().child(render_virtualized_track_list(
            "artist_vlist",
            tracks,
            None,
            false,
            snap,
            *pal,
            cx,
        )))
        .into_any_element()
}

fn render_playlist_detail(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    if app.hub.loading_playlist_detail && app.hub.current_playlist.is_none() {
        return div().p(px(24.0)).text_sm().text_color(pal.text_secondary).child("Загрузка плейлиста…").into_any_element();
    }
    let Some(pl) = app.hub.current_playlist.clone() else {
        return div().p(px(24.0)).text_sm().text_color(pal.text_secondary).child("Плейлист не выбран").into_any_element();
    };
    let q_norm = app.hub.playlist_filter_query.trim().to_ascii_lowercase();
    let filtered: Vec<Track> = if q_norm.is_empty() {
        pl.tracks.clone()
    } else {
        pl.tracks
            .iter()
            .filter(|t| {
                t.title.to_ascii_lowercase().contains(&q_norm)
                    || t.user.display_name().to_ascii_lowercase().contains(&q_norm)
            })
            .cloned()
            .collect()
    };
    let tracks_arc = Arc::new(filtered);
    let play_all = Arc::clone(&tracks_arc);
    let pl_id = pl.id;
    let is_mine = app.hub.api.current_profile().is_some_and(|u| u.id == pl.user.id);
    let focused = app.active_field == ActiveTextField::PlaylistFilter;

    let mut header_btns = div().flex().gap(px(8.0)).child(
        action_pill("pld_play_all", "▶ Слушать всё", pal.sc_orange, pal.accent_fg, pal)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.audio.play_queue((*play_all).clone(), 0);
                cx.notify();
            })),
    );
    if is_mine {
        header_btns = header_btns.child(
            action_pill("pld_del", "Удалить плейлист", pal.surface, pal.err_red, pal)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.delete_playlist_by_id(pl_id);
                    cx.notify();
                })),
        );
    }

    div()
        .size_full()
        .p(px(20.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(
            section_card(pal)
                .child(div().text_xl().text_color(pal.text_primary).child(pl.title.clone()))
                .child(div().text_xs().text_color(pal.text_secondary).child(format!("{} · {} треков", pl.user.display_name(), pl.tracks.len())))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(header_btns)
                        .child(
                            text_box_display(
                                "pld_filter",
                                &app.hub.playlist_filter_query,
                                loc("Filter playlist…", "Фильтр плейлиста…"),
                                focused,
                                false,
                                pal,
                            )
                            .w(px(220.0))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_field = ActiveTextField::PlaylistFilter;
                                cx.notify();
                            })),
                        ),
                ),
        )
        .child(div().flex_1().child(render_virtualized_track_list(
            "pld_vlist",
            tracks_arc,
            None,
            false,
            snap,
            *pal,
            cx,
        )))
        .into_any_element()
}

fn render_reels(
    app: &mut RustsoundGpuiApp,
    _snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let cur = app.hub.reels_tracks.get(app.hub.reels_index).cloned();
    let mut box_el = section_card(pal).w(px(460.0)).items_center();
    if let Some(tr) = cur {
        let art = app.images.get_or_load(tr.best_artwork_url().as_deref().unwrap_or(""));
        let tr_play = tr.clone();
        let tr_like = tr.clone();
        let tr_rad = tr.clone();
        box_el = box_el
            .child(artwork_box(art, 240.0, 14.0, pal))
            .child(div().text_lg().text_color(pal.text_primary).child(tr.title.clone()))
            .child(div().text_sm().text_color(pal.text_secondary).child(tr.user.display_name().to_string()))
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(action_pill("reel_prev", "← Пред.", pal.surface, pal.text_primary, pal).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.hub.reels_index = this.hub.reels_index.saturating_sub(1);
                            cx.notify();
                        }),
                    ))
                    .child(action_pill("reel_play", "▶ Играть", pal.sc_orange, pal.accent_fg, pal).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.audio.play_single(tr_play.clone());
                            cx.notify();
                        }),
                    ))
                    .child(action_pill("reel_like", "♥", pal.surface, pal.sc_orange, pal).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.hub.toggle_like(&tr_like);
                            cx.notify();
                        }),
                    ))
                    .child(action_pill("reel_radio", "📡", pal.surface, pal.text_primary, pal).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let a = this.audio.clone();
                            this.hub.start_track_radio(tr_rad.clone(), a);
                            cx.notify();
                        }),
                    ))
                    .child(action_pill("reel_next", "След. →", pal.surface, pal.text_primary, pal).on_click(
                        cx.listener(|this, _, _, cx| {
                            if this.hub.reels_index + 1 < this.hub.reels_tracks.len() {
                                this.hub.reels_index += 1;
                            } else {
                                this.hub.load_reels(true);
                            }
                            cx.notify();
                        }),
                    )),
            );
    } else {
        box_el = box_el
            .child(div().text_sm().text_color(pal.text_secondary).child("Загрузка музыкальных рекомендаций…"))
            .child(action_pill("reel_load", "Загрузить Reels", pal.sc_orange, pal.accent_fg, pal).on_click(
                cx.listener(|this, _, _, cx| {
                    this.hub.load_reels(false);
                    cx.notify();
                }),
            ));
    }

    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(box_el)
        .into_any_element()
}

fn render_friends(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let followings = app.hub.social.followings.clone();
    let activity = Arc::new(app.hub.friend_activity.clone());
    let mut left_list = div()
        .id("friends_list")
        .w(px(260.0))
        .h_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(6.0));
    for (i, u) in followings.into_iter().enumerate() {
        let selected = app.hub.selected_friend.as_ref().is_some_and(|s| s.id == u.id);
        let u_click = u.clone();
        left_list = left_list.child(
            div()
                .id(("fr_user", i))
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(if selected { pal.card_hover } else { pal.card })
                .border_1()
                .border_color(if selected { pal.sc_orange } else { pal.border })
                .cursor_pointer()
                .text_sm()
                .text_color(pal.text_primary)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.load_friend_activity(u_click.clone());
                    cx.notify();
                }))
                .child(u.display_name().to_string()),
        );
    }

    div()
        .size_full()
        .p(px(20.0))
        .flex()
        .gap(px(16.0))
        .child(left_list)
        .child(
            div()
                .flex_1()
                .h_full()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .text_base()
                        .text_color(pal.text_primary)
                        .child(
                            app.hub
                                .selected_friend
                                .as_ref()
                                .map(|f| format!("Активность: {}", f.display_name()))
                                .unwrap_or_else(|| "Выбери подписку слева".into()),
                        ),
                )
                .child(div().flex_1().child(render_virtualized_track_list(
                    "friend_act_vlist",
                    activity,
                    None,
                    false,
                    snap,
                    *pal,
                    cx,
                ))),
        )
        .into_any_element()
}

fn render_stats(app: &RustsoundGpuiApp, pal: &GpuiPalette) -> AnyElement {
    let history = app.hub.api.storage().list_play_history();
    let total_plays = history.len() as u64;
    let unique_tracks: std::collections::HashSet<u64> = history.iter().map(|r| r.track_id).collect();
    let total_hours = history.iter().map(|r| r.listened_ms).sum::<u64>() as f64 / 3_600_000.0;

    let mut artist_counts: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for r in &history {
        *artist_counts.entry(r.artist.clone()).or_default() += 1;
    }
    let mut top_artists: Vec<(String, u64)> = artist_counts.into_iter().collect();
    top_artists.sort_by_key(|(_, c)| std::cmp::Reverse(*c));

    let mut card = section_card(pal)
        .child(div().text_xl().text_color(pal.text_primary).child(tr("nav.stats")))
        .child(
            div()
                .text_sm()
                .text_color(pal.text_secondary)
                .child(format!(
                    "Всего прослушиваний: {total_plays}  ·  Уникальных треков: {}  ·  Время: {:.1} ч",
                    unique_tracks.len(),
                    total_hours
                )),
        );

    for (i, (artist, cnt)) in top_artists.into_iter().take(12).enumerate() {
        card = card.child(
            div()
                .p(px(8.0))
                .rounded(px(6.0))
                .bg(pal.surface)
                .flex()
                .justify_between()
                .child(div().text_sm().text_color(pal.text_primary).child(format!("{}. {artist}", i + 1)))
                .child(div().text_xs().text_color(pal.sc_orange).child(format!("{cnt}×"))),
        );
    }

    div()
        .id("stats_scroll")
        .size_full()
        .overflow_y_scroll()
        .p(px(20.0))
        .child(card)
        .into_any_element()
}
