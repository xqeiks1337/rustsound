use crate::app::RustsoundGpuiApp;
use crate::text_input::ActiveTextField;
use crate::theme::GpuiPalette;
use crate::views::{action_pill, artwork_box, format_time_secs, text_box_display};
use gpui::{AnyElement, Context, MouseButton, div, prelude::*, px};
use rc_audio::{PlayState, PlaybackSnapshot, PlaybackStage, RepeatMode};
use rc_ui_core::i18n::{loc, tr};
use rc_ui_core::prefs::NavPage;
use rc_ui_core::theme::UiMode;

pub fn render_topbar(
    app: &mut RustsoundGpuiApp,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let can_back = app.hub.can_go_back();
    let can_fwd = app.hub.can_go_forward();
    let search_focused = app.active_field == ActiveTextField::Search;
    let is_glass = app.theme.mode == UiMode::CustomGlassStudio;

    div()
        .h(px(44.0))
        .w_full()
        .px(px(12.0))
        .bg(pal.topbar_bg)
        .border_b_1()
        .border_color(pal.border)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .on_mouse_down(MouseButton::Left, |_, window, _| {
            window.start_window_move();
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_sm()
                        .text_color(pal.sc_orange)
                        .child("Rustsound"),
                )
                .child(
                    action_pill(
                        "tb_back",
                        "←",
                        pal.surface,
                        if can_back { pal.text_primary } else { pal.text_secondary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.go_back();
                        cx.notify();
                    })),
                )
                .child(
                    action_pill(
                        "tb_fwd",
                        "→",
                        pal.surface,
                        if can_fwd { pal.text_primary } else { pal.text_secondary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.go_forward();
                        cx.notify();
                    })),
                ),
        )
        .child(
            div()
                .w(px(340.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    text_box_display(
                        "topbar_search",
                        &app.hub.search_query,
                        loc("Search tracks, artists or SoundCloud URL…", "Поиск треков, артистов или ссылка SoundCloud…"),
                        search_focused,
                        false,
                        pal,
                    )
                    .flex_1()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.active_field = ActiveTextField::Search;
                        cx.notify();
                    })),
                )
                .child(
                    action_pill("tb_go_search", "🔍", pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.hub.submit_search();
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    action_pill("tb_cmd_k", "Ctrl+K", pal.surface, pal.text_secondary, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.command_palette_open = !this.command_palette_open;
                            if this.command_palette_open {
                                this.active_field = ActiveTextField::CommandPalette;
                            }
                            cx.notify();
                        })),
                )
                .child(
                    action_pill(
                        "tb_studio",
                        if is_glass { "Glass Studio" } else { "Classic" },
                        if is_glass { pal.sc_orange } else { pal.surface },
                        if is_glass { pal.accent_fg } else { pal.text_primary },
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.studio_drawer_open = !this.studio_drawer_open;
                        cx.notify();
                    })),
                )
                .child(
                    action_pill("tb_zen", "Zen", pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_zen_mode(!this.zen_mode, window);
                            cx.notify();
                        })),
                )
                .child(
                    action_pill("tb_mini", "Mini", pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mini_mode = !this.mini_mode;
                            cx.notify();
                        })),
                )
                .child(
                    action_pill("win_min", "—", pal.surface, pal.text_primary, pal)
                        .on_click(|_, window, _| window.minimize_window()),
                )
                .child(
                    action_pill("win_max", "□", pal.surface, pal.text_primary, pal)
                        .on_click(|_, window, _| window.zoom_window()),
                )
                .child(
                    action_pill("win_close", "✕", pal.surface, pal.err_red, pal)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.handle_close_request(window, cx);
                        })),
                ),
        )
        .into_any_element()
}

pub fn render_sidebar(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let cur_page = app.hub.page;
    let nav_items = [
        (NavPage::Home, "⌂", tr("nav.home")),
        (NavPage::Feed, "◉", tr("nav.feed")),
        (NavPage::Reels, "⚡", tr("nav.reels")),
        (NavPage::Friends, "☺", tr("nav.friends")),
        (NavPage::Library, "♫", tr("nav.library")),
        (NavPage::Search, "⌕", tr("nav.search")),
        (NavPage::Stats, "▤", tr("nav.stats")),
        (NavPage::Settings, "⚙", tr("nav.settings")),
    ];

    let mut sb = div()
        .w(px(210.0))
        .h_full()
        .flex_shrink_0()
        .p(px(12.0))
        .bg(pal.sidebar_bg)
        .border_r_1()
        .border_color(pal.border)
        .flex()
        .flex_col()
        .justify_between();

    let mut top = div().flex().flex_col().gap(px(4.0));
    for (page, icon, label) in nav_items {
        let active = cur_page == page;
        top = top.child(
            div()
                .id(("sb_nav", page as usize))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(pal.btn_rounding))
                .bg(if active { pal.card_hover } else { pal.sidebar_bg })
                .text_sm()
                .text_color(if active { pal.text_primary } else { pal.text_secondary })
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.0))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.images.cancel_stale_fetches();
                    this.hub.navigate_to(page);
                    cx.notify();
                }))
                .child(icon)
                .child(label),
        );
    }

    top = top.child(
        div()
            .mt(px(10.0))
            .child(
                action_pill(
                    "sb_wave",
                    if snap.personal_wave {
                        loc("Personal Wave · ON", "Моя Волна · ВКЛ")
                    } else {
                        loc("Start Personal Wave", "Запустить Мою Волну")
                    },
                    if snap.personal_wave { pal.sc_orange } else { pal.surface },
                    if snap.personal_wave { pal.accent_fg } else { pal.text_primary },
                    pal,
                )
                .w_full()
                .on_click(cx.listener(|this, _, _, cx| {
                    let seed = this.audio.current_track().map(|t| t.id);
                    this.audio.start_personal_wave(seed);
                    cx.notify();
                })),
            ),
    );

    let bottom = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            action_pill(
                "sb_queue_btn",
                format!(
                    "{} ({})",
                    loc("Queue", "Очередь"),
                    snap.queue.len()
                ),
                if app.queue_open { pal.card_hover } else { pal.surface },
                pal.text_primary,
                pal,
            )
            .w_full()
            .on_click(cx.listener(|this, _, _, cx| {
                this.queue_open = !this.queue_open;
                cx.notify();
            })),
        )
        .child(
            action_pill(
                "sb_perf_hud",
                if app.hub.prefs.perf_hud_open {
                    "Perf HUD: ON"
                } else {
                    "Perf HUD (Ctrl+Shift+P)"
                },
                pal.surface,
                pal.text_secondary,
                pal,
            )
            .w_full()
            .on_click(cx.listener(|this, _, _, cx| {
                this.hub.prefs.perf_hud_open = !this.hub.prefs.perf_hud_open;
                this.hub.save_prefs();
                cx.notify();
            })),
        );

    sb = sb.child(top).child(bottom);
    sb.into_any_element()
}

pub fn render_bottom_player(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let cur = snap.current_track.clone();
    let art = app
        .images
        .get_or_load_current_track(cur.as_ref().and_then(|t| t.small_artwork_url()).as_deref());
    let playing = snap.state.is_active();
    let prog = if snap.duration_secs > 0.1 {
        (snap.position_secs / snap.duration_secs).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    // Left: current track cover + title + artist + like
    let mut left = div().w(px(260.0)).flex().items_center().gap(px(10.0)).overflow_hidden();
    left = left.child(artwork_box(art, 42.0, 6.0, pal));
    if let Some(ref tr) = cur {
        let tr_open = tr.clone();
        let artist_id = tr.user.id;
        let liked = app.hub.liked_ids.contains(&tr.id);
        let pending = app.hub.is_like_pending(tr.id);
        let tr_like = tr.clone();
        let tr_pl = tr.clone();
        left = left
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("pl_open_track")
                            .text_xs()
                            .text_color(pal.text_primary)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hub.open_track_hero(tr_open.clone());
                                cx.notify();
                            }))
                            .child(tr.title.clone()),
                    )
                    .child(
                        div()
                            .id("pl_open_artist")
                            .text_xs()
                            .text_color(pal.text_secondary)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.hub.open_artist(artist_id);
                                cx.notify();
                            }))
                            .child(tr.user.display_name().to_string()),
                    ),
            )
            .child(
                action_pill(
                    "pl_like_btn",
                    if pending {
                        "…"
                    } else if liked {
                        "♥"
                    } else {
                        "♡"
                    },
                    pal.surface,
                    if liked { pal.sc_orange } else { pal.text_secondary },
                    pal,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.toggle_like(&tr_like);
                    cx.notify();
                })),
            )
            .child(
                action_pill("pl_add_pl", "+", pal.surface, pal.text_secondary, pal)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.hub.add_to_playlist_track = Some(tr_pl.clone());
                        cx.notify();
                    })),
            );
    } else {
        left = left.child(
            div()
                .text_xs()
                .text_color(pal.text_secondary)
                .child(loc("Nothing playing", "Ничего не играет")),
        );
    }

    // Center: transport + interactive waveform/progress scrubber + playback stage badge
    let mut center = div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(4.0));

    let mut transport = div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            action_pill(
                "pl_shuffle",
                "⇄",
                if snap.shuffle { pal.sc_orange } else { pal.surface },
                if snap.shuffle { pal.accent_fg } else { pal.text_secondary },
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.audio.toggle_shuffle();
                cx.notify();
            })),
        )
        .child(
            action_pill("pl_prev", "⏮", pal.surface, pal.text_primary, pal)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.audio.prev_track();
                    cx.notify();
                })),
        )
        .child(
            action_pill(
                "pl_toggle",
                if matches!(snap.state, PlayState::Loading | PlayState::Buffering) {
                    "…"
                } else if playing {
                    "⏸"
                } else {
                    "▶"
                },
                pal.sc_orange,
                pal.accent_fg,
                pal,
            )
            .w(px(36.0))
            .on_click(cx.listener(|this, _, _, cx| {
                this.audio.toggle_play_pause();
                cx.notify();
            })),
        )
        .child(
            action_pill("pl_next", "⏭", pal.surface, pal.text_primary, pal)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.audio.next_track();
                    cx.notify();
                })),
        )
        .child(
            action_pill(
                "pl_repeat",
                match snap.repeat {
                    RepeatMode::Off => "↻",
                    RepeatMode::All => "↻ All",
                    RepeatMode::One => "↻ 1",
                },
                if snap.repeat != RepeatMode::Off { pal.sc_orange } else { pal.surface },
                if snap.repeat != RepeatMode::Off { pal.accent_fg } else { pal.text_secondary },
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.audio.cycle_repeat();
                cx.notify();
            })),
        );

    if matches!(
        snap.playback_stage,
        PlaybackStage::WaitingNetwork
            | PlaybackStage::DecodingAudio
            | PlaybackStage::WaitingAudioDevice
            | PlaybackStage::Error
    ) {
        let col = match snap.playback_stage {
            PlaybackStage::Error => pal.err_red,
            PlaybackStage::WaitingAudioDevice => pal.warn_amber,
            _ => pal.sc_orange,
        };
        transport = transport.child(
            div()
                .ml(px(8.0))
                .text_xs()
                .text_color(col)
                .child(snap.playback_stage.label_ru()),
        );
        if matches!(
            snap.playback_stage,
            PlaybackStage::Error | PlaybackStage::WaitingAudioDevice
        ) {
            transport = transport
                .child(
                    action_pill("pl_retry_cur", loc("Retry", "Повторить"), pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.audio.retry_current_track();
                            cx.notify();
                        })),
                )
                .child(
                    action_pill("pl_open_diag", loc("Diag", "Диаг."), pal.surface, pal.warn_amber, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.hub.navigate_to(NavPage::Settings);
                            cx.notify();
                        })),
                );
        }
    }

    // Scrubber bar composed of 32 clickable segments (or live waveform peaks when available)
    let peaks_opt = cur.as_ref().and_then(|t| app.hub.waveforms.get(&t.id).cloned());
    let mut bars = div().flex_1().h(px(18.0)).flex().items_center().gap(px(2.0));
    let segs = 36usize;
    for i in 0..segs {
        let frac = (i as f32 + 0.5) / segs as f32;
        let amp = peaks_opt
            .as_ref()
            .and_then(|p| p.get((i * p.len()) / segs).copied())
            .unwrap_or(0.45)
            .clamp(0.18, 1.0);
        let h_px = (amp * 15.0).max(3.0);
        let bar_col = if frac <= prog {
            pal.sc_orange
        } else if frac <= snap.buffered_fraction {
            pal.text_secondary
        } else {
            pal.surface
        };
        let seek_frac = (i as f32) / segs as f32;
        bars = bars.child(
            div()
                .id(("scrub_bar", i))
                .flex_1()
                .h(px(h_px))
                .rounded(px(1.5))
                .bg(bar_col)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.audio.seek_fraction(seek_frac);
                    cx.notify();
                })),
        );
    }

    let scrub_row = div()
        .w_full()
        .max_w(px(520.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .text_xs()
                .text_color(pal.text_secondary)
                .child(format_time_secs(snap.position_secs)),
        )
        .child(bars)
        .child(
            div()
                .text_xs()
                .text_color(pal.text_secondary)
                .child(format_time_secs(snap.duration_secs)),
        );

    center = center.child(transport).child(scrub_row);

    // Right: EQ/DSP, Lyrics, Sleep Timer, Volume control
    let vol_pct = (snap.volume * 100.0).round() as u32;
    let right = div()
        .w(px(265.0))
        .flex()
        .items_center()
        .justify_end()
        .gap(px(5.0))
        .child(
            action_pill(
                "pl_dsp",
                "EQ",
                if app.dsp_open { pal.sc_orange } else { pal.surface },
                if app.dsp_open { pal.accent_fg } else { pal.text_primary },
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.dsp_open = !this.dsp_open;
                cx.notify();
            })),
        )
        .child(
            action_pill(
                "pl_lyrics",
                "Lyrics",
                if app.lyrics_open { pal.sc_orange } else { pal.surface },
                if app.lyrics_open { pal.accent_fg } else { pal.text_primary },
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.lyrics_open = !this.lyrics_open;
                if this.lyrics_open
                    && let Some(tr) = this.audio.current_track()
                {
                    this.hub.ensure_lyrics_for_track(&tr);
                }
                cx.notify();
            })),
        )
        .child(
            action_pill(
                "pl_sleep",
                "☾",
                if app.sleep_open || snap.sleep_mode != rc_audio::SleepTimerMode::Off {
                    pal.sc_orange
                } else {
                    pal.surface
                },
                if app.sleep_open || snap.sleep_mode != rc_audio::SleepTimerMode::Off {
                    pal.accent_fg
                } else {
                    pal.text_primary
                },
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.sleep_open = !this.sleep_open;
                cx.notify();
            })),
        )
        .child(
            action_pill("pl_vol_down", "−", pal.surface, pal.text_primary, pal)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.audio.adjust_volume(-0.08);
                    cx.notify();
                })),
        )
        .child(
            action_pill(
                "pl_mute",
                if snap.muted {
                    "🔇".to_string()
                } else {
                    format!("{vol_pct}%")
                },
                pal.surface,
                pal.text_primary,
                pal,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.audio.toggle_mute();
                cx.notify();
            })),
        )
        .child(
            action_pill("pl_vol_up", "+", pal.surface, pal.text_primary, pal)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.audio.adjust_volume(0.08);
                    cx.notify();
                })),
        );

    div()
        .h(px(72.0))
        .w_full()
        .px(px(14.0))
        .bg(pal.player_bg)
        .border_t_1()
        .border_color(pal.border)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(left)
        .child(center)
        .child(right)
        .into_any_element()
}
