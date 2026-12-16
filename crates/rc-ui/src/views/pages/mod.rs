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
    pub accent: Color32,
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

/// Главная страница (Discover Tracks and Playlists — безрамочные квадратные плитки как на `soundcloud.com`!).
fn draw_my_wave_banner(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    snap: &PlaybackSnapshot,
    vis: &PageVisuals,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 142.0), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let painter = ui.painter();
    let rounding = CornerRadius::same(12);
    painter.rect_filled(rect, rounding, vis.card_bg);
    let live = !hub.prefs.performance_profile.is_lite();
    let time = if live { ui.input(|input| input.time) as f32 } else { 0.0 };
    let drawing_area = rect.shrink(18.0);
    if drawing_area.width() > 270.0 {
        let wave_width = (drawing_area.width() * 0.55).min(660.0);
        let count = (wave_width / 7.0) as usize;
        let step = wave_width / count.max(1) as f32;
        for i in 0..count {
            let progress = i as f32 / count as f32;
            let envelope = (std::f32::consts::PI * progress).sin().max(0.0).powf(0.7);
            let swing = 0.42 + 0.32 * (progress * 24.0 - time * 1.65).sin()
                + 0.15 * (progress * 41.0 + time * 1.1).cos();
            let energy = snap.spectrum[i * snap.spectrum.len() / count.max(1)].clamp(0.0, 1.0);
            let motion = if snap.state.is_active() && live && snap.spectrum.iter().any(|&v| v > 0.01) {
                0.18 + energy.sqrt() * 0.82
            } else { swing * 0.7 };
            let h = (9.0 + 96.0 * envelope * motion).min(drawing_area.height());
            let x = drawing_area.right() - wave_width + (i as f32 + 0.5) * step;
            let center_y = drawing_area.center().y + (progress * 12.0 - time).sin() * 11.0;
            painter.rect_filled(
                Rect::from_center_size(Pos2::new(x, center_y), Vec2::new(3.0, h)),
                2.0,
                vis.accent.gamma_multiply(0.10 + 0.49 * envelope),
            );
        }
        let is_focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
        if live && is_focused && snap.state.is_active() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
    }
    painter.rect_stroke(rect, rounding, Stroke::new(1.0, vis.card_stroke), egui::StrokeKind::Inside);

    let mut body = ui.new_child(egui::UiBuilder::new().max_rect(drawing_area));
    body.label(txt_bold(loc("My Wave", "Моя волна"), 23.0, vis.text_primary));
    body.label(txt_reg(loc("A continuous mix picked for you", "Непрерывная подборка для вас"),
        13.0, vis.text_secondary));
    body.add_space(9.0);
    body.horizontal(|ui| {
        let wave_playing = snap.personal_wave && snap.state.is_active();
        let response = ui.add_enabled_ui(!snap.wave_loading, |ui| {
            circle_play_btn(ui, "my_wave_play", wave_playing, 34.0, vis.accent, contrast_fg(vis.accent))
        }).inner.on_hover_text(if wave_playing {
            loc("Pause Wave", "Пауза волны")
        } else {
            loc("Play Wave", "Включить волну")
        });
        if response.clicked() {
            if snap.personal_wave {
                audio.toggle_play_pause();
            } else {
                audio.start_personal_wave(None);
            }
        }
        if snap.wave_loading { ui.spinner(); }
        if let Some(track) = snap.current_track.as_ref().filter(|track| !track.is_local()) {
            if snap.personal_wave {
                let disliked = icon_btn(ui, "wave_less", Icon::Close, Vec2::splat(33.0), 15.0,
                    vis.surface_btn, vis.surface_hover, vis.text_secondary, vis.text_primary, 8.0)
                    .on_hover_text(loc("Less like this", "Меньше такого"));
                if disliked.clicked() { audio.hide_wave_track(track.id); }
                let liked = hub.liked_ids.contains(&track.id);
                if icon_btn(ui, "wave_like", if liked { Icon::HeartFilled } else { Icon::Heart },
                    Vec2::splat(33.0), 15.0, vis.surface_btn, vis.surface_hover,
                    if liked { vis.accent } else { vis.text_secondary }, vis.text_primary, 8.0)
                    .on_hover_text(loc("Like", "Нравится")).clicked() {
                    hub.toggle_like(track);
                }
            } else {
                let from_track = ui.add_enabled_ui(!snap.wave_loading, |ui| {
                    icon_btn(ui, "wave_from_track", Icon::Sparkles, Vec2::splat(34.0), 16.0,
                        vis.surface_btn, vis.surface_hover, vis.text_primary, vis.text_primary, 9.0)
                }).inner.on_hover_text(loc("Start from this track", "Моя волна из текущего трека"));
                if from_track.clicked() { audio.start_personal_wave(Some(track.id)); }
            }
        }
    });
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

            draw_my_wave_banner(ui, hub, audio, snap, vis);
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

