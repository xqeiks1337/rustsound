use crate::app::RustsoundGpuiApp;
use crate::text_input::ActiveTextField;
use crate::theme::{GpuiPalette, backdrop_appearance, rgba_u8};
use crate::views::{action_pill, artwork_box, format_time_secs, section_card, text_box_display};
use gpui::{AnyElement, ClipboardItem, Context, div, prelude::*, px, uniform_list};
use rc_audio::{DspConfig, DspPreset, PlaybackSnapshot, SleepTimerMode};
use rc_ui_core::i18n::loc;
use rc_ui_core::theme::{CustomStudioConfig, DwmBackdrop, UiMode};
use std::sync::Arc;

/// Fullscreen Zen / Karaoke view rendered inside the EXACT SAME GPUI window (zero Win7 white border flash!).
pub fn render_zen_view(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let cur = snap.current_track.clone();
    let art = app
        .images
        .get_or_load_current_track(cur.as_ref().and_then(|t| t.best_artwork_url()).as_deref());
    let lyrics = app.hub.current_lyrics.clone();
    let pos = snap.position_secs;

    let mut lyrics_col = div()
        .id("zen_lyrics_scroll")
        .flex_1()
        .max_h(px(420.0))
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .gap(px(10.0));
    if let Some(ref lyr) = lyrics {
        if !lyr.synced.is_empty() {
            let active_idx = lyr
                .synced
                .iter()
                .rposition(|l| pos + lyr.offset_secs >= l.time_secs)
                .unwrap_or(0);
            for (idx, line) in lyr.synced.iter().enumerate() {
                let is_cur = idx == active_idx;
                let seek_t = line.time_secs;
                lyrics_col = lyrics_col.child(
                    div()
                        .id(("zen_ln", idx))
                        .cursor_pointer()
                        .text_color(if is_cur { pal.text_primary } else { pal.text_secondary })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.audio.seek_seconds(seek_t);
                            cx.notify();
                        }))
                        .child(if is_cur {
                            format!("▸ {}", line.text)
                        } else {
                            line.text.clone()
                        }),
                );
            }
        } else if let Some(ref plain) = lyr.plain {
            lyrics_col = lyrics_col.child(div().text_sm().text_color(pal.text_secondary).child(plain.clone()));
        } else {
            lyrics_col = lyrics_col.child(div().text_sm().text_color(pal.text_secondary).child("Текст для трека не найден."));
        }
    } else {
        lyrics_col = lyrics_col.child(div().text_sm().text_color(pal.text_secondary).child(if app.hub.lyrics_loading {
            "Поиск текста песни…"
        } else {
            "Включи трек, чтобы увидеть текст в Zen-режиме"
        }));
    }

    div()
        .size_full()
        .bg(rgba_u8(9, 10, 14, 255))
        .p(px(28.0))
        .flex()
        .flex_col()
        .justify_between()
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(div().text_sm().text_color(pal.sc_orange).child("Rustsound · Zen Karaoke"))
                .child(
                    action_pill("zen_exit", loc("Exit Zen (Esc / F11)", "Выйти (Esc / F11)"), pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.set_zen_mode(false, window);
                            cx.notify();
                        })),
                ),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(40.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(12.0))
                        .child(artwork_box(art, 280.0, 18.0, pal))
                        .child(
                            div()
                                .text_xl()
                                .text_color(pal.text_primary)
                                .child(cur.as_ref().map(|t| t.title.clone()).unwrap_or_default()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(pal.text_secondary)
                                .child(
                                    cur.as_ref()
                                        .map(|t| t.user.display_name().to_string())
                                        .unwrap_or_default(),
                                ),
                        ),
                )
                .child(lyrics_col),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .child(action_pill("zen_prev", "⏮", pal.surface, pal.text_primary, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.audio.prev_track();
                        cx.notify();
                    }),
                ))
                .child(
                    action_pill(
                        "zen_play",
                        if snap.state.is_active() { "⏸ Пауза" } else { "▶ Играть" },
                        pal.sc_orange,
                        pal.accent_fg,
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.audio.toggle_play_pause();
                        cx.notify();
                    })),
                )
                .child(action_pill("zen_next", "⏭", pal.surface, pal.text_primary, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.audio.next_track();
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.text_secondary)
                        .child(format!(
                            "{} / {}",
                            format_time_secs(snap.position_secs),
                            format_time_secs(snap.duration_secs)
                        )),
                ),
        )
        .into_any_element()
}

/// Compact Mini-Player view.
pub fn render_mini_view(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let cur = snap.current_track.clone();
    let art = app
        .images
        .get_or_load_current_track(cur.as_ref().and_then(|t| t.small_artwork_url()).as_deref());
    div()
        .size_full()
        .p(px(14.0))
        .bg(pal.bg)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(artwork_box(art, 56.0, 8.0, pal))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_sm()
                        .text_color(pal.text_primary)
                        .child(cur.as_ref().map(|t| t.title.clone()).unwrap_or_else(|| "Rustsound Mini".into())),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(pal.text_secondary)
                        .child(format!(
                            "{} · {} / {}",
                            cur.as_ref().map(|t| t.user.display_name()).unwrap_or("—"),
                            format_time_secs(snap.position_secs),
                            format_time_secs(snap.duration_secs)
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .gap(px(6.0))
                .child(action_pill("mini_prev", "⏮", pal.surface, pal.text_primary, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.audio.prev_track();
                        cx.notify();
                    }),
                ))
                .child(
                    action_pill(
                        "mini_play",
                        if snap.state.is_active() { "⏸" } else { "▶" },
                        pal.sc_orange,
                        pal.accent_fg,
                        pal,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.audio.toggle_play_pause();
                        cx.notify();
                    })),
                )
                .child(action_pill("mini_next", "⏭", pal.surface, pal.text_primary, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.audio.next_track();
                        cx.notify();
                    }),
                ))
                .child(
                    action_pill("mini_expand", "Развернуть", pal.surface, pal.text_primary, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mini_mode = false;
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

/// Interactive Queue side drawer using O(1) GPUI `uniform_list`.
pub fn render_queue_drawer(
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> AnyElement {
    let queue = Arc::clone(&snap.queue);
    let q_idx = snap.queue_index;
    let count = queue.len();
    let entity = cx.entity().clone();
    let pal_copy = *pal;

    let list = uniform_list("gpui_queue_ulist", count, move |range, _win, _cx| {
        let mut out = Vec::with_capacity(range.len());
        for idx in range {
            let tr = &queue[idx];
            let is_cur = idx == q_idx;
            let e_jump = entity.clone();
            let e_rem = entity.clone();
            out.push(
                div()
                    .id(("q_row", idx))
                    .h(px(40.0))
                    .w_full()
                    .px(px(8.0))
                    .mb(px(3.0))
                    .rounded(px(6.0))
                    .bg(if is_cur { pal_copy.card_hover } else { pal_copy.surface })
                    .border_1()
                    .border_color(if is_cur { pal_copy.sc_orange } else { pal_copy.border })
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id(("q_jmp", idx))
                            .flex_1()
                            .overflow_hidden()
                            .cursor_pointer()
                            .text_xs()
                            .text_color(if is_cur { pal_copy.sc_orange } else { pal_copy.text_primary })
                            .on_click(move |_, _, cx| {
                                e_jump.update(cx, |this, cx| {
                                    this.audio.jump_to_queue_index(idx);
                                    cx.notify();
                                });
                            })
                            .child(format!("{}. {}", idx + 1, tr.title)),
                    )
                    .child(
                        action_pill(("q_rm", idx), "×", pal_copy.card, pal_copy.text_secondary, &pal_copy)
                            .on_click(move |_, _, cx| {
                                e_rem.update(cx, |this, cx| {
                                    this.audio.remove_from_queue(idx);
                                    cx.notify();
                                });
                            }),
                    ),
            );
        }
        out
    })
    .size_full();

    div()
        .w(px(290.0))
        .h_full()
        .flex_shrink_0()
        .p(px(12.0))
        .bg(pal.sidebar_bg)
        .border_l_1()
        .border_color(pal.border)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(div().text_sm().text_color(pal.text_primary).child(format!("Очередь ({count})")))
                .child(
                    action_pill("q_clear", "Очистить", pal.surface, pal.text_secondary, pal)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.audio.clear_upcoming_queue();
                            cx.notify();
                        })),
                ),
        )
        .when(snap.shuffle && !snap.personal_wave, |el| {
            el.child(
                div()
                    .text_xs()
                    .text_color(pal.text_secondary)
                    .child("Shuffle: «Далее» играет первым, «Назад» помнит историю"),
            )
        })
        .child(div().flex_1().child(list))
        .into_any_element()
}

/// Renders all active overlays (EQ/DSP, Lyrics, Glass Studio drawer, Command Palette, Add-to-Playlist,
/// Sleep Timer, Import Review, Auth Diagnostics modal, Perf HUD, Failed-Like Retry chip, and Toasts).
pub fn render_overlays(
    app: &mut RustsoundGpuiApp,
    snap: &PlaybackSnapshot,
    pal: &GpuiPalette,
    cx: &mut Context<RustsoundGpuiApp>,
) -> Vec<AnyElement> {
    let mut layers: Vec<AnyElement> = Vec::new();

    // 1. EQ / DSP Drawer
    if app.dsp_open {
        let cur = app.audio.dsp_config();
        let presets = [
            DspPreset::Flat,
            DspPreset::BassBoost,
            DspPreset::UltraBass,
            DspPreset::PhonkHard,
            DspPreset::Electronic,
            DspPreset::VocalClarity,
            DspPreset::SlowedReverb,
            DspPreset::Nightcore,
            DspPreset::LoFiWarm,
            DspPreset::ClubHall,
            DspPreset::NightDrive,
        ];
        let mut prow = div().flex().flex_wrap().gap(px(6.0));
        for (i, p) in presets.into_iter().enumerate() {
            let sel = cur.preset == p;
            prow = prow.child(
                action_pill(
                    ("dsp_p", i),
                    p.title(),
                    if sel { pal.sc_orange } else { pal.surface },
                    if sel { pal.accent_fg } else { pal.text_primary },
                    pal,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut cfg = DspConfig::from_preset(p);
                    let prev = this.audio.dsp_config();
                    cfg.normalize_loudness = prev.normalize_loudness;
                    cfg.target_lufs = prev.target_lufs;
                    cfg.crossfade_secs = prev.crossfade_secs;
                    cfg.skip_silence = prev.skip_silence;
                    this.audio.update_dsp(cfg.clone());
                    let st = this.hub.api.storage();
                    this.hub.rt.spawn_blocking(move || {
                        let _ = st.set_json("dsp_config", &cfg);
                    });
                    cx.notify();
                })),
            );
        }
        layers.push(
            div()
                .absolute()
                .bottom(px(80.0))
                .right(px(20.0))
                .w(px(480.0))
                .child(
                    section_card(pal)
                        .bg(rgba_u8(18, 19, 24, 248))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_sm().text_color(pal.text_primary).child("Эквалайзер и DSP-пресеты"))
                                .child(action_pill("dsp_close", "×", pal.surface, pal.text_primary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.dsp_open = false;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(prow)
                        .child(
                            div()
                                .text_xs()
                                .text_color(pal.text_secondary)
                                .child(format!(
                                    "Speed {:.2}x · Reverb {:.0}% · Normalize LUFS: {}",
                                    cur.speed,
                                    cur.reverb_wet * 100.0,
                                    if cur.normalize_loudness { "ON" } else { "OFF" }
                                )),
                        ),
                )
                .into_any_element(),
        );
    }

    // 2. Lyrics Drawer
    if app.lyrics_open {
        let mut lbox = div()
            .id("gpui_lyr_drawer_scroll")
            .max_h(px(300.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(6.0));
        if let Some(ref lyr) = app.hub.current_lyrics {
            if !lyr.synced.is_empty() {
                let active_idx = lyr
                    .synced
                    .iter()
                    .rposition(|l| snap.position_secs + lyr.offset_secs >= l.time_secs)
                    .unwrap_or(0);
                for (i, line) in lyr.synced.iter().enumerate() {
                    let t = line.time_secs;
                    let cur_ln = i == active_idx;
                    lbox = lbox.child(
                        div()
                            .id(("ld_ln", i))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(if cur_ln { pal.sc_orange } else { pal.text_secondary })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.audio.seek_seconds(t);
                                cx.notify();
                            }))
                            .child(line.text.clone()),
                    );
                }
            } else if let Some(ref plain) = lyr.plain {
                lbox = lbox.child(div().text_xs().text_color(pal.text_secondary).child(plain.clone()));
            } else {
                lbox = lbox.child(div().text_xs().text_color(pal.text_secondary).child("Текст не найден."));
            }
        } else {
            lbox = lbox.child(div().text_xs().text_color(pal.text_secondary).child("Загрузка текста…"));
        }
        layers.push(
            div()
                .absolute()
                .bottom(px(80.0))
                .right(px(20.0))
                .w(px(440.0))
                .child(
                    section_card(pal)
                        .bg(rgba_u8(18, 19, 24, 248))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_sm().text_color(pal.text_primary).child("Текст песни (Lyrics)"))
                                .child(
                                    div()
                                        .flex()
                                        .gap(px(6.0))
                                        .child(action_pill("ld_zen", "Zen (F11)", pal.sc_orange, pal.accent_fg, pal).on_click(
                                            cx.listener(|this, _, window, cx| {
                                                this.lyrics_open = false;
                                                this.set_zen_mode(true, window);
                                                cx.notify();
                                            }),
                                        ))
                                        .child(action_pill("ld_close", "×", pal.surface, pal.text_primary, pal).on_click(
                                            cx.listener(|this, _, _, cx| {
                                                this.lyrics_open = false;
                                                cx.notify();
                                            }),
                                        )),
                                ),
                        )
                        .child(lbox),
                )
                .into_any_element(),
        );
    }

    // 3. Glass Studio Theme Drawer
    if app.studio_drawer_open {
        let mut prow = div().flex().flex_wrap().gap(px(6.0));
        for (i, preset) in CustomStudioConfig::all_builtin_presets().into_iter().enumerate() {
            let sel = app.theme.studio.preset_name == preset.preset_name;
            let name = preset.preset_name.clone();
            prow = prow.child(
                action_pill(
                    ("sd_pr", i),
                    name,
                    if sel { pal.sc_orange } else { pal.surface },
                    if sel { pal.accent_fg } else { pal.text_primary },
                    pal,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.theme.mode = UiMode::CustomGlassStudio;
                    this.theme.studio = preset.clone();
                    this.save_theme();
                    window.set_background_appearance(backdrop_appearance(
                        &this.theme,
                        this.hub.prefs.transparent_window,
                        this.safe_mode,
                    ));
                    cx.notify();
                })),
            );
        }
        layers.push(
            div()
                .absolute()
                .top(px(52.0))
                .right(px(16.0))
                .w(px(360.0))
                .child(
                    section_card(pal)
                        .bg(rgba_u8(18, 19, 25, 248))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_sm().text_color(pal.text_primary).child("Glass Studio · Тема"))
                                .child(action_pill("sd_close", "×", pal.surface, pal.text_primary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.studio_drawer_open = false;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(prow)
                        .child(
                            div()
                                .flex()
                                .gap(px(6.0))
                                .child(
                                    action_pill("sd_copy_rc1", "Копировать код темы RC1", pal.surface, pal.text_primary, pal)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            if let Ok(code) = this.theme.studio.export_share_code() {
                                                cx.write_to_clipboard(ClipboardItem::new_string(code));
                                                this.hub.push_toast("Код темы RC1 скопирован");
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    action_pill("sd_cycle_bd", "Сменить DWM Backdrop", pal.surface, pal.text_primary, pal)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.theme.mode = UiMode::CustomGlassStudio;
                                            this.theme.studio.dwm_backdrop = match this.theme.studio.dwm_backdrop {
                                                DwmBackdrop::Acrylic => DwmBackdrop::Mica,
                                                DwmBackdrop::Mica => DwmBackdrop::Transparent,
                                                DwmBackdrop::Transparent => DwmBackdrop::Solid,
                                                DwmBackdrop::Solid => DwmBackdrop::Acrylic,
                                            };
                                            this.save_theme();
                                            window.set_background_appearance(backdrop_appearance(
                                                &this.theme,
                                                this.hub.prefs.transparent_window,
                                                this.safe_mode,
                                            ));
                                            cx.notify();
                                        })),
                                ),
                        ),
                )
                .into_any_element(),
        );
    }

    // 4. Sleep Timer Popup
    if app.sleep_open {
        let mut srow = div().flex().flex_wrap().gap(px(6.0));
        for mins in [15u32, 30, 45, 60] {
            srow = srow.child(
                action_pill(("slp_m", mins as usize), format!("{mins} мин"), pal.surface, pal.text_primary, pal)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.audio.set_sleep_timer_minutes(Some(mins));
                        this.sleep_open = false;
                        this.hub.push_toast(format!("Таймер сна: {mins} мин"));
                        cx.notify();
                    })),
            );
        }
        srow = srow
            .child(
                action_pill("slp_eot", "В конце трека", pal.surface, pal.text_primary, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.audio.set_sleep_timer_end_of_track();
                        this.sleep_open = false;
                        cx.notify();
                    }),
                ),
            )
            .child(
                action_pill("slp_off", "Выключить", pal.surface, pal.err_red, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.audio.cancel_sleep_timer();
                        this.sleep_open = false;
                        cx.notify();
                    }),
                ),
            );
        layers.push(
            div()
                .absolute()
                .bottom(px(80.0))
                .right(px(120.0))
                .w(px(300.0))
                .child(
                    section_card(pal)
                        .bg(rgba_u8(18, 19, 24, 248))
                        .child(div().text_sm().text_color(pal.text_primary).child(match snap.sleep_mode {
                            SleepTimerMode::Off => "Таймер сна".to_string(),
                            SleepTimerMode::EndOfTrack => "Пауза в конце трека".to_string(),
                            SleepTimerMode::Countdown => format!(
                                "Таймер: {}",
                                format_time_secs(snap.sleep_remaining_secs.unwrap_or(0) as f64)
                            ),
                        }))
                        .child(srow),
                )
                .into_any_element(),
        );
    }

    // 5. Add-to-Playlist Modal
    if let Some(ref tr) = app.hub.add_to_playlist_track.clone() {
        let tid = tr.id;
        let tr_local = tr.clone();
        let mut pls_box = div().flex().flex_col().gap(px(4.0));
        for (i, pl) in app.hub.playlists.iter().take(12).enumerate() {
            let pid = pl.id;
            pls_box = pls_box.child(
                action_pill(
                    ("atp_sc", i),
                    format!("{} ({} треков)", pl.title, pl.track_count),
                    pal.surface,
                    pal.text_primary,
                    pal,
                )
                .w_full()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.hub.add_track_to_playlist(pid, tid);
                    cx.notify();
                })),
            );
        }
        layers.push(
            div()
                .absolute()
                .top(px(90.0))
                .left(px(280.0))
                .w(px(420.0))
                .child(
                    section_card(pal)
                        .bg(rgba_u8(20, 21, 27, 252))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .child(div().text_sm().text_color(pal.text_primary).child(format!("В плейлист: {}", tr.title)))
                                .child(action_pill("atp_close", "×", pal.surface, pal.text_primary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.hub.add_to_playlist_track = None;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(6.0))
                                .child(
                                    text_box_display(
                                        "atp_title",
                                        &app.hub.new_playlist_title,
                                        "Новый плейлист…",
                                        app.active_field == ActiveTextField::NewPlaylistTitle,
                                        false,
                                        pal,
                                    )
                                    .flex_1()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_field = ActiveTextField::NewPlaylistTitle;
                                        cx.notify();
                                    })),
                                )
                                .child(action_pill("atp_new", "Создать", pal.sc_orange, pal.accent_fg, pal).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let title = this.hub.new_playlist_title.clone();
                                        this.hub.create_playlist_with_tracks(title, vec![tid], this.hub.new_playlist_public);
                                        cx.notify();
                                    }),
                                ))
                                .child(action_pill("atp_ref", "Обновить", pal.surface, pal.text_primary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.hub.load_playlists();
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(pls_box)
                        .child(
                            action_pill("atp_local_new", "Сохранить в локальный офлайн-плейлист", pal.surface, pal.ok_green, pal)
                                .w_full()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let title = if this.hub.new_playlist_title.trim().is_empty() {
                                        format!("Локальный · {}", tr_local.title)
                                    } else {
                                        this.hub.new_playlist_title.clone()
                                    };
                                    this.hub.create_local_playlist(title, vec![tr_local.clone()]);
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element(),
        );
    }

    // 6. Command Palette (Ctrl+K)
    if app.command_palette_open {
        let q = app.command_palette_query.trim().to_ascii_lowercase();
        let commands: &[(&str, &str)] = &[
            ("play_pause", "Воспроизведение / Пауза (Space)"),
            ("next", "Следующий трек"),
            ("prev", "Предыдущий трек"),
            ("shuffle", "Переключить Shuffle"),
            ("repeat", "Переключить Repeat"),
            ("zen", "Режим Zen Karaoke (F11)"),
            ("mini", "Компактный Mini-Player"),
            ("dsp", "Эквалайзер / DSP"),
            ("lyrics", "Текст песни (Lyrics)"),
            ("queue", "Очередь воспроизведения"),
            ("hud", "Монитор производительности HUD (Ctrl+Shift+P)"),
            ("settings", "Открыть Настройки и Диагностику"),
            ("home", "Открыть Главную"),
            ("library", "Открыть Библиотеку"),
        ];
        let mut list = div().flex().flex_col().gap(px(4.0));
        for (idx, (id, title)) in commands
            .iter()
            .enumerate()
            .filter(|(_, (_, t))| q.is_empty() || t.to_ascii_lowercase().contains(&q))
        {
            let cmd = *id;
            list = list.child(
                action_pill(("cmd_i", idx), *title, pal.surface, pal.text_primary, pal)
                    .w_full()
                    .justify_start()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.execute_palette_command(cmd, window);
                        cx.notify();
                    })),
            );
        }
        layers.push(
            div()
                .absolute()
                .top(px(72.0))
                .left(px(300.0))
                .w(px(440.0))
                .child(
                    section_card(pal)
                        .bg(rgba_u8(18, 19, 25, 252))
                        .child(
                            text_box_display(
                                "cmd_k_input",
                                &app.command_palette_query,
                                "Команда (Ctrl+K)…",
                                app.active_field == ActiveTextField::CommandPalette,
                                false,
                                pal,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_field = ActiveTextField::CommandPalette;
                                cx.notify();
                            })),
                        )
                        .child(list),
                )
                .into_any_element(),
        );
    }

    // 7. Auth-Screen Diagnostics Modal (accessible BEFORE login!)
    if app.hub.show_auth_diagnostics {
        layers.push(
            div()
                .absolute()
                .top(px(56.0))
                .left(px(140.0))
                .right(px(140.0))
                .child(
                    div()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(rgba_u8(16, 17, 22, 252))
                        .border_1()
                        .border_color(pal.border)
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .justify_end()
                                .child(action_pill("auth_diag_close", "Закрыть ×", pal.surface, pal.text_primary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.hub.show_auth_diagnostics = false;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(crate::views::settings::render_diagnostics_section(app, snap, pal, cx)),
                )
                .into_any_element(),
        );
    }

    // 8. Live Performance Monitor HUD (Ctrl+Shift+P)
    if app.hub.prefs.perf_hud_open {
        let m = app.perf.metrics();
        layers.push(
            div()
                .absolute()
                .top(px(52.0))
                .right(px(14.0))
                .w(px(260.0))
                .p(px(10.0))
                .rounded(px(10.0))
                .bg(rgba_u8(12, 13, 18, 232))
                .border_1()
                .border_color(pal.border)
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .items_center()
                        .child(div().text_xs().text_color(pal.sc_orange).child("Perf HUD · GPUI"))
                        .child(
                            div()
                                .flex()
                                .gap(px(4.0))
                                .child(action_pill("hud_rst", "Сброс", pal.surface, pal.text_secondary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.perf.reset_frame_peaks();
                                        cx.notify();
                                    }),
                                ))
                                .child(action_pill("hud_cls", "×", pal.surface, pal.text_primary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.hub.prefs.perf_hud_open = false;
                                        this.hub.save_prefs();
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(if m.p95_frame_ms > 33.0 { pal.warn_amber } else { pal.ok_green })
                        .child(format!(
                            "FPS {:.0} ({:.1}ms | p95 {:.1} | p99 {:.1} | max {:.1})",
                            m.fps, m.current_frame_ms, m.p95_frame_ms, m.p99_frame_ms, m.max_frame_ms
                        )),
                )
                .child(div().text_xs().text_color(pal.text_secondary).child(format!(
                    "Hitches >50:{} >100:{} >250:{} >500:{}",
                    m.hitch_50_count, m.hitch_100_count, m.hitch_250_count, m.hitch_500_count
                )))
                .child(div().text_xs().text_color(pal.text_secondary).child(format!(
                    "Inbox:{} · Img:{} · Tex:{} ({}h/{}ev)",
                    m.inbox_queue_depth,
                    m.active_image_loads,
                    m.cached_textures,
                    m.texture_cache_hits,
                    m.texture_cache_evictions
                )))
                .child(div().text_xs().text_color(pal.text_secondary).child(format!(
                    "Audio buf:{:.1}s · ur:{} lock:{} miss:{}",
                    m.audio_buffered_secs, m.pcm_underruns, m.pcm_lock_misses, m.pcm_missing_pages
                )))
                .into_any_element(),
        );
    }

    // 9. Failed Like Retry Chip
    if let Some((ref tr, _)) = app.hub.last_failed_like.clone() {
        let short: String = tr.title.chars().take(24).collect();
        layers.push(
            div()
                .absolute()
                .bottom(px(136.0))
                .right(px(20.0))
                .p(px(10.0))
                .rounded(px(8.0))
                .bg(rgba_u8(40, 20, 24, 245))
                .border_1()
                .border_color(pal.err_red)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().text_xs().text_color(pal.err_red).child(format!("Ошибка лайка: {short}")))
                .child(action_pill("retry_lk_chip", "Повторить", pal.sc_orange, pal.accent_fg, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.hub.retry_last_failed_like();
                        cx.notify();
                    }),
                ))
                .child(action_pill("dismiss_lk_chip", "×", pal.surface, pal.text_primary, pal).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.hub.last_failed_like = None;
                        cx.notify();
                    }),
                ))
                .into_any_element(),
        );
    }

    // 10. External Playlist Import Review Modal (filters + retry failed rows)
    if let Some(ref rep) = app.hub.import_review.clone() {
        let total = rep.rows.len();
        let failed_cnt = rep.rows.iter().filter(|r| r.lookup_failed).count();
        let not_found_cnt = rep
            .rows
            .iter()
            .filter(|r| !r.lookup_failed && r.candidates.is_empty())
            .count();
        let ambig_cnt = rep.rows.iter().filter(|r| r.candidates.len() > 1).count();
        let selected_cnt = rep.rows.iter().filter(|r| r.selected.is_some()).count();
        let cur_f = app.import_review_filter;
        let busy = app.hub.import_lookup.is_some();

        let mut filters = div().flex().flex_wrap().gap(px(6.0));
        for (idx, lbl) in [
            (0u8, format!("Все ({total})")),
            (1u8, format!("Неоднозначные ({ambig_cnt})")),
            (2u8, format!("Не найдено ({not_found_cnt})")),
            (3u8, format!("Ошибки сети ({failed_cnt})")),
        ] {
            filters = filters.child(
                action_pill(
                    ("imp_flt", idx as usize),
                    lbl,
                    if cur_f == idx { pal.sc_orange } else { pal.surface },
                    if cur_f == idx { pal.accent_fg } else { pal.text_primary },
                    pal,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.import_review_filter = idx;
                    cx.notify();
                })),
            );
        }
        if failed_cnt > 0 {
            filters = filters.child(
                action_pill(
                    "imp_retry_err",
                    if busy {
                        "Повторяю…".to_string()
                    } else {
                        format!("Повторить только ошибки ({failed_cnt})")
                    },
                    pal.warn_amber,
                    pal.accent_fg,
                    pal,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.hub.retry_failed_import_rows();
                    cx.notify();
                })),
            );
        }

        let mut rows_box = div()
            .id("imp_rows_scroll")
            .max_h(px(300.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(4.0));
        for (i, r) in rep.rows.iter().enumerate() {
            let matches_f = match cur_f {
                1 => r.candidates.len() > 1,
                2 => !r.lookup_failed && r.candidates.is_empty(),
                3 => r.lookup_failed,
                _ => true,
            };
            if !matches_f {
                continue;
            }
            let status_txt = if r.lookup_failed {
                "Ошибка сети".to_string()
            } else if let Some(sid) = r.selected {
                r.candidates
                    .iter()
                    .find(|c| c.id == sid)
                    .map(|c| format!("✓ {} — {}", c.title, c.user.display_name()))
                    .unwrap_or_else(|| "✓ Выбран".to_string())
            } else if r.candidates.is_empty() {
                "Не найден".to_string()
            } else {
                "Пропущен".to_string()
            };
            let q_retry = r.query.clone();
            rows_box = rows_box.child(
                div()
                    .p(px(6.0))
                    .rounded(px(6.0))
                    .bg(pal.surface)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_xs().text_color(pal.text_primary).child(r.query.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(if r.lookup_failed {
                                        pal.err_red
                                    } else if r.selected.is_some() {
                                        pal.ok_green
                                    } else {
                                        pal.text_secondary
                                    })
                                    .child(status_txt),
                            ),
                    )
                    .child(
                        action_pill(("imp_row_re", i), "Повторить", pal.card, pal.text_primary, pal).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.hub.lookup_import_row(i, q_retry.clone());
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }

        let selected_tracks: Vec<rc_core::Track> = rep
            .rows
            .iter()
            .filter_map(|r| {
                let sid = r.selected?;
                r.candidates.iter().find(|c| c.id == sid).cloned()
            })
            .collect();
        let selected_ids: Vec<u64> = selected_tracks.iter().map(|t| t.id).collect();
        let save_title = if app.hub.import_name.trim().is_empty() {
            format!("Импорт · {}", rep.platform.title())
        } else {
            app.hub.import_name.clone()
        };
        let save_title_sc = save_title.clone();

        layers.push(
            div()
                .absolute()
                .top(px(64.0))
                .left(px(160.0))
                .right(px(160.0))
                .child(
                    section_card(pal)
                        .bg(rgba_u8(18, 19, 25, 252))
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .items_center()
                                .child(div().text_sm().text_color(pal.text_primary).child(format!(
                                    "Проверка импорта ({}) · выбрано {selected_cnt}/{total}",
                                    rep.platform.title()
                                )))
                                .child(action_pill("imp_close", "×", pal.surface, pal.text_primary, pal).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.hub.import_review = None;
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            text_box_display(
                                "imp_name_input",
                                &app.hub.import_name,
                                "Название нового плейлиста…",
                                app.active_field == ActiveTextField::ImportName,
                                false,
                                pal,
                            )
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_field = ActiveTextField::ImportName;
                                cx.notify();
                            })),
                        )
                        .child(filters)
                        .child(rows_box)
                        .child(
                            div()
                                .flex()
                                .gap(px(8.0))
                                .child(
                                    action_pill(
                                        "imp_save_sc",
                                        format!("Создать в SoundCloud ({selected_cnt})"),
                                        pal.sc_orange,
                                        pal.accent_fg,
                                        pal,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !selected_ids.is_empty() {
                                            this.hub.create_playlist_with_tracks(
                                                save_title_sc.clone(),
                                                selected_ids.clone(),
                                                false,
                                            );
                                            this.hub.import_review = None;
                                            cx.notify();
                                        }
                                    })),
                                )
                                .child(
                                    action_pill(
                                        "imp_save_loc",
                                        "Сохранить локально",
                                        pal.surface,
                                        pal.ok_green,
                                        pal,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if !selected_tracks.is_empty() {
                                            this.hub.create_local_playlist(
                                                save_title.clone(),
                                                selected_tracks.clone(),
                                            );
                                            this.hub.import_review = None;
                                            cx.notify();
                                        }
                                    })),
                                ),
                        ),
                )
                .into_any_element(),
        );
    }

    // 11. Toasts
    if !app.hub.toasts.is_empty() {
        let mut stack = div()
            .absolute()
            .bottom(px(82.0))
            .right(px(20.0))
            .flex()
            .flex_col()
            .gap(px(6.0));
        for t in &app.hub.toasts {
            stack = stack.child(
                div()
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(8.0))
                    .bg(rgba_u8(22, 23, 29, 246))
                    .border_1()
                    .border_color(pal.border)
                    .text_xs()
                    .text_color(pal.text_primary)
                    .child(t.text.clone()),
            );
        }
        layers.push(stack.into_any_element());
    }

    layers
}
