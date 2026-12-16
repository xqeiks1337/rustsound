use crate::fonts::{font_bold, font_medium, font_regular, txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::{is_russian, loc, tr};
use crate::icons::{Icon, draw_smooth_radial_glow};
use crate::images::ImageStore;
use crate::kit::{contrast_fg, icon_btn, pill_btn};
use crate::state::WhisperUiProgress;
use crate::theme::SC_ORANGE;
use crate::widgets::{draw_artwork, format_time_secs};
use egui::{
    Align, Color32, Context, CornerRadius, Frame, Id, Layout, Margin, Pos2, Rect, ScrollArea,
    Sense, Stroke, Ui, Vec2,
};
use rc_audio::{AudioEngine, PlaybackSnapshot};
use rc_core::{
    LyricCursor, LyricSectionKind, TrackLyrics, TrackVariant, normalize_plain_lyrics_lines,
    parse_section_header,
};
use std::sync::Arc;

/// Callback action returned by the lyrics panel.
#[derive(Debug, Clone)]
pub enum LyricsUiAction {
    None,
    ForceRefresh,
    SelectAlternative(usize),
    SetOffset(f64),
    GenerateLocalWhisper,
    CancelLocalWhisper,
}

#[derive(Debug, Clone, Default)]
pub struct WhisperPanelState {
    pub running: bool,
    pub progress: Option<WhisperUiProgress>,
    pub error: Option<String>,
}

/// Renders smooth Apple Music Sing 60 FPS word-by-word Karaoke + Section Badges + Whisper Progress/Cancel.
#[allow(clippy::too_many_arguments)]
pub fn render_lyrics_panel(
    ui: &mut Ui,
    snap: &PlaybackSnapshot,
    audio: &Arc<AudioEngine>,
    lyrics: Option<&TrackLyrics>,
    loading: bool,
    accent: Color32,
    compact: bool,
    whisper: &WhisperPanelState,
    show_versions: &mut bool,
) -> LyricsUiAction {
    let mut action = LyricsUiAction::None;
    let Some(ref track) = snap.current_track else {
        ui.vertical_centered(|ui| {
            ui.add_space(32.0);
            ui.label(txt_reg(
                tr("lyrics.no_track"),
                14.0,
                Color32::from_rgb(160, 166, 180),
            ));
        });
        return action;
    };

    let is_focused = ui.ctx().input(|i| i.viewport().focused.unwrap_or(true));
    let ultra_lite = ui.ctx().data(|data| {
        data.get_temp::<crate::state::PerformanceProfile>(Id::unique("performance_profile"))
    }) == Some(crate::state::PerformanceProfile::UltraLite);
    if snap.state.is_active() {
        let delay = if !is_focused {
            180
        } else if ultra_lite {
            50
        } else {
            16
        };
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(delay));
    }

    if !compact {
        ui.horizontal(|ui| {
            ui.label(txt_bold(loc("Lyrics", "Текст песни"), 22.0, Color32::WHITE));
            ui.add_space(10.0);
            ui.add(
                egui::Label::new(txt_reg(
                    format!("{} — {}", track.user.display_name(), track.title),
                    13.0,
                    Color32::from_rgb(165, 170, 184),
                ))
                .truncate(),
            );
        });

        // Clean Track Identifier + Version Switcher (zero AI/Whisper labels anywhere!)
        ui.add_space(8.0);
        Frame::new()
            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22)))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(idf) = lyrics.and_then(|l| l.identified.as_ref()) {
                        let badge_bg = if idf.variant == TrackVariant::Original {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 22)
                        } else {
                            SC_ORANGE
                        };
                        let badge_txt = if is_russian() {
                            idf.variant.label_ru()
                        } else {
                            idf.variant.label_en()
                        };
                        Frame::new()
                            .fill(badge_bg)
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.label(txt_semi(badge_txt, 11.0, contrast_fg(badge_bg)));
                            });
                        ui.add_space(4.0);
                        ui.label(txt_semi(
                            format!("{} — {}", idf.original_artist, idf.original_title),
                            13.0,
                            Color32::WHITE,
                        ));
                        if let Some(ref yr) = idf.release_year {
                            ui.label(txt_reg(format!("({yr})"), 12.0, Color32::from_rgb(160, 165, 178)));
                        }
                    } else {
                        ui.label(txt_med(
                            loc("Detecting track...", "Определение трека..."),
                            12.5,
                            Color32::from_rgb(168, 174, 188),
                        ));
                    }

                });
                ui.horizontal(|ui| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_btn(
                            ui,
                            "lyr_refresh_btn",
                            Icon::Refresh,
                            Vec2::splat(26.0),
                            13.0,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 30),
                            Color32::WHITE,
                            Color32::WHITE,
                            7.0,
                        )
                        .on_hover_text(loc("Refresh lyrics", "Обновить текст"))
                        .clicked()
                        {
                            action = LyricsUiAction::ForceRefresh;
                        }

                        let alt_count = lyrics.map(|l| l.alternatives.len()).unwrap_or(0);
                        if alt_count > 0 || *show_versions {
                            let ver_lbl = format!(
                                "{} ({alt_count})",
                                loc("Other versions", "Другие версии текста")
                            );
                            if pill_btn(
                                ui,
                                "lyr_versions_btn",
                                &ver_lbl,
                                None,
                                Vec2::new(178.0, 26.0),
                                if *show_versions {
                                    Color32::WHITE
                                } else {
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                                },
                                Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                                if *show_versions {
                                    Color32::from_rgb(14, 15, 20)
                                } else {
                                    Color32::WHITE
                                },
                                None,
                                7.0,
                            )
                            .clicked()
                            {
                                *show_versions = !*show_versions;
                            }
                        }
                    });
                });

                // Dropdown list of alternative lyric versions (5–8 candidates with duration/tempo badges!)
                if *show_versions
                    && let Some(tl) = lyrics
                {
                    ui.add_space(8.0);
                    for (ai, cand) in tl.alternatives.iter().enumerate() {
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        let dur_txt = cand
                                            .duration_secs
                                            .map(|d| format!(" · {}", format_time_secs(d)))
                                            .unwrap_or_default();
                                        ui.label(txt_semi(
                                            format!("{} — {}{}", cand.artist, cand.title, dur_txt),
                                            12.0,
                                            Color32::WHITE,
                                        ));
                                        ui.label(txt_reg(
                                            &cand.match_badge,
                                            11.0,
                                            if cand.match_badge.contains('✓') {
                                                SC_ORANGE
                                            } else {
                                                Color32::from_rgb(158, 164, 178)
                                            },
                                        ));
                                    });
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if pill_btn(
                                            ui,
                                            ("lyr_pick_alt", ai),
                                            loc("Use", "Выбрать"),
                                            None,
                                            Vec2::new(72.0, 24.0),
                                            Color32::WHITE,
                                            Color32::from_rgb(225, 225, 232),
                                            Color32::from_rgb(14, 15, 20),
                                            None,
                                            6.0,
                                        )
                                        .clicked()
                                        {
                                            action = LyricsUiAction::SelectAlternative(ai);
                                        }
                                    });
                                });
                            });
                        ui.add_space(4.0);
                    }
                }
            });

        ui.add_space(6.0);
        if let Some(tl) = lyrics.filter(|lyrics| !lyrics.synced.is_empty()) {
            ui.horizontal_wrapped(|ui| {
                ui.label(loc("Timing", "Синхронизация"));
                if ui.small_button(loc("Later", "Позже")).clicked() {
                    action = LyricsUiAction::SetOffset(tl.offset_secs - 0.25);
                }
                ui.label(format!("{:+.2} s",tl.offset_secs));
                if ui.small_button(loc("Earlier", "Раньше")).clicked() {
                    action = LyricsUiAction::SetOffset(tl.offset_secs + 0.25);
                }
                if ui.small_button(loc("Reset", "Сброс")).clicked() {
                    action = LyricsUiAction::SetOffset(0.0);
                }
            });
            ui.label(txt_reg(
                loc("Click a line to seek", "Нажми на строку для перемотки"),
                11.5,
                Color32::from_rgb(138, 144, 158),
            ));
        }
        ui.add_space(8.0);
    }

    let glow_col = if accent == Color32::WHITE {
        SC_ORANGE
    } else {
        accent
    };

    if loading {
        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(8.0);
                ui.label(txt_reg(
                    loc("Loading lyrics...", "Загрузка текста..."),
                    13.5,
                    Color32::from_rgb(185, 190, 204),
                ));
            });
        });
        let whisper_action = draw_whisper_controls(ui, glow_col, whisper);
        return if matches!(whisper_action, LyricsUiAction::None) { action } else { whisper_action };
    }

    let Some(tl) = lyrics else {
        ui.vertical_centered(|ui| {
            ui.add_space(24.0);
            ui.label(txt_reg(
                tr("lyrics.not_found"),
                13.5,
                Color32::from_rgb(155, 160, 175),
            ));
            ui.add_space(12.0);
            match draw_whisper_controls(ui, glow_col, whisper) {
                LyricsUiAction::None => {}
                other => action = other,
            }
        });
        return action;
    };

    if tl.instrumental {
        ui.vertical_centered(|ui| {
            ui.add_space(30.0);
            ui.label(txt_bold(tr("lyrics.instrumental"), 18.0, accent));
        });
        return action;
    }

    if !tl.synced.is_empty() {
        let whisper_action = draw_whisper_controls(ui, glow_col, whisper);
        if !matches!(whisper_action, LyricsUiAction::None) {
            action = whisper_action;
        }
        let cursor = tl.playback_cursor(snap.position_secs, snap.duration_secs);
        let active_line_idx = match cursor {
            Some(LyricCursor::ActiveLine { idx, .. }) => Some(idx),
            Some(LyricCursor::InstrumentalBreak { prev_idx, .. }) => Some(prev_idx),
            _ => None,
        };
        let active_section_start = active_line_idx.and_then(|ai| {
            (0..=ai)
                .rev()
                .find(|&k| tl.synced[k].section.is_some())
        });
        // Track cursor slot transitions so we auto-scroll smoothly ONLY on line/break change (no mouse wheel fight!)
        let cursor_slot: i32 = match cursor {
            Some(LyricCursor::BeforeFirstLine { .. }) => -1,
            Some(LyricCursor::ActiveLine { idx, .. }) => (idx as i32) * 2,
            Some(LyricCursor::InstrumentalBreak { prev_idx, .. }) => (prev_idx as i32) * 2 + 1,
            None => -2,
        };
        let mem_id = Id::unique(("lyr_last_slot", track.id, compact));
        let prev_slot: Option<i32> = ui.ctx().data_mut(|d| d.get_temp::<i32>(mem_id));
        let slot_changed = prev_slot != Some(cursor_slot);
        if slot_changed {
            ui.ctx().data_mut(|d| d.insert_temp(mem_id, cursor_slot));
        }

        ScrollArea::vertical()
            .id_salt(("lyrics_scroll", track.id, compact))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(14.0);

                // Instrumental intro indicator (`♪ · · ·`) before first vocal line enters
                if let Some(LyricCursor::BeforeFirstLine {
                    secs_until_next,
                    intro_progress,
                    ..
                }) = cursor
                    && (secs_until_next >= 1.2 || intro_progress < 0.92)
                {
                    let r = draw_instrumental_break_pill(
                        ui,
                        intro_progress,
                        Some(secs_until_next),
                        glow_col,
                        compact,
                        loc("Intro", "Вступление"),
                    );
                    if slot_changed {
                        r.scroll_to_me(Some(Align::Center));
                    }
                    ui.add_space(8.0);
                }

                for (i, line) in tl.synced.iter().enumerate() {
                    if let Some(ref sec_label) = line.section {
                        let is_active_section = active_section_start == Some(i);
                        draw_section_header_badge(ui, sec_label, glow_col, is_active_section, compact);
                    }

                    let active_fills: Option<&[f32]> = match cursor {
                        Some(LyricCursor::ActiveLine {
                            idx,
                            ref word_fills,
                            ..
                        }) if idx == i => Some(word_fills.as_slice()),
                        _ => None,
                    };
                    let is_active = active_fills.is_some();
                    let is_past = match cursor {
                        Some(LyricCursor::BeforeFirstLine { .. }) | None => false,
                        Some(LyricCursor::ActiveLine { idx, .. }) => i < idx,
                        Some(LyricCursor::InstrumentalBreak { prev_idx, .. }) => i <= prev_idx,
                    };

                    // Smooth 0.24s Apple Music Sing activation curve per line
                    let act_t = if ultra_lite {
                        if is_active { 1.0 } else { 0.0 }
                    } else {
                        ui.ctx().animate_bool_with_time(
                            ui.scope_id().with(("lyr_act_anim", track.id, i)),
                            is_active,
                            0.24,
                        )
                    };

                    let base_sz = if compact { 13.5 } else { 16.5 };
                    let active_sz = if compact { 16.0 } else { 22.0 };
                    let font_sz = base_sz + (active_sz - base_sz) * act_t;

                    let card_alpha = (13.0 * act_t).round() as u8;
                    let stroke_alpha = (24.0 * act_t).round() as u8;

                    let resp = Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, card_alpha))
                        .stroke(if stroke_alpha > 0 {
                            Stroke::new(
                                1.0,
                                Color32::from_rgba_unmultiplied(255, 255, 255, stroke_alpha),
                            )
                        } else {
                            Stroke::NONE
                        })
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width((ui.available_width() - 10.0).max(120.0));
                            if let Some(fills) = active_fills {
                                let job = build_smooth_karaoke_job(
                                    &line.text,
                                    font_sz,
                                    fills,
                                    Color32::WHITE,
                                    glow_col,
                                );
                                ui.add(egui::Label::new(job).wrap().selectable(false));
                            } else {
                                let color = if is_past {
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 78)
                                } else {
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 142)
                                };
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&line.text)
                                            .font(font_medium(font_sz))
                                            .color(color),
                                    )
                                    .wrap()
                                    .selectable(false),
                                );
                            }
                        })
                        .response;

                    let clk = ui.interact(
                        resp.rect,
                        ui.scope_id().with(("lyr_line", i)),
                        Sense::click(),
                    );
                    if clk.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if clk.clicked() {
                        let target = (line.time_secs - tl.offset_secs).max(0.0);
                        audio.seek_seconds(target);
                    }
                    if is_active && slot_changed {
                        resp.scroll_to_me(Some(Align::Center));
                    }
                    ui.add_space(4.0);

                    // Inline Instrumental Break indicator (`♪ · · · Проигрыш`) right after finished line!
                    if let Some(LyricCursor::InstrumentalBreak {
                        prev_idx,
                        next_idx,
                        gap_progress,
                        secs_until_next,
                    }) = cursor
                        && prev_idx == i
                    {
                        let lbl = if next_idx.is_some() {
                            loc("Instrumental", "Проигрыш")
                        } else {
                            loc("Outro", "Кода / Бит")
                        };
                        let br_resp = draw_instrumental_break_pill(
                            ui,
                            gap_progress,
                            secs_until_next,
                            glow_col,
                            compact,
                            lbl,
                        );
                        if slot_changed {
                            br_resp.scroll_to_me(Some(Align::Center));
                        }
                        ui.add_space(6.0);
                    }
                }
                ui.add_space(44.0);
            });
    } else if let Some(ref plain) = tl.plain {
        // Unsynced plain text: keep lyrics visible even while Whisper runs in background!
        ScrollArea::vertical()
            .id_salt(("lyrics_plain_scroll", track.id, compact))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 10))
                    .stroke(Stroke::new(
                        1.0,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                    ))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - 8.0).max(160.0));
                        if !whisper.running {
                            ui.label(txt_med(
                                loc(
                                    "Unsynced lyrics (no timed LRC found for this track)",
                                    "Текст без таймкодов (синхронный LRC для этого трека не найден)",
                                ),
                                11.5,
                                Color32::from_rgb(160, 166, 180),
                            ));
                            ui.add_space(6.0);
                        }
                        match draw_whisper_controls(ui, glow_col, whisper) {
                            LyricsUiAction::None => {}
                            other => action = other,
                        }
                    });
                ui.add_space(12.0);
                for normalized_line in normalize_plain_lyrics_lines(plain) {
                    let trimmed = normalized_line.trim();
                    if trimmed.is_empty() {
                        ui.add_space(8.0);
                        continue;
                    }
                    if let Some(sec) = parse_section_header(trimmed) {
                        draw_section_header_badge(ui, &sec.label, glow_col, false, compact);
                    } else {
                        let sz = if compact { 13.5 } else { 16.0 };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(trimmed)
                                    .font(font_regular(sz))
                                    .color(Color32::from_rgba_unmultiplied(255, 255, 255, 224)),
                            )
                            .wrap(),
                        );
                        ui.add_space(3.0);
                    }
                }
                ui.add_space(32.0);
            });
    } else {
        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            ui.label(txt_reg(
                tr("lyrics.not_found"),
                14.0,
                Color32::from_rgb(160, 166, 180),
            ));
            ui.add_space(12.0);
            match draw_whisper_controls(ui, glow_col, whisper) {
                LyricsUiAction::None => {}
                other => action = other,
            }
        });
    }
    action
}

fn draw_section_header_badge(
    ui: &mut Ui,
    label: &str,
    accent: Color32,
    is_active: bool,
    compact: bool,
) {
    let kind = parse_section_header(&format!("[{label}]"))
        .map(|h| h.kind)
        .unwrap_or(LyricSectionKind::Other);
    let is_chorus = matches!(kind, LyricSectionKind::Chorus | LyricSectionKind::PreChorus);
    let (pill_bg, pill_stroke, text_col) = if is_active {
        (
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 44),
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 150),
            Color32::WHITE,
        )
    } else if is_chorus {
        (
            Color32::from_rgba_unmultiplied(255, 85, 0, 26),
            Color32::from_rgba_unmultiplied(255, 130, 72, 72),
            Color32::from_rgb(255, 156, 110),
        )
    } else if matches!(kind, LyricSectionKind::Verse) {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
            Color32::from_rgba_unmultiplied(255, 255, 255, 26),
            Color32::from_rgb(184, 192, 208),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(255, 255, 255, 9),
            Color32::from_rgba_unmultiplied(255, 255, 255, 18),
            Color32::from_rgb(154, 162, 178),
        )
    };

    ui.add_space(if compact { 6.0 } else { 10.0 });
    ui.horizontal(|ui| {
        Frame::new()
            .fill(pill_bg)
            .stroke(Stroke::new(1.0, pill_stroke))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(9, 3))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    if is_active || is_chorus {
                        let (dr, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
                        ui.painter().circle_filled(
                            dr.center(),
                            3.0,
                            if is_active { accent } else { Color32::from_rgb(255, 156, 110) },
                        );
                    }
                    ui.label(txt_semi(
                        label.to_uppercase(),
                        if compact { 10.0 } else { 10.8 },
                        text_col,
                    ));
                });
            });

        // Subtle horizontal hairline extending to the right edge
        let rem_w = (ui.available_width() - 12.0).max(0.0);
        if rem_w > 20.0 {
            let (line_r, _) = ui.allocate_exact_size(Vec2::new(rem_w, 12.0), Sense::hover());
            let line_col = if is_active {
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 64)
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 16)
            };
            ui.painter().line_segment(
                [
                    Pos2::new(line_r.left() + 6.0, line_r.center().y),
                    Pos2::new(line_r.right(), line_r.center().y),
                ],
                Stroke::new(1.0, line_col),
            );
        }
    });
    ui.add_space(4.0);
}

fn draw_whisper_controls(
    ui: &mut Ui,
    accent: Color32,
    whisper: &WhisperPanelState,
) -> LyricsUiAction {
    if whisper.running {
        let mut act = LyricsUiAction::None;
        let label = whisper
            .progress
            .as_ref()
            .map(|p| p.label.as_str())
            .unwrap_or_else(|| {
                loc(
                    "Generating local timestamps (Whisper)...",
                    "Генерация таймкодов локально (Whisper)...",
                )
            });
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(4.0);
                ui.label(txt_med(label, 12.0, Color32::WHITE));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill_btn(
                        ui,
                        "lyr_whisper_cancel",
                        loc("Cancel", "Отмена"),
                        None,
                        Vec2::new(76.0, 24.0),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                        Color32::WHITE,
                        None,
                        6.0,
                    )
                    .clicked()
                    {
                        act = LyricsUiAction::CancelLocalWhisper;
                    }
                });
            });
            ui.add_space(6.0);
            let bar_w = (ui.available_width() - 4.0).max(120.0);
            let (bar_r, _) = ui.allocate_exact_size(Vec2::new(bar_w, 4.0), Sense::hover());
            ui.painter().rect_filled(
                bar_r,
                CornerRadius::same(2),
                Color32::from_rgba_unmultiplied(255, 255, 255, 22),
            );
            if let Some(frac) = whisper.progress.as_ref().and_then(|p| p.fraction) {
                let fill_w = (bar_r.width() * frac.clamp(0.02, 1.0)).max(6.0);
                ui.painter().rect_filled(
                    Rect::from_min_size(bar_r.min, Vec2::new(fill_w, bar_r.height())),
                    CornerRadius::same(2),
                    accent,
                );
            } else {
                let t = ui.input(|i| i.time) as f32;
                let seg_w = bar_r.width() * 0.28;
                let phase = (t * 0.85).fract();
                let x0 = bar_r.left() + (bar_r.width() - seg_w) * phase;
                ui.painter().rect_filled(
                    Rect::from_min_size(Pos2::new(x0, bar_r.top()), Vec2::new(seg_w, bar_r.height())),
                    CornerRadius::same(2),
                    accent,
                );
                let profile = ui.ctx().data(|data| {
                    data.get_temp::<crate::state::PerformanceProfile>(Id::unique("performance_profile"))
                });
                let delay = if profile == Some(crate::state::PerformanceProfile::UltraLite) { 100 } else { 24 };
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(delay));
            }
        });
        return act;
    }

    let mut act = LyricsUiAction::None;
    let bg = if accent == Color32::WHITE {
        SC_ORANGE
    } else {
        accent
    };
    let Some(error) = &whisper.error else {
        return act;
    };
    ui.label(txt_reg(
        format!("Whisper: {error}"),
        11.5,
        Color32::from_rgb(255, 151, 147),
    ));
    ui.add_space(6.0);
    if pill_btn(
        ui,
        "lyr_whisper_gen",
        loc("Retry synchronization", "Повторить синхронизацию"),
        Some(Icon::Sparkles),
        Vec2::new(305.0, 32.0),
        bg,
        bg,
        contrast_fg(bg),
        None,
        9.0,
    )
    .on_hover_text(loc(
        "Runs local whisper.cpp transcription/alignment and caches the timed LRC in SQLite.",
        "Локально запускает whisper.cpp для расстановки таймкодов по вокалу и сохраняет результат в локальный кэш БД.",
    ))
    .clicked()
    {
        act = LyricsUiAction::GenerateLocalWhisper;
    }
    act
}

/// Animated Apple-Music-Sing style `♪  • • •  Проигрыш` indicator during pure instrumental sections.
fn draw_instrumental_break_pill(
    ui: &mut Ui,
    progress: f32,
    secs_until_next: Option<f64>,
    glow_col: Color32,
    compact: bool,
    title: &str,
) -> egui::Response {
    let t = ui.input(|i| i.time) as f32;
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 11))
        .stroke(Stroke::new(
            1.0,
            Color32::from_rgba_unmultiplied(glow_col.r(), glow_col.g(), glow_col.b(), 65),
        ))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::symmetric(14, if compact { 6 } else { 9 }))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                // Three smoothly breathing musical dots
                let (dots_r, _) = ui.allocate_exact_size(Vec2::new(42.0, 18.0), Sense::hover());
                for d in 0..3 {
                    let phase = t * 3.4 - d as f32 * 0.75;
                    let pulse = (phase.sin() * 0.5 + 0.5).clamp(0.0, 1.0);
                    let radius = 3.2 + 2.1 * pulse;
                    let alpha = (95.0 + 160.0 * pulse) as u8;
                    let cx = dots_r.left() + 7.0 + d as f32 * 13.0;
                    ui.painter().circle_filled(
                        Pos2::new(cx, dots_r.center().y),
                        radius,
                        Color32::from_rgba_unmultiplied(glow_col.r(), glow_col.g(), glow_col.b(), alpha),
                    );
                }

                let rem_str = match secs_until_next {
                    Some(s) if s >= 1.0 => format!("♪ {title} · {:.0}с", s.ceil()),
                    _ => format!("♪ {title}"),
                };
                ui.label(txt_semi(
                    rem_str,
                    if compact { 12.0 } else { 13.5 },
                    Color32::WHITE,
                ));

                ui.add_space(8.0);
                let bar_w = (ui.available_width() - 12.0).clamp(48.0, 160.0);
                let (bar_r, _) = ui.allocate_exact_size(Vec2::new(bar_w, 4.0), Sense::hover());
                ui.painter().rect_filled(
                    bar_r,
                    CornerRadius::same(2),
                    Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                );
                let fill_r = Rect::from_min_size(
                    bar_r.min,
                    Vec2::new(bar_r.width() * progress.clamp(0.0, 1.0), bar_r.height()),
                );
                ui.painter()
                    .rect_filled(fill_r, CornerRadius::same(2), glow_col);
            });
        })
        .response
}

/// Builds a silky-smooth per-character & per-word karaoke `LayoutJob`:
/// - Uniform `font_bold` across the entire line (zero horizontal glyph-width twitching!).
/// - Smooth character-level color sweep (`upcoming dim` -> `glowing accent` -> `pure white`)
///   with soft highlight glow on the word currently being sung!
pub fn build_smooth_karaoke_job(
    line: &str,
    font_size: f32,
    word_fills: &[f32],
    sung_color: Color32,
    glow_color: Color32,
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let font = font_bold(font_size);
    let upcoming_color = Color32::from_rgba_unmultiplied(255, 255, 255, 92);

    let tokens: Vec<&str> = line.split_whitespace().collect();
    if tokens.is_empty() {
        return job;
    }

    for (wi, word) in tokens.iter().enumerate() {
        let fill = word_fills.get(wi).copied().unwrap_or(0.0).clamp(0.0, 1.0);
        let chars: Vec<char> = word.chars().collect();
        let n = chars.len().max(1) as f32;

        if fill <= 0.002 {
            // Upcoming word — crisp muted translucent white
            job.append(
                word,
                0.0,
                egui::TextFormat {
                    font_id: font.clone(),
                    color: upcoming_color,
                    ..Default::default()
                },
            );
        } else if fill >= 0.998 {
            // Fully sung word — pure bright white
            job.append(
                word,
                0.0,
                egui::TextFormat {
                    font_id: font.clone(),
                    color: sung_color,
                    ..Default::default()
                },
            );
        } else {
            // Apple Music Sing style smooth continuous per-character luminance + warm glow crest wave (zero harsh background boxes!)
            let sweep_pos = fill * (n + 1.8) - 0.9;
            let soft_crest = lerp_c32(glow_color, sung_color, 0.38);

            let mut buf = String::with_capacity(4);
            for (ci, ch) in chars.into_iter().enumerate() {
                buf.clear();
                buf.push(ch);
                let delta = sweep_pos - ci as f32;
                let char_col = if delta >= 1.4 {
                    sung_color
                } else if delta >= 0.0 {
                    let t = (delta / 1.4).clamp(0.0, 1.0);
                    let ease = t * t * (3.0 - 2.0 * t);
                    lerp_c32(soft_crest, sung_color, ease)
                } else if delta >= -1.6 {
                    let t = ((delta + 1.6) / 1.6).clamp(0.0, 1.0);
                    let ease = t * t * (3.0 - 2.0 * t);
                    lerp_c32(upcoming_color, soft_crest, ease)
                } else {
                    upcoming_color
                };

                job.append(
                    &buf,
                    0.0,
                    egui::TextFormat {
                        font_id: font.clone(),
                        color: char_col,
                        ..Default::default()
                    },
                );
            }
        }

        if wi + 1 < tokens.len() {
            job.append(
                " ",
                0.0,
                egui::TextFormat {
                    font_id: font.clone(),
                    color: upcoming_color,
                    ..Default::default()
                },
            );
        }
    }

    job
}

#[inline]
fn lerp_c32(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    Color32::from_rgba_unmultiplied(
        (a.r() as f32 * inv + b.r() as f32 * t).round() as u8,
        (a.g() as f32 * inv + b.g() as f32 * t).round() as u8,
        (a.b() as f32 * inv + b.b() as f32 * t).round() as u8,
        (a.a() as f32 * inv + b.a() as f32 * t).round() as u8,
    )
}

/// Fullscreen Zen / Visualizer Mode (`F11`): perfectly centered artwork + transport + spectrum + smooth karaoke!
#[allow(clippy::too_many_arguments)]
pub fn render_zen_fullscreen(
    root_ui: &mut Ui,
    ctx: &Context,
    snap: &PlaybackSnapshot,
    audio: &Arc<AudioEngine>,
    images: &mut ImageStore,
    lyrics: Option<&TrackLyrics>,
    lyrics_loading: bool,
    accent: Color32,
    game_mode: bool,
    zen_open: &mut bool,
    whisper: &WhisperPanelState,
    show_versions: &mut bool,
) -> LyricsUiAction {
    let mut lyr_action = LyricsUiAction::None;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        *zen_open = false;
        ctx.request_repaint();
        return lyr_action;
    }

    egui::CentralPanel::default()
        .frame(Frame::new().fill(Color32::from_rgb(8, 9, 13)))
        .show(root_ui, |ui| {
            let rect = ui.max_rect();
            let p = ui.painter();

            if !game_mode {
                let c1 = Pos2::new(rect.left() + rect.width() * 0.27, rect.center().y);
                draw_smooth_radial_glow(ctx, p, c1, 380.0, accent, 0.22);
            }

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.add_space(22.0);
                ui.label(txt_med(tr("nav.zen"), 13.0, Color32::from_rgb(175, 180, 195)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(22.0);
                    if pill_btn(
                        ui,
                        "zen_exit",
                        loc("Exit (Esc / F11)", "Выход (Esc / F11)"),
                        Some(Icon::Close),
                        Vec2::new(150.0, 30.0),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                        Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                        Color32::WHITE,
                        None,
                        15.0,
                    )
                    .clicked()
                    {
                        *zen_open = false;
                    }
                });
            });

            ui.add_space(16.0);

            let avail = ui.available_size();
            ui.horizontal_top(|ui| {
                ui.add_space(36.0);
                let left_w = (avail.x * 0.42).clamp(300.0, 500.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, (avail.y - 24.0).max(320.0)),
                    Layout::top_down(Align::Center),
                    |ui| {
                        ui.add_space(14.0);
                        let art_sz = (left_w - 64.0).clamp(220.0, 340.0);
                        let art_url = snap.current_track.as_ref().and_then(|t| t.best_artwork_url());
                        draw_artwork(ui, images, art_url.as_deref(), art_sz, 18.0, accent, false);

                        ui.add_space(18.0);
                        if let Some(ref trk) = snap.current_track {
                            ui.add(egui::Label::new(txt_bold(&trk.title, 21.0, Color32::WHITE)).truncate());
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(txt_reg(
                                    trk.user.display_name(),
                                    14.5,
                                    Color32::from_rgb(175, 182, 196),
                                ))
                                .truncate(),
                            );
                        }

                        ui.add_space(14.0);
                        if !game_mode {
                            let (spec_r, _) =
                                ui.allocate_exact_size(Vec2::new(art_sz, 44.0), Sense::hover());
                            let bars = 36usize;
                            let gap = 3.0;
                            let bw = ((spec_r.width() - gap * (bars as f32 - 1.0)) / bars as f32)
                                .max(2.0);
                            for i in 0..bars {
                                let idx = (i * snap.spectrum.len()) / bars;
                                let amp = snap.spectrum[idx].clamp(0.05, 1.0);
                                let h = amp * spec_r.height();
                                let x = spec_r.left() + i as f32 * (bw + gap);
                                let br = Rect::from_min_size(
                                    Pos2::new(x, spec_r.bottom() - h),
                                    Vec2::new(bw, h),
                                );
                                ui.painter().rect_filled(
                                    br,
                                    CornerRadius::same(2),
                                    Color32::from_rgba_unmultiplied(
                                        accent.r(),
                                        accent.g(),
                                        accent.b(),
                                        210,
                                    ),
                                );
                            }
                            ui.add_space(10.0);
                        }

                        ui.allocate_ui_with_layout(
                            Vec2::new(art_sz, 22.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.label(txt_med(
                                    format_time_secs(snap.position_secs),
                                    11.0,
                                    Color32::from_rgb(180, 184, 196),
                                ));
                                let bar_w = (art_sz - 84.0).max(80.0);
                                let prog = if snap.duration_secs > 0.1 {
                                    (snap.position_secs / snap.duration_secs).clamp(0.0, 1.0) as f32
                                } else {
                                    0.0
                                };
                                if let Some(sf) = crate::kit::sc_scrubber(
                                    ui,
                                    "zen_scrub",
                                    prog,
                                    snap.buffered_fraction,
                                    bar_w,
                                    if accent == Color32::WHITE { SC_ORANGE } else { accent },
                                ) {
                                    audio.seek_fraction(sf);
                                }
                                ui.label(txt_reg(
                                    format_time_secs(snap.duration_secs),
                                    11.0,
                                    Color32::from_rgb(142, 148, 162),
                                ));
                            },
                        );

                        ui.add_space(16.0);

                        let ctrl_w = 42.0 + 18.0 + 54.0 + 18.0 + 42.0;
                        ui.allocate_ui_with_layout(
                            Vec2::new(ctrl_w, 56.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 18.0;
                                if icon_btn(
                                    ui,
                                    "zen_prev",
                                    Icon::SkipBack,
                                    Vec2::splat(42.0),
                                    20.0,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                                    Color32::WHITE,
                                    Color32::WHITE,
                                    21.0,
                                )
                                .clicked()
                                {
                                    audio.prev_track();
                                }
                                let p_ic = if snap.state.is_active() {
                                    Icon::Pause
                                } else {
                                    Icon::Play
                                };
                                if icon_btn(
                                    ui,
                                    "zen_play",
                                    p_ic,
                                    Vec2::splat(54.0),
                                    24.0,
                                    Color32::WHITE,
                                    Color32::from_rgb(232, 232, 238),
                                    Color32::from_rgb(12, 12, 16),
                                    Color32::from_rgb(12, 12, 16),
                                    27.0,
                                )
                                .clicked()
                                {
                                    audio.toggle_play_pause();
                                }
                                if icon_btn(
                                    ui,
                                    "zen_next",
                                    Icon::SkipForward,
                                    Vec2::splat(42.0),
                                    20.0,
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                                    Color32::WHITE,
                                    Color32::WHITE,
                                    21.0,
                                )
                                .clicked()
                                {
                                    audio.next_track();
                                }
                            },
                        );
                    },
                );

                ui.add_space(32.0);
                let right_w = (ui.available_width() - 36.0).max(260.0);
                let right_h = (avail.y - 32.0).max(320.0);
                let right_pos = ui.next_widget_position();
                let right_rect = Rect::from_min_size(right_pos, Vec2::new(right_w, right_h));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(right_rect)
                        .layout(Layout::top_down(Align::Min)),
                    |ui| {
                        ui.set_clip_rect(ui.clip_rect().intersect(right_rect));
                        ui.set_max_width(right_w);
                        lyr_action = render_lyrics_panel(
                            ui,
                            snap,
                            audio,
                            lyrics,
                            lyrics_loading,
                            accent,
                            false,
                            whisper,
                            show_versions,
                        );
                    },
                );
            });
        });

    lyr_action
}
