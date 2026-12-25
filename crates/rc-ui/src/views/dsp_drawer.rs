use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::{loc, tr};
use crate::icons::Icon;
use crate::kit::{contrast_fg, help_badge, icon_btn, pill_btn, sleek_slider, toggle_row_with_help};
use crate::theme::c32_with_alpha;
use egui::{
    Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, ScrollArea, Sense, Stroke, Ui,
    Vec2,
};
use rc_audio::{AudioEngine, DspConfig, DspPreset};
use rc_core::Storage;
use std::sync::Arc;

/// Пересобранная панель живого DSP (без кроссфейда, без наложения колонок, с `?`-подсказками и расширенной обработкой).
#[derive(Clone, Default)]
struct SavedSound {
    rows: Vec<(String, DspConfig)>,
    name: String,
    selected: Option<usize>,
    message: String,
}

fn sound_presets(ui: &mut Ui, storage: &Storage, cfg: &mut DspConfig) -> bool {
    const KEY: &str = "sound_presets_v1";
    let key = ui.scope_id().with(KEY);
    let mut state = ui.data_mut(|d| d.remove_temp::<SavedSound>(key)).unwrap_or_else(|| SavedSound {
        rows: storage.get_json(KEY).unwrap_or_default(),
        ..Default::default()
    });
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        let title = state.selected.and_then(|i| state.rows.get(i)).map(|r| r.0.as_str()).unwrap_or(loc("My presets","Мои пресеты"));
        egui::ComboBox::from_id_salt(KEY).selected_text(title).show_ui(ui, |ui| {
            for (i,(name,saved)) in state.rows.iter().enumerate() {
                if ui.selectable_label(state.selected == Some(i), name).clicked() {
                    state.selected = Some(i);
                    state.name = name.clone();
                    state.message.clear();
                    *cfg = saved.clone();
                    changed = true;
                }
            }
        });
        ui.add(egui::TextEdit::singleline(&mut state.name).hint_text(loc("Preset name","Название")).char_limit(48).desired_width(130.0));
        let name = state.name.trim().to_owned();
        let idx = state.rows.iter().position(|v| v.0 == name);
        let write = ui.add_enabled(!name.is_empty(), egui::Button::new(if idx.is_some() { loc("Update","Обновить") } else { loc("Save","Сохранить") })).clicked();
        let delete = ui.add_enabled(idx.is_some(),egui::Button::new(loc("Delete","Удалить"))).clicked();
        if write || delete {
            let mut rows = state.rows.clone();
            if delete {
                if let Some(i) = idx { rows.remove(i); }
            } else if let Some(i) = idx {
                rows[i].1 = cfg.clone();
            } else { rows.push((name,cfg.clone())); }
            if storage.set_json(KEY,&rows).is_ok() {
                state.selected = if delete { None } else { idx.or(Some(rows.len()-1)) };
                state.rows = rows;
                state.message = if delete { state.name.clear(); loc("Deleted","Удалено") } else { loc("Saved","Сохранено") }.to_string();
            } else { state.message = loc("Save failed","Ошибка сохранения").to_string(); }
        }
        ui.label(&state.message);
    });
    ui.horizontal_wrapped(|ui| {
        changed |= ui.checkbox(&mut cfg.auto_headroom, loc("Auto headroom", "Защита от перегруза")).changed();
        if cfg.auto_headroom { ui.label(format!("−{:.1} dB",cfg.headroom_db())); }
    });
    ui.data_mut(|d| d.insert_temp(key,state));
    changed
}

pub fn render_dsp_drawer(
    ui: &mut Ui,
    audio: &Arc<AudioEngine>,
    storage: &Arc<Storage>,
    accent: Color32,
    open: &mut bool,
) {
    let mut cfg: DspConfig = audio.dsp_config();
    let mut changed = false;
    let text_p = Color32::WHITE;
    let text_s = Color32::from_rgb(156, 160, 172);
    let chip_bg = Color32::from_rgba_unmultiplied(255, 255, 255, 14);
    let chip_hover = Color32::from_rgba_unmultiplied(255, 255, 255, 28);
    let card_bg = Color32::from_rgba_unmultiplied(255, 255, 255, 7);

    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(15, 16, 20, 250))
        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28)))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::symmetric(20, 16))
        .show(ui, |ui| {
            // Заголовок
            ui.horizontal(|ui| {
                ui.label(txt_bold(
                    loc(
                        "Audio Engine · EQ, Bass, Spatial & Effects",
                        "Аудио-движок · Эквалайзер, Бас, Пространство и Эффекты",
                    ),
                    15.5,
                    text_p,
                ));
                help_badge(
                    ui,
                    "dsp_main_help",
                    loc(
                        "Real-time 32-bit float DSP chain: Preamp -> 10-Band EQ -> Sub-Bass -> Treble -> Lo-Fi -> Stereo Width -> Reverb -> Compressor -> Normalization -> Volume -> Limiter.",
                        "Живая 32-bit обработка звука в реальном времени: Предусиление -> 10-полосный EQ -> Sub-Bass -> Воздух/Верха -> Lo-Fi -> Ширина стерео -> Реверберация -> Компрессор -> Мягкий лимитер без клиппинга.",
                    ),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_btn(
                        ui,
                        "dsp_close",
                        Icon::Close,
                        Vec2::splat(28.0),
                        14.0,
                        Color32::TRANSPARENT,
                        chip_hover,
                        text_s,
                        Color32::WHITE,
                        7.0,
                    )
                    .clicked()
                    {
                        *open = false;
                    }
                    if pill_btn(
                        ui,
                        "dsp_reset",
                        loc("Reset", "Сбросить"),
                        None,
                        Vec2::new(76.0, 26.0),
                        chip_bg,
                        chip_hover,
                        text_s,
                        None,
                        7.0,
                    )
                    .clicked()
                    {
                        cfg = DspConfig::from_preset(DspPreset::Flat);
                        changed = true;
                    }
                });
            });

            ui.add_space(10.0);

            // Пресеты (11 готовых звуковых профилей)
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                for preset in [
                    DspPreset::Flat,
                    DspPreset::BassBoost,
                    DspPreset::UltraBass,
                    DspPreset::PhonkHard,
                    DspPreset::SlowedReverb,
                    DspPreset::Nightcore,
                    DspPreset::Electronic,
                    DspPreset::VocalClarity,
                    DspPreset::LoFiWarm,
                    DspPreset::ClubHall,
                    DspPreset::NightDrive,
                ] {
                    let active = cfg.preset == preset;
                    let bg = if active { Color32::WHITE } else { chip_bg };
                    let fg = if active { contrast_fg(bg) } else { text_p };
                    if pill_btn(
                        ui,
                        ("dsp_pr", preset as u8),
                        preset.title(),
                        None,
                        Vec2::new(68.0, 27.0),
                        bg,
                        if active { Color32::from_rgb(230, 230, 236) } else { chip_hover },
                        fg,
                        None,
                        13.5,
                    )
                    .clicked()
                    {
                        cfg = DspConfig::from_preset(preset);
                        changed = true;
                    }
                }
            });

            ui.add_space(14.0);

            // Строго разделённая 2-колоночная сетка без переполнения и наложения!
            let total_w = ui.available_width().max(640.0);
            let gap = 14.0;
            let left_w = ((total_w - gap) * 0.46).max(310.0);
            let right_w = (total_w - gap - left_w).max(310.0);

            ScrollArea::vertical()
                .id_salt("dsp_drawer_scroll")
                .max_height(430.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    changed |= sound_presets(ui,storage,&mut cfg);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(loc("Reset EQ to", "Сброс EQ на"));
                        for count in [10,15,31] {
                            if ui.button(count.to_string()).clicked() {
                                cfg.set_band_count(count);
                                changed = true;
                            }
                        }
                    });
                    ui.collapsing("Equalizer APO · PK", |ui| {
                        let key = ui.scope_id().with("apo");
                        let mut text = ui.data_mut(|d| d.remove_temp::<String>(key)).unwrap_or_default();
                        ui.text_edit_multiline(&mut text);
                        if ui.button(loc("Apply", "Применить")).clicked() {
                            match cfg.import_apo(&text) {
                                Ok(()) => { changed = true; text.clear(); }
                                Err(msg) => { ui.colored_label(Color32::LIGHT_RED, msg); }
                            }
                        }
                        ui.data_mut(|d| d.insert_temp(key,text));
                    });
                    if cfg.extra_count > 0 {
                        ui.collapsing(format!("EQ · 11–{}",10+cfg.extra_count.min(21)), |ui| {
                            for [hz,gain,q] in cfg.extra_eq.iter_mut().take(cfg.extra_count) {
                                ui.horizontal_wrapped(|ui| {
                                    changed |= ui.add(egui::DragValue::new(hz).range(20.0..=20000.0).suffix(" Hz")).changed();
                                    changed |= ui.add(egui::Slider::new(gain,-12.0..=12.0).suffix(" dB")).changed();
                                    changed |= ui.add(egui::DragValue::new(q).range(0.3..=8.0).speed(0.01).prefix("Q ")).changed();
                                });
                            }
                        });
                    }
                    ui.collapsing(loc("Parametric EQ", "Параметрический EQ · частота и ширина полосы"), |ui| {
                        ui.label(loc("Lower Q widens the band", "Чем ниже Q, тем шире полоса. Двойной щелчок по графику сбрасывает усиление."));
                        let (rect,resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(),132.0),Sense::click_and_drag());
                        let p = ui.painter_at(rect);
                        p.rect_filled(rect,6.0,Color32::from_gray(21));
                        for j in 1..4 {
                            let y=rect.top()+rect.height()*j as f32/4.0;
                            p.line_segment([Pos2::new(rect.left(),y),Pos2::new(rect.right(),y)],Stroke::new(1.0,Color32::from_gray(57)));
                        }
                        let points: Vec<_> = (0..10).map(|i| Pos2::new(rect.left()+rect.width()*(cfg.eq_centers[i]/20.0).log10()/3.0,rect.center().y-cfg.eq_gains_db[i]*rect.height()/24.0)).collect();
                        let key = resp.id.with("active");
                        let mut band = ui.data(|d| d.get_temp::<usize>(key)).unwrap_or(0);
                        if resp.is_pointer_button_down_on() && ui.input(|i|i.pointer.primary_pressed()) && let Some(pos) = resp.interact_pointer_pos() {
                            band = (0..10).min_by(|&a,&b| points[a].distance(pos).total_cmp(&points[b].distance(pos))).unwrap_or(0);
                        }
                        let mut edit = false;
                        if resp.dragged() && let Some(pos) = resp.interact_pointer_pos() {
                            cfg.eq_centers[band] = 20.0*10f32.powf(3.0*((pos.x-rect.left())/rect.width()).clamp(0.0,1.0));
                            cfg.eq_gains_db[band] = ((rect.center().y-pos.y)*24.0/rect.height()).clamp(-12.0,12.0);
                            edit = true;
                        }
                        if resp.double_clicked() { cfg.eq_gains_db[band]=0.0; edit=true; }
                        for (i,pt) in points.iter().enumerate() {
                            p.line_segment([Pos2::new(pt.x,rect.center().y),*pt], Stroke::new(2.0,accent));
                            p.circle_filled(*pt,5.0,if i==band {Color32::WHITE} else {accent});
                        }
                        ui.horizontal_wrapped(|ui| {
                            for i in 0..10 { ui.selectable_value(&mut band,i,(i+1).to_string()); }
                        });
                        ui.data_mut(|d|d.insert_temp(key,band));
                        ui.horizontal_wrapped(|ui| {
                            edit |= ui.add(egui::Slider::new(&mut cfg.eq_centers[band],20.0..=20000.0).logarithmic(true).suffix(" Hz")).changed();
                            edit |= ui.add(egui::Slider::new(&mut cfg.eq_q[band],0.3..=8.0).text("Q")).changed();
                            edit |= ui.add(egui::Slider::new(&mut cfg.eq_gains_db[band],-12.0..=12.0).suffix(" dB")).changed();
                        });
                        if edit { cfg.eq_enabled=true; cfg.preset=DspPreset::Custom; changed=true; }
                    });
                    ui.add_space(8.0);
                    ui.horizontal_top(|ui| {
                        // ЛЕВАЯ КОЛОНКА: 10-полосный EQ + Предусиление + Пространство
                        ui.vertical(|ui| {
                            ui.set_width(left_w);

                            Frame::new()
                                .fill(card_bg)
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(14))
                                .show(ui, |ui| {
                                    ui.set_width(left_w - 28.0);
                                    changed |= toggle_row_with_help(
                                        ui,
                                        "dsp_eq_on",
                                        loc("10-Band Equalizer", "10-полосный эквалайзер"),
                                        loc(
                                            "Fine-tune 10 frequency bands from 31 Hz sub-bass to 16 kHz air (-12..+12 dB).",
                                            "Точная настройка 10 частот от 31 Гц (глубокий бас) до 16 кГц (воздух и детализация), диапазон от -12 до +12 дБ.",
                                        ),
                                        &mut cfg.eq_enabled,
                                        accent,
                                        text_p,
                                    );
                                    ui.add_space(10.0);

                                    // Вычисляем точную ширину 10 слайдеров строго внутри контейнера (0% перекрытия!)
                                    let eq_w = ui.available_width().max(240.0);
                                    let band_gap = 4.0;
                                    let band_w = ((eq_w - band_gap * 9.0) / 10.0).max(18.0);
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = band_gap;
                                        for i in 0..10 {
                                            ui.allocate_ui_with_layout(
                                                Vec2::new(band_w, 150.0),
                                                Layout::top_down(Align::Center),
                                                |ui| {
                                                    let db_txt = format!("{:+.0}", cfg.eq_gains_db[i]);
                                                    ui.label(txt_reg(db_txt, 9.5, text_s));
                                                    if vertical_eq_fader(
                                                        ui,
                                                        ("eq_b", i),
                                                        band_w.min(22.0),
                                                        &mut cfg.eq_gains_db[i],
                                                        cfg.eq_enabled,
                                                        accent,
                                                    ) {
                                                        cfg.preset = DspPreset::Custom;
                                                        changed = true;
                                                    }
                                                    ui.add_space(2.0);
                                                    let hz = cfg.eq_centers[i];
                                                    let label = if hz >= 1000.0 { format!("{:.1}k",hz/1000.0) } else { format!("{hz:.0}") };
                                                    ui.label(txt_med(label, 9.5, text_s));
                                                },
                                            );
                                        }
                                    });
                                });

                            ui.add_space(10.0);

                            // Блок: Предусиление, Баланс, Ширина стерео и Моно
                            Frame::new()
                                .fill(card_bg)
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(14))
                                .show(ui, |ui| {
                                    ui.set_width(left_w - 28.0);
                                    ui.horizontal(|ui| {
                                        ui.label(txt_semi(
                                            loc("Spatial & Gain", "Пространство и Баланс"),
                                            13.0,
                                            text_p,
                                        ));
                                        help_badge(
                                            ui,
                                            "dsp_spatial_help",
                                            loc(
                                                "Controls stereo stage width, channel balance, mono downmix, and input preamp.",
                                                "Управление шириной сцены (Mid/Side), балансом L/R, моно-режимом и общим предусилением сигнала.",
                                            ),
                                        );
                                    });
                                    ui.add_space(8.0);

                                    let preamp_txt = format!("{:+.1} dB", cfg.preamp_db);
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_preamp",
                                        loc("Preamp", "Предусиление"),
                                        loc(
                                            "Boosts or attenuates overall signal before EQ (-12..+12 dB). Built-in soft limiter prevents harsh clipping.",
                                            "Усиливает или ослабляет сигнал до эквалайзера (-12..+12 дБ). Встроенный мягкий лимитер защищает от хрипов.",
                                        ),
                                        &mut cfg.preamp_db,
                                        -12.0..=12.0,
                                        preamp_txt,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    let width_txt = format!("{}%", (cfg.stereo_width * 100.0).round() as u32);
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_width",
                                        loc("Stereo Width", "Ширина стерео"),
                                        loc(
                                            "Mid/Side stage expander: 100% is original, >100% widens headphones stage, 0% is mono.",
                                            "Расширитель сцены Mid/Side: 100% — оригинал, 120–160% — шире объём в наушниках, 0% — моно.",
                                        ),
                                        &mut cfg.stereo_width,
                                        0.0..=1.8,
                                        width_txt,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    let bal_txt = if cfg.balance.abs() < 0.03 {
                                        "C".to_string()
                                    } else if cfg.balance < 0.0 {
                                        format!("L{:.0}%", -cfg.balance * 100.0)
                                    } else {
                                        format!("R{:.0}%", cfg.balance * 100.0)
                                    };
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_balance",
                                        loc("L / R Balance", "Баланс L / R"),
                                        loc(
                                            "Shifts loudness between left and right ears.",
                                            "Смещает баланс громкости между левым и правым каналом.",
                                        ),
                                        &mut cfg.balance,
                                        -1.0..=1.0,
                                        bal_txt,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    ui.add_space(4.0);
                                    if toggle_row_with_help(
                                        ui,
                                        "dsp_mono",
                                        loc("Mono Downmix", "Моно-режим"),
                                        loc(
                                            "Combines left and right channels equally — useful when listening with one earbud.",
                                            "Смешивает левый и правый каналы в один — удобно при прослушивании в одном наушнике.",
                                        ),
                                        &mut cfg.mono_mode,
                                        accent,
                                        text_p,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }
                                });
                        });

                        ui.add_space(gap);

                        // ПРАВАЯ КОЛОНКА: Бас, Верха, Скорость, Lo-Fi, Реверберация, Динамика (без кроссфейда!)
                        ui.vertical(|ui| {
                            ui.set_width(right_w);

                            Frame::new()
                                .fill(card_bg)
                                .corner_radius(CornerRadius::same(12))
                                .inner_margin(Margin::same(14))
                                .show(ui, |ui| {
                                    ui.set_width(right_w - 28.0);
                                    ui.label(txt_semi(
                                        loc("Tone, Speed & Reverb", "Тон, Скорость и Реверберация"),
                                        13.0,
                                        text_p,
                                    ));
                                    ui.add_space(8.0);

                                    let bass_txt = format!("+{:.1} dB", cfg.bass_boost_db);
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_bass",
                                        "Sub-Bass Boost",
                                        loc(
                                            "78 Hz low-shelf boost for deep punchy sub-bass without muddying vocals.",
                                            "Низкочастотный фильтр (78 Гц) для плотного глубокого саб-баса без замыливания вокала.",
                                        ),
                                        &mut cfg.bass_boost_db,
                                        0.0..=12.0,
                                        bass_txt,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    let treble_txt = format!("{:+.1} dB", cfg.treble_boost_db);
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_treble",
                                        loc("Treble / Air", "Чёткость / Верха"),
                                        loc(
                                            "8.5 kHz high-shelf filter adds crispness and sparkle (or softens harsh highs).",
                                            "Высокочастотный фильтр (8.5 кГц): добавляет кристальности и деталей или смягчает резкие верха.",
                                        ),
                                        &mut cfg.treble_boost_db,
                                        -6.0..=10.0,
                                        treble_txt,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    let speed_txt = format!("{:.2}x", cfg.speed);
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_speed",
                                        loc("Speed / Pitch", "Скорость / Питч"),
                                        loc(
                                            "Real-time Catmull-Rom playback speed (<1.0x Slowed, >1.0x Speed Up / Nightcore).",
                                            "Живая скорость воспроизведения с кубической интерполяцией (<1.0x Slowed, >1.0x Speed Up / Nightcore).",
                                        ),
                                        &mut cfg.speed,
                                        0.60..=1.45,
                                        speed_txt,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    let lofi_txt = format!("{}%", (cfg.lofi_warmth * 100.0).round() as u32);
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_lofi",
                                        loc("Lo-Fi Warmth", "Lo-Fi тепло"),
                                        loc(
                                            "Analog low-pass roll-off + gentle tube saturation for cozy late-night sound.",
                                            "Мягкий срез верхних частот + лёгкая аналоговая сатурация для тёплого винилового звучания.",
                                        ),
                                        &mut cfg.lofi_warmth,
                                        0.0..=1.0,
                                        lofi_txt,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    ui.add_space(8.0);
                                    if toggle_row_with_help(
                                        ui,
                                        "dsp_rev_on",
                                        loc("Stereo Reverb (Lush Hall)", "Стерео Реверберация (Lush Hall)"),
                                        loc(
                                            "Freeverb stereo hall algorithm — pair with 0.84x speed for instant Slowed + Reverb.",
                                            "Алгоритм объёмного стерео-зала: включи вместе со скоростью 0.84x для фирменного Slowed + Reverb.",
                                        ),
                                        &mut cfg.reverb_enabled,
                                        accent,
                                        text_p,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    if cfg.reverb_enabled {
                                        ui.add_space(4.0);
                                        let room_txt = format!("{}%", (cfg.reverb_room * 100.0) as u32);
                                        if dsp_slider_line(
                                            ui,
                                            "dsp_room",
                                            loc("Room Size", "Объём зала"),
                                            loc(
                                                "Controls reverb tail length (larger room = longer dreamy decay).",
                                                "Длина хвоста реверберации: чем выше значение, тем просторнее и глубже эхо.",
                                            ),
                                            &mut cfg.reverb_room,
                                            0.25..=0.94,
                                            room_txt,
                                            accent,
                                            text_p,
                                            text_s,
                                        ) {
                                            cfg.preset = DspPreset::Custom;
                                            changed = true;
                                        }
                                        let wet_txt = format!("{}%", (cfg.reverb_wet * 100.0) as u32);
                                        if dsp_slider_line(
                                            ui,
                                            "dsp_wet",
                                            loc("Reverb Mix (Wet)", "Уровень эха (Wet)"),
                                            loc(
                                                "Balance between dry original signal and wet reverb reflection.",
                                                "Сколько реверберации подмешивается к чистому звуку трека.",
                                            ),
                                            &mut cfg.reverb_wet,
                                            0.05..=0.75,
                                            wet_txt,
                                            accent,
                                            text_p,
                                            text_s,
                                        ) {
                                            cfg.preset = DspPreset::Custom;
                                            changed = true;
                                        }
                                    }

                                    ui.add_space(10.0);
                                    // Динамика и Авто-радио (больше НЕ заблокированы при выключенном Reverb!)
                                    if toggle_row_with_help(
                                        ui,
                                        "dsp_comp_sw",
                                        loc("Dynamic Punch Compressor", "Компрессор (Плотность)"),
                                        loc(
                                            "Evens out loud peaks and boosts quiet details for punchy Phonk / Electronic playback.",
                                            "Поджимает пики и вытягивает тихие детали — звук становится плотнее и качовее (идеально для Phonk/EDM).",
                                        ),
                                        &mut cfg.compressor_enabled,
                                        accent,
                                        text_p,
                                    ) {
                                        cfg.preset = DspPreset::Custom;
                                        changed = true;
                                    }

                                    if toggle_row_with_help(
                                        ui,
                                        "dsp_norm_sw",
                                        &tr("player.normalize"),
                                        loc(
                                            "EBU R128 / ReplayGain integrated loudness leveling so quiet and loud SoundCloud uploads play at the same target LUFS.",
                                            "Выравнивание громкости по EBU R128 (LUFS) с кэшем в БД, чтобы тихие и громкие треки звучали на одном уровне.",
                                        ),
                                        &mut cfg.normalize_loudness,
                                        accent,
                                        text_p,
                                    ) {
                                        changed = true;
                                    }
                                    if cfg.normalize_loudness {
                                        let lufs_lbl = if let Some(cur) = audio.current_track_lufs() {
                                            format!("{:.0} LUFS (трек {:.1})", cfg.target_lufs, cur)
                                        } else {
                                            format!("{:.0} LUFS", cfg.target_lufs)
                                        };
                                        if dsp_slider_line(
                                            ui,
                                            "dsp_target_lufs",
                                            loc("Target Loudness", "Целевая громкость"),
                                            loc(
                                                "Target integrated loudness (-14 LUFS is streaming standard; -16 softer, -11 louder).",
                                                "Целевой уровень громкости (-14 LUFS — стандарт стриминга; -16 мягче, -11 громче).",
                                            ),
                                            &mut cfg.target_lufs,
                                            -23.0..=-9.0,
                                            lufs_lbl,
                                            accent,
                                            text_p,
                                            text_s,
                                        ) {
                                            cfg.target_lufs = cfg.target_lufs.round();
                                            changed = true;
                                        }
                                    }

                                    let snap = audio.snapshot();
                                    let mut auto_rad = snap.auto_radio;
                                    if toggle_row_with_help(
                                        ui,
                                        "dsp_radio_sw",
                                        &tr("player.auto_radio"),
                                        loc(
                                            "Automatically queues related SoundCloud tracks when your current queue reaches the end.",
                                            "Когда очередь заканчивается, плеер автоматически подгружает похожие треки по стилю текущего.",
                                        ),
                                        &mut auto_rad,
                                        accent,
                                        text_p,
                                    ) {
                                        audio.set_auto_radio(auto_rad);
                                    }

                                    // Crossfade (0..12s), Silence Skip, WASAPI Exclusive, A-B Loop
                                    let xf_lbl = format!("{:.1} с", cfg.crossfade_secs);
                                    if dsp_slider_line(
                                        ui,
                                        "dsp_xfade",
                                        loc("Crossfade", "Кроссфейд"),
                                        loc(
                                            "Smooth fade-out and fade-in transition between tracks (0–12 seconds).",
                                            "Плавное затухание конца и нарастание следующего трека (0–12 сек).",
                                        ),
                                        &mut cfg.crossfade_secs,
                                        0.0..=12.0,
                                        xf_lbl,
                                        accent,
                                        text_p,
                                        text_s,
                                    ) {
                                        changed = true;
                                    }
                                    if toggle_row_with_help(
                                        ui,
                                        "dsp_skip_sil",
                                        loc("Silence Skip", "Пропуск тишины"),
                                        loc(
                                            "Automatically skips silent intros and outros (< -48 dBFS).",
                                            "Автоматически пропускает тишину в начале и конце трека (< -48 dBFS).",
                                        ),
                                        &mut cfg.skip_silence,
                                        accent,
                                        text_p,
                                    ) {
                                        changed = true;
                                    }
                                    if toggle_row_with_help(
                                        ui,
                                        "dsp_wasapi",
                                        if cfg!(target_os = "windows") {
                                            "WASAPI Exclusive"
                                        } else {
                                            loc("Exclusive Output (Windows only)", "Эксклюзивный вывод (только Windows)")
                                        },
                                        if cfg!(target_os = "windows") {
                                            loc(
                                                "Prefer low-latency exclusive audio output when available.",
                                                "Предпочитать эксклюзивный вывод WASAPI с минимальной задержкой (с авто-откатом).",
                                            )
                                        } else {
                                            loc(
                                                "Uses WASAPI Exclusive on Windows; PipeWire/PulseAudio/ALSA manage latency automatically on Linux.",
                                                "Использует WASAPI Exclusive на Windows; на Linux задержкой управляет PipeWire/PulseAudio/ALSA.",
                                            )
                                        },
                                        &mut cfg.wasapi_exclusive,
                                        accent,
                                        text_p,
                                    ) {
                                        changed = true;
                                    }

                                    ui.add_space(6.0);
                                    let (la, lb) = audio.ab_loop();
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(txt_med("A-B Loop:", 12.0, text_s));
                                        let a_lbl = la.map(|s| format!("A: {:.1}s", s)).unwrap_or_else(|| "Set A".to_string());
                                        let b_lbl = lb.map(|s| format!("B: {:.1}s", s)).unwrap_or_else(|| "Set B".to_string());
                                        if pill_btn(ui, "ab_set_a", &a_lbl, None, Vec2::new(66.0, 24.0), chip_bg, chip_hover, text_p, None, 6.0).clicked() {
                                            audio.set_loop_a(Some(snap.position_secs));
                                        }
                                        if pill_btn(ui, "ab_set_b", &b_lbl, None, Vec2::new(66.0, 24.0), chip_bg, chip_hover, text_p, None, 6.0).clicked() {
                                            audio.set_loop_b(Some(snap.position_secs));
                                        }
                                        if (la.is_some() || lb.is_some())
                                            && pill_btn(ui, "ab_clr", loc("Clear", "Сброс"), None, Vec2::new(58.0, 24.0), chip_bg, chip_hover, accent, None, 6.0).clicked()
                                        {
                                            audio.clear_ab_loop();
                                        }
                                        if snap.current_track.is_some()
                                            && pill_btn(ui, "ab_ringtone", loc("Ringtone .wav", "Рингтон .wav"), None, Vec2::new(98.0, 24.0), chip_bg, chip_hover, text_p, None, 6.0)
                                                .on_hover_text(loc(
                                                    "Export A-B slice (or 0..30s) as WAV ringtone",
                                                    "Сохранить отрезок A-B (или 0..30с) как WAV-рингтон",
                                                ))
                                                .clicked()
                                        {
                                            let s = la.unwrap_or(0.0);
                                            let e = lb.unwrap_or((s + 30.0).min(snap.duration_secs.max(s + 5.0)));
                                            if let Some(path) = rfd::FileDialog::new()
                                                .set_file_name("rustsound_ringtone.wav")
                                                .add_filter("WAV Audio", &["wav"])
                                                .save_file()
                                            {
                                                let _ = audio.export_ringtone_wav(s, e, path);
                                            }
                                        }
                                    });
                                });
                        });
                    });
                });
        });

    if changed {
        let _ = storage.set_json("dsp_config", &cfg);
        audio.update_dsp(cfg);
    }
}

fn vertical_eq_fader(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    width: f32,
    db: &mut f32,
    enabled: bool,
    accent: Color32,
) -> bool {
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(width.max(16.0), 112.0), Sense::click_and_drag());
    let mut changed = false;
    if enabled
        && (resp.clicked() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let norm = 1.0 - ((pos.y - rect.top()) / rect.height()).clamp(0.0, 1.0);
        *db = -12.0 + norm * 24.0;
        changed = true;
    }
    if enabled && resp.double_clicked() {
        *db = 0.0;
        changed = true;
    }
    let p = ui.painter();
    let cx = rect.center().x;
    let cy_zero = rect.center().y;
    p.rect_filled(
        Rect::from_min_max(
            Pos2::new(cx - 1.5, rect.top() + 4.0),
            Pos2::new(cx + 1.5, rect.bottom() - 4.0),
        ),
        CornerRadius::same(2),
        Color32::from_rgba_unmultiplied(255, 255, 255, 30),
    );
    // 0 dB tick mark
    p.line_segment(
        [Pos2::new(cx - 4.0, cy_zero), Pos2::new(cx + 4.0, cy_zero)],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
    );
    let norm = ((*db + 12.0) / 24.0).clamp(0.0, 1.0);
    let ky = rect.bottom() - 4.0 - norm * (rect.height() - 8.0);
    let col = if enabled {
        accent
    } else {
        Color32::from_rgb(100, 104, 115)
    };
    let y0 = ky.min(cy_zero);
    let y1 = ky.max(cy_zero);
    p.rect_filled(
        Rect::from_min_max(Pos2::new(cx - 2.0, y0), Pos2::new(cx + 2.0, y1)),
        CornerRadius::same(2),
        col,
    );
    if enabled && (resp.hovered() || resp.dragged()) {
        p.circle_filled(Pos2::new(cx, ky), 8.0, c32_with_alpha(accent, 48));
    }
    p.circle_filled(
        Pos2::new(cx, ky),
        4.8,
        if enabled { Color32::WHITE } else { col },
    );
    let _ = id_salt;
    changed
}

#[allow(clippy::too_many_arguments)]
fn dsp_slider_line(
    ui: &mut Ui,
    id: &str,
    label: &str,
    help: &str,
    val: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    val_text: String,
    accent: Color32,
    text_p: Color32,
    text_s: Color32,
) -> bool {
    ui.horizontal(|ui| {
        ui.label(txt_reg(label, 12.5, text_p));
        help_badge(ui, (id, "h"), help);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(txt_med(val_text, 11.5, text_s));
            sleek_slider(ui, id, val, range, 112.0, accent)
        })
        .inner
    })
    .inner
}
