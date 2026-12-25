use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::state::{DataHub, NavPage, PerformanceProfile};
use crate::theme::{ClassicVariant, UiMode, UiThemeState};
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, CursorIcon, Frame, Id, Key, Layout,
    Margin, Order, ScrollArea, Sense, Stroke, TextEdit, Vec2,
};
use rc_audio::DspPreset;
use rc_core::Track;

#[derive(Default)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query: String,
    pub selected: usize,
    pub just_opened: bool,
}

impl CommandPaletteState {
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            self.query.clear();
            self.selected = 0;
            self.just_opened = true;
        }
    }
}

#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum PaletteCommand {
    PlayPause,
    NextTrack,
    PrevTrack,
    SetProfile(PerformanceProfile),
    ApplyDspPreset(DspPreset),
    ToggleDetachCapsule,
    ToggleDynamicIsland,
    ToggleWidgetsGhost,
    ToggleMiniPlayer,
    ToggleGameMode,
    ToggleDspDrawer,
    ClearRamCache,
    SetLoopA,
    SetLoopB,
    ClearAbLoop,
    Navigate(NavPage),
    SwitchThemeClassic(ClassicVariant),
    SwitchStudioPreset(usize),
    PlayTrack(Track),
}

struct PaletteEntry {
    title: String,
    category: &'static str,
    cmd: PaletteCommand,
}

pub fn render_command_palette(
    ctx: &Context,
    st: &mut CommandPaletteState,
    hub: &DataHub,
    theme: &UiThemeState,
    accent: Color32,
) -> Option<PaletteCommand> {
    if !st.open {
        return None;
    }

    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        st.open = false;
        return None;
    }

    let mut entries = build_static_entries(theme);
    let q = st.query.trim().to_lowercase();

    // Also search user's liked tracks when query has >= 2 chars
    if q.len() >= 2 {
        let mut seen = std::collections::HashSet::new();
        for tr in hub.likes.iter().take(400).chain(hub.history.iter()).chain(hub.reels_tracks.iter()) {
            if !seen.insert(tr.id) { continue; }
            if tr.title.to_lowercase().contains(&q)
                || tr.user.display_name().to_lowercase().contains(&q)
            {
                entries.push(PaletteEntry {
                    title: format!("{} — {}", tr.user.display_name(), tr.title),
                    category: loc("Track", "Трек"),
                    cmd: PaletteCommand::PlayTrack(tr.clone()),
                });
                if entries.len() > 60 {
                    break;
                }
            }
        }
    }

    let filtered: Vec<PaletteEntry> = if q.is_empty() {
        entries.into_iter().take(18).collect()
    } else {
        entries
            .into_iter()
            .filter(|e| {
                e.title.to_lowercase().contains(&q) || e.category.to_lowercase().contains(&q)
            })
            .take(24)
            .collect()
    };

    if filtered.is_empty() {
        st.selected = 0;
    } else if st.selected >= filtered.len() {
        st.selected = filtered.len() - 1;
    }

    let mut chosen: Option<PaletteCommand> = None;
    ctx.input(|i| {
        if i.key_pressed(Key::ArrowDown) && !filtered.is_empty() {
            st.selected = (st.selected + 1) % filtered.len();
        }
        if i.key_pressed(Key::ArrowUp) && !filtered.is_empty() {
            st.selected = if st.selected == 0 {
                filtered.len() - 1
            } else {
                st.selected - 1
            };
        }
        if i.key_pressed(Key::Enter) && !filtered.is_empty() {
            chosen = Some(filtered[st.selected].cmd.clone());
        }
    });

    // Dim backdrop
    let screen = ctx.content_rect();
    Area::new(Id::unique("cmd_palette_backdrop"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let r = ui.allocate_rect(screen, Sense::click());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(6, 7, 10, 165));
            if r.clicked() {
                st.open = false;
            }
        });

    Area::new(Id::unique("cmd_palette_box"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 96.0))
        .show(ctx, |ui| {
            Frame::new()
                .fill(Color32::from_rgb(16, 17, 23))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                ))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(560.0_f32.min(screen.width() - 40.0));
                    ui.horizontal(|ui| {
                        ui.label(txt_bold("⌘", 16.0, accent));
                        let te = ui.add(
                            TextEdit::singleline(&mut st.query)
                                .hint_text(loc(
                                    "Search commands, tracks, EQ, themes, profiles… (Esc to close)",
                                    "Команды, треки, EQ, темы, профили… (Esc — закрыть)",
                                ))
                                .frame(Frame::NONE)
                                .desired_width(ui.available_width() - 12.0),
                        );
                        if st.just_opened {
                            te.request_focus();
                            st.just_opened = false;
                        }
                    });

                    ui.add_space(8.0);
                    ui.separator();
                    ui.add_space(6.0);

                    ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
                        if filtered.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(16.0);
                                ui.label(txt_reg(
                                    loc("Nothing matched", "Ничего не найдено"),
                                    13.0,
                                    Color32::from_rgb(148, 154, 168),
                                ));
                                ui.add_space(16.0);
                            });
                        }
                        for (idx, item) in filtered.iter().enumerate() {
                            let active = idx == st.selected;
                            let bg = if active {
                                Color32::from_rgba_unmultiplied(
                                    accent.r(),
                                    accent.g(),
                                    accent.b(),
                                    36,
                                )
                            } else {
                                Color32::TRANSPARENT
                            };
                            let resp = Frame::new()
                                .fill(bg)
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(txt_semi(&item.title, 13.0, Color32::WHITE));
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                ui.label(txt_med(
                                                    item.category,
                                                    11.0,
                                                    if active {
                                                        accent
                                                    } else {
                                                        Color32::from_rgb(138, 144, 158)
                                                    },
                                                ));
                                            },
                                        );
                                    });
                                })
                                .response
                                .interact(Sense::click())
                                .on_hover_cursor(CursorIcon::PointingHand);
                            if resp.hovered() {
                                st.selected = idx;
                            }
                            if resp.clicked() {
                                chosen = Some(item.cmd.clone());
                            }
                        }
                    });
                });
        });

    if chosen.is_some() {
        st.open = false;
    }
    chosen
}

fn build_static_entries(theme: &UiThemeState) -> Vec<PaletteEntry> {
    let mut v = vec![
        PaletteEntry {
            title: loc("Play / Pause", "Пауза / Воспроизвести").to_string(),
            category: "Плеер",
            cmd: PaletteCommand::PlayPause,
        },
        PaletteEntry {
            title: loc("Next Track", "Следующий трек").to_string(),
            category: "Плеер",
            cmd: PaletteCommand::NextTrack,
        },
        PaletteEntry {
            title: loc("Previous Track", "Предыдущий трек").to_string(),
            category: "Плеер",
            cmd: PaletteCommand::PrevTrack,
        },
        PaletteEntry {
            title: "DSP: Slowed + Reverb (1-click)".to_string(),
            category: "EQ / DSP",
            cmd: PaletteCommand::ApplyDspPreset(DspPreset::SlowedReverb),
        },
        PaletteEntry {
            title: "DSP: Nightcore (1-click)".to_string(),
            category: "EQ / DSP",
            cmd: PaletteCommand::ApplyDspPreset(DspPreset::Nightcore),
        },
        PaletteEntry {
            title: "DSP: Bass Boost".to_string(),
            category: "EQ / DSP",
            cmd: PaletteCommand::ApplyDspPreset(DspPreset::BassBoost),
        },
        PaletteEntry {
            title: "DSP: Flat (Чистый звук)".to_string(),
            category: "EQ / DSP",
            cmd: PaletteCommand::ApplyDspPreset(DspPreset::Flat),
        },
        PaletteEntry {
            title: loc("Open Audio DSP / EQ Drawer", "Открыть панель DSP / EQ").to_string(),
            category: "EQ / DSP",
            cmd: PaletteCommand::ToggleDspDrawer,
        },
        PaletteEntry {
            title: "A-B Loop: Поставить точку A".to_string(),
            category: "Плеер",
            cmd: PaletteCommand::SetLoopA,
        },
        PaletteEntry {
            title: "A-B Loop: Поставить точку B".to_string(),
            category: "Плеер",
            cmd: PaletteCommand::SetLoopB,
        },
        PaletteEntry {
            title: "A-B Loop: Сбросить повтор".to_string(),
            category: "Плеер",
            cmd: PaletteCommand::ClearAbLoop,
        },
        PaletteEntry {
            title: loc(
                "Detach / Dock Player Capsule",
                "Открепить / Вернуть капсулу плеера",
            )
            .to_string(),
            category: "Окна",
            cmd: PaletteCommand::ToggleDetachCapsule,
        },
        PaletteEntry {
            title: "Dynamic Island (вкл/выкл)".to_string(),
            category: "Окна",
            cmd: PaletteCommand::ToggleDynamicIsland,
        },
        PaletteEntry {
            title: "Режим «Призрак» виджетов (Ctrl+Shift+T)".to_string(),
            category: "Окна",
            cmd: PaletteCommand::ToggleWidgetsGhost,
        },
        PaletteEntry {
            title: loc("Toggle Mini-Player (Ctrl+M)", "Мини-плеер (Ctrl+M)").to_string(),
            category: "Окна",
            cmd: PaletteCommand::ToggleMiniPlayer,
        },
        PaletteEntry {
            title: if cfg!(target_os = "windows") {
                "Профиль: Classic (60 FPS, DX12)"
            } else {
                "Профиль: Classic (60 FPS, GPU)"
            }
            .to_string(),
            category: "Произв.",
            cmd: PaletteCommand::SetProfile(PerformanceProfile::Classic),
        },
        PaletteEntry {
            title: "Профиль: Lite (слабый ПК, 30 FPS)".to_string(),
            category: "Произв.",
            cmd: PaletteCommand::SetProfile(PerformanceProfile::Lite),
        },
        PaletteEntry {
            title: "Профиль: Ultra-Lite (< 150 МБ RAM)".to_string(),
            category: "Произв.",
            cmd: PaletteCommand::SetProfile(PerformanceProfile::UltraLite),
        },
        PaletteEntry {
            title: "Очистить RAM-кэш текстур".to_string(),
            category: "Произв.",
            cmd: PaletteCommand::ClearRamCache,
        },
        PaletteEntry {
            title: "Игровой режим (Ctrl+G)".to_string(),
            category: "Произв.",
            cmd: PaletteCommand::ToggleGameMode,
        },
        PaletteEntry {
            title: "Тема: SoundCloud Classic Dark".to_string(),
            category: "Темы",
            cmd: PaletteCommand::SwitchThemeClassic(ClassicVariant::Dark),
        },
        PaletteEntry {
            title: "Тема: SoundCloud Classic Light".to_string(),
            category: "Темы",
            cmd: PaletteCommand::SwitchThemeClassic(ClassicVariant::Light),
        },
        PaletteEntry {
            title: "Перейти: Главная".to_string(),
            category: "Навигация",
            cmd: PaletteCommand::Navigate(NavPage::Home),
        },
        PaletteEntry {
            title: "Перейти: Медиатека".to_string(),
            category: "Навигация",
            cmd: PaletteCommand::Navigate(NavPage::Library),
        },
        PaletteEntry {
            title: "Перейти: Поиск".to_string(),
            category: "Навигация",
            cmd: PaletteCommand::Navigate(NavPage::Search),
        },
        PaletteEntry {
            title: "Рилсы · Discovery".to_string(),
            category: "Навигация",
            cmd: PaletteCommand::Navigate(NavPage::Reels),
        },
        PaletteEntry {
            title: "Статистика · Wrapped".to_string(),
            category: "Навигация",
            cmd: PaletteCommand::Navigate(NavPage::Stats),
        },
        PaletteEntry {
            title: "Перейти: Настройки".to_string(),
            category: "Навигация",
            cmd: PaletteCommand::Navigate(NavPage::Settings),
        },
    ];

    for (idx, pr) in theme.saved_presets.iter().enumerate() {
        v.push(PaletteEntry {
            title: format!("Пресет Studio: {}", pr.preset_name),
            category: "Темы",
            cmd: PaletteCommand::SwitchStudioPreset(idx),
        });
    }
    let _ = UiMode::CustomGlassStudio;
    v
}
