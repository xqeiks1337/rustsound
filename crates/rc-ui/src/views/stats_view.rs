use crate::fonts::{font_bold, font_medium, txt_bold, txt_med, txt_reg};
use crate::i18n::{is_russian, loc, tr};
use crate::icons::Icon;
use crate::kit::{contrast_fg, pill_btn};
use crate::theme::SC_ORANGE;
use egui::{Color32, CornerRadius, Frame, Margin, ScrollArea, Stroke, Ui, Vec2};
use image::{Rgba, RgbaImage};
use rc_core::{StatsPeriod, StatsSummary, Storage};
use std::path::PathBuf;

#[derive(Default)]
pub struct StatsPageState {
    pub period_idx: usize,
    pub cached_summary: StatsSummary,
    pub last_refresh: Option<std::time::Instant>,
    pub export_status: Option<String>,
    cached_period: Option<StatsPeriod>,
    pending: Option<std::sync::mpsc::Receiver<(StatsPeriod, StatsSummary)>>,
}

impl StatsPageState {
    pub fn active_period(&self) -> StatsPeriod {
        match self.period_idx {
            0 => StatsPeriod::current_month(),
            1 => StatsPeriod::previous_month(),
            2 => StatsPeriod::current_year(),
            4 => StatsPeriod::last_seven_days(),
            _ => StatsPeriod::AllTime,
        }
    }

    pub fn refresh_if_needed(&mut self, storage: &std::sync::Arc<Storage>, force: bool) {
        use std::sync::mpsc;
        let period = self.active_period();
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((received, summary)) => {
                    self.pending = None;
                    if received == period {
                        self.cached_summary = summary;
                        self.cached_period = Some(received);
                        self.last_refresh = Some(std::time::Instant::now());
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => self.pending = None,
                Err(mpsc::TryRecvError::Empty) => return,
            }
        }
        let stale = self
            .last_refresh
            .is_none_or(|t| t.elapsed() > std::time::Duration::from_secs(15));
        if force || stale || self.cached_period != Some(period) {
            let storage = storage.clone();
            let (send, receive) = mpsc::channel();
            self.pending = Some(receive);
            std::thread::spawn(move || {
                let _ = send.send((period, period.read(&storage)));
            });
        }
    }
}

fn weekday_name(idx: u32) -> &'static str {
    if is_russian() {
        match idx {
            0 => "Понедельник",
            1 => "Вторник",
            2 => "Среда",
            3 => "Четверг",
            4 => "Пятница",
            5 => "Суббота",
            _ => "Воскресенье",
        }
    } else {
        match idx {
            0 => "Monday",
            1 => "Tuesday",
            2 => "Wednesday",
            3 => "Thursday",
            4 => "Friday",
            5 => "Saturday",
            _ => "Sunday",
        }
    }
}

/// Страница статистики в строгой палитре (чёрный / белый / оранжевый — никаких случайных радужных цветов!)
/// и с исправленной вертикальной вёрсткой списка «Топ треков» и «Топ артистов».
#[allow(clippy::too_many_arguments)]
pub fn render_stats_page(
    ui: &mut Ui,
    st: &mut StatsPageState,
    storage: &std::sync::Arc<Storage>,
    accent: Color32,
    surface: Color32,
    border: Color32,
    text_primary: Color32,
    text_secondary: Color32,
) {
    st.refresh_if_needed(storage, false);
    let ready = st.cached_period == Some(st.active_period());
    if !ready {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(100));
    }
    // Строгая фирменная палитра: белый + фирменный оранжевый (или пользовательский акцент, если кастомный)
    let brand_hi = if accent == Color32::WHITE {
        SC_ORANGE
    } else {
        accent
    };

    ScrollArea::vertical()
        .id_salt("stats_wrapped_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(txt_bold(tr("stats.title"), 26.0, text_primary));
                ui.add_space(16.0);
                if ready
                    && pill_btn(
                        ui,
                        "stats_export_png",
                        &tr("stats.export_png"),
                        Some(Icon::Download),
                        Vec2::new(190.0, 32.0),
                        brand_hi,
                        Color32::from_rgb(
                            brand_hi.r().saturating_add(16),
                            brand_hi.g().saturating_add(16),
                            brand_hi.b().saturating_add(16),
                        ),
                        contrast_fg(brand_hi),
                        None,
                        16.0,
                    )
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_file_name("rustsound_wrapped.png")
                        .add_filter("PNG Image", &["png"])
                        .save_file()
                {
                    let period_lbl = match st.period_idx {
                        0 => tr("stats.month"),
                        1 => tr("stats.prev_month"),
                        2 => tr("stats.year"),
                        4 => loc("Last 7 days", "Последние 7 дней").to_string(),
                        _ => tr("stats.all_time"),
                    };
                    match export_wrapped_card_png(&path, &period_lbl, &st.cached_summary, brand_hi)
                    {
                        Ok(()) => {
                            st.export_status =
                                Some(format!("{}: {}", loc("Saved", "Сохранено"), path.display()));
                        }
                        Err(e) => {
                            st.export_status = Some(format!("Export error: {e}"));
                        }
                    }
                }
            });

            if ui
                .add_enabled(ready, egui::Button::new(loc("Export CSV", "Экспорт CSV")))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .set_file_name("rustsound_stats.csv")
                    .add_filter("CSV", &["csv"])
                    .save_file()
            {
                st.export_status = Some(match export_stats_csv(&path, &st.cached_summary) {
                    Ok(()) => format!("{} {}", loc("Saved:", "Сохранено:"), path.display()),
                    Err(e) => format!("{} {e}", loc("Export error:", "Ошибка экспорта:")),
                });
            }
            if let Some(ref msg) = st.export_status {
                ui.add_space(4.0);
                ui.label(txt_reg(msg, 12.0, brand_hi));
            }

            ui.add_space(12.0);
            let tabs = [
                tr("stats.month"),
                tr("stats.prev_month"),
                tr("stats.year"),
                tr("stats.all_time"),
                loc("Last 7 days", "Последние 7 дней").to_string(),
            ];
            ui.horizontal_wrapped(|ui| {
                for (i, label) in tabs.iter().enumerate() {
                    let active = st.period_idx == i;
                    let bg = if active { Color32::WHITE } else { surface };
                    let fg = if active {
                        contrast_fg(bg)
                    } else {
                        text_primary
                    };
                    if pill_btn(
                        ui,
                        format!("stat_tab_{i}"),
                        label,
                        None,
                        Vec2::new(124.0, 30.0),
                        bg,
                        if active {
                            Color32::from_rgb(232, 232, 238)
                        } else {
                            Color32::from_rgba_unmultiplied(255, 255, 255, 26)
                        },
                        fg,
                        Some(border),
                        15.0,
                    )
                    .clicked()
                    {
                        st.period_idx = i;
                        st.refresh_if_needed(storage, true);
                    }
                }
            });
            if st.cached_period != Some(st.active_period()) {
                ui.spinner();
                ui.label(loc(
                    "Loading listening history…",
                    "Загружаем историю прослушиваний…",
                ));
                return;
            }

            ui.add_space(18.0);
            let s = &st.cached_summary;
            if s.total_plays == 0 {
                Frame::new()
                    .fill(surface)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(24))
                    .show(ui, |ui| {
                        ui.label(txt_med(tr("stats.empty"), 14.5, text_secondary));
                    });
                return;
            }

            ui.label(txt_med(format!(
                "{} · {} {} · {:.1} {}",
                loc("Listening summary", "Итоги прослушивания"), s.unique_tracks,
                loc("unique tracks", "уникальных треков"),
                s.total_minutes as f64 / s.total_plays as f64,
                loc("min per play", "мин за прослушивание")
            ), 14.0, text_secondary));
            ui.add_space(4.0);
            ui.label(txt_reg(
                loc(
                    "Counts all tracks played inside Rustsound (≥ 1 sec, checkpointed every 30 sec). Web history from soundcloud.com is not imported.",
                    "Считаются все треки, прослушанные внутри Rustsound (от 1 сек, сохранение каждые 30 сек). История с сайта soundcloud.com не подтягивается.",
                ),
                11.5,
                text_secondary,
            ));
            ui.add_space(10.0);
            // Hero Wrapped KPI Cards: строго чёрно-белая + оранжевый акцент (ни одного фиолетового/зелёного/красного!)
            let kpi_w = ((ui.available_width() - 36.0) / 4.0).clamp(160.0, 260.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(10.0, 10.0);
                let cards = [
                    (
                        format!("{}", s.total_minutes),
                        tr("stats.minutes"),
                        brand_hi,
                    ),
                    (
                        format!("{}", s.total_plays),
                        tr("stats.tracks_played"),
                        text_primary,
                    ),
                    (
                        format!("{}", s.unique_artists),
                        tr("stats.unique_artists"),
                        text_primary,
                    ),
                    (
                        format!("{} {}", s.longest_streak_days, loc("days", "дн.")),
                        tr("stats.streak"),
                        brand_hi,
                    ),
                ];
                for (val, cap, col) in cards {
                    Frame::new()
                        .fill(surface)
                        .stroke(Stroke::new(1.0, border))
                        .corner_radius(CornerRadius::same(14))
                        .inner_margin(Margin::symmetric(18, 14))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width((kpi_w - 36.0).max(120.0));
                                ui.label(egui::RichText::new(val).font(font_bold(26.0)).color(col));
                                ui.add_space(3.0);
                                ui.label(
                                    egui::RichText::new(cap)
                                        .font(font_medium(12.5))
                                        .color(text_secondary),
                                );
                            });
                        });
                }
            });

            ui.add_space(14.0);
            Frame::new()
                .fill(surface)
                .stroke(Stroke::new(1.0, border))
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(18, 12))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(txt_med(tr("stats.peak_time"), 13.5, text_secondary));
                        ui.add_space(12.0);
                        ui.label(txt_bold(
                            format!(
                                "{} · {:02}:00 — {:02}:00",
                                weekday_name(s.most_active_weekday),
                                s.most_active_hour,
                                (s.most_active_hour + 1) % 24
                            ),
                            14.5,
                            text_primary,
                        ));
                    });
                });

            ui.add_space(18.0);

            // Две колонки с явным `ui.vertical` внутри каждого Frame (исправляет вертикальный текст по 1 букве!)
            let col_w = ((ui.available_width() - 16.0) * 0.5).max(280.0);
            ui.horizontal_top(|ui| {
                Frame::new()
                    .fill(surface)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(18))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((col_w - 36.0).max(220.0));
                            ui.label(txt_bold(tr("stats.top_tracks"), 16.0, text_primary));
                            ui.add_space(12.0);
                            for (idx, trk) in s.top_tracks.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        Vec2::new(30.0, 20.0),
                                        egui::Label::new(
                                            egui::RichText::new(format!("#{}", idx + 1))
                                                .font(font_bold(14.5))
                                                .color(if idx == 0 {
                                                    brand_hi
                                                } else {
                                                    text_secondary
                                                }),
                                        ),
                                    );
                                    ui.add_space(6.0);
                                    ui.vertical(|ui| {
                                        ui.set_max_width((col_w - 86.0).max(150.0));
                                        ui.add(
                                            egui::Label::new(txt_med(
                                                &trk.title,
                                                13.5,
                                                text_primary,
                                            ))
                                            .truncate(),
                                        );
                                        ui.add(
                                            egui::Label::new(txt_reg(
                                                format!(
                                                    "{} · {}x ({} {})",
                                                    trk.artist,
                                                    trk.plays,
                                                    trk.total_minutes,
                                                    loc("min", "мин")
                                                ),
                                                11.5,
                                                text_secondary,
                                            ))
                                            .truncate(),
                                        );
                                    });
                                });
                                ui.add_space(9.0);
                            }
                        });
                    });

                ui.add_space(12.0);

                Frame::new()
                    .fill(surface)
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin::same(18))
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.set_width((col_w - 36.0).max(220.0));
                            ui.label(txt_bold(tr("stats.top_artists"), 16.0, text_primary));
                            ui.add_space(12.0);
                            let max_plays =
                                s.top_artists.first().map(|a| a.plays).unwrap_or(1).max(1);
                            for (idx, art) in s.top_artists.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        Vec2::new(30.0, 20.0),
                                        egui::Label::new(
                                            egui::RichText::new(format!("#{}", idx + 1))
                                                .font(font_bold(14.5))
                                                .color(if idx == 0 {
                                                    brand_hi
                                                } else {
                                                    text_secondary
                                                }),
                                        ),
                                    );
                                    ui.add_space(6.0);
                                    ui.add(
                                        egui::Label::new(txt_med(&art.artist, 13.5, text_primary))
                                            .truncate(),
                                    );
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(txt_reg(
                                                format!("{}x · {}m", art.plays, art.total_minutes),
                                                11.5,
                                                text_secondary,
                                            ));
                                        },
                                    );
                                });
                                ui.add_space(3.0);
                                let frac = (art.plays as f32 / max_plays as f32).clamp(0.08, 1.0);
                                let bar_w = ui.available_width().max(80.0);
                                let (bar_r, _) = ui.allocate_exact_size(
                                    Vec2::new(bar_w, 5.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(
                                    bar_r,
                                    CornerRadius::same(3),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 18),
                                );
                                let fill_r = egui::Rect::from_min_size(
                                    bar_r.min,
                                    Vec2::new(bar_r.width() * frac, 5.0),
                                );
                                ui.painter().rect_filled(
                                    fill_r,
                                    CornerRadius::same(3),
                                    if idx == 0 { brand_hi } else { Color32::WHITE },
                                );
                                ui.add_space(10.0);
                            }
                        });
                    });
            });
            ui.add_space(96.0);
        });
}

/// Renders a crisp 1080x1350 monochrome + orange Wrapped PNG card.
fn export_stats_csv(path: &std::path::Path, summary: &StatsSummary) -> std::io::Result<()> {
    use std::io::Write;

    fn cell(value: &str) -> String {
        let prefix = if value.trim_start().starts_with(['=', '+', '-', '@']) {
            "'"
        } else {
            ""
        };
        format!("\"{prefix}{}\"", value.replace('"', "\"\""))
    }

    let mut out = std::io::BufWriter::new(std::fs::File::create(path)?);
    write!(out, "\u{feff}type,title,artist,plays,minutes\r\n")?;
    writeln!(
        out,
        "total,,,{},{}\r",
        summary.total_plays, summary.total_minutes
    )?;
    for track in &summary.top_tracks {
        writeln!(
            out,
            "track,{},{},{},{}\r",
            cell(&track.title),
            cell(&track.artist),
            track.plays,
            track.total_minutes
        )?;
    }
    for artist in &summary.top_artists {
        writeln!(
            out,
            "artist,,{},{},{}\r",
            cell(&artist.artist),
            artist.plays,
            artist.total_minutes
        )?;
    }
    out.flush()
}

pub fn export_wrapped_card_png(
    path: &PathBuf,
    period_label: &str,
    stats: &StatsSummary,
    accent: Color32,
) -> anyhow::Result<()> {
    let w = 1080u32;
    let h = 1350u32;
    let mut img = RgbaImage::new(w, h);

    for y in 0..h {
        let fy = y as f32 / h as f32;
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let dx = fx - 0.5;
            let dy = fy - 0.22;
            let glow = (1.0 - (dx * dx + dy * dy).sqrt() * 1.55)
                .clamp(0.0, 1.0)
                .powf(2.0);
            let r = (10.0 + glow * (accent.r() as f32 * 0.25) + fy * 8.0).min(255.0) as u8;
            let g = (10.0 + glow * (accent.g() as f32 * 0.22) + fy * 8.0).min(255.0) as u8;
            let b = (12.0 + glow * (accent.b() as f32 * 0.20) + fy * 10.0).min(255.0) as u8;
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }

    let draw_rect = |im: &mut RgbaImage, rx: u32, ry: u32, rw: u32, rh: u32, col: Rgba<u8>| {
        for yy in ry..(ry + rh).min(h) {
            for xx in rx..(rx + rw).min(w) {
                let dst = im.get_pixel(xx, yy);
                let a = col[3] as f32 / 255.0;
                let blend = |s: u8, d: u8| ((s as f32 * a) + (d as f32 * (1.0 - a))) as u8;
                im.put_pixel(
                    xx,
                    yy,
                    Rgba([
                        blend(col[0], dst[0]),
                        blend(col[1], dst[1]),
                        blend(col[2], dst[2]),
                        255,
                    ]),
                );
            }
        }
    };

    // Orange -> White stripe
    for x in 80..380 {
        let t = ((x - 80) as f32 / 300.0).clamp(0.0, 1.0);
        let r = 255u8;
        let g = (85.0 + (255.0 - 85.0) * t) as u8;
        let b = (0.0 + 255.0 * t) as u8;
        draw_rect(&mut img, x, 92, 1, 8, Rgba([r, g, b, 255]));
    }

    draw_rect(&mut img, 80, 160, 440, 220, Rgba([255, 255, 255, 16]));
    draw_rect(&mut img, 560, 160, 440, 220, Rgba([255, 255, 255, 16]));
    draw_rect(&mut img, 80, 420, 920, 760, Rgba([255, 255, 255, 12]));

    let max_p = stats
        .top_artists
        .first()
        .map(|a| a.plays)
        .unwrap_or(1)
        .max(1);
    for (i, art) in stats.top_artists.iter().take(5).enumerate() {
        let bar_y = 520 + (i as u32) * 120;
        let bar_w = ((art.plays as f32 / max_p as f32) * 760.0).max(80.0) as u32;
        draw_rect(&mut img, 140, bar_y, 760, 26, Rgba([255, 255, 255, 20]));
        draw_rect(
            &mut img,
            140,
            bar_y,
            bar_w,
            26,
            if i == 0 {
                Rgba([255, 85, 0, 240])
            } else {
                Rgba([255, 255, 255, 220])
            },
        );
    }

    draw_bitmap_text(
        &mut img,
        80,
        56,
        "RUSTSOUND WRAPPED",
        4,
        Rgba([255, 255, 255, 255]),
    );
    draw_bitmap_text(
        &mut img,
        80,
        114,
        &period_label.to_ascii_uppercase(),
        3,
        Rgba([205, 208, 218, 230]),
    );
    draw_bitmap_text(
        &mut img,
        110,
        205,
        &format!("{} MIN", stats.total_minutes),
        6,
        Rgba([255, 85, 0, 255]),
    );
    draw_bitmap_text(
        &mut img,
        110,
        285,
        "LISTENED",
        3,
        Rgba([200, 205, 218, 220]),
    );
    draw_bitmap_text(
        &mut img,
        590,
        205,
        &format!("{} TRACKS", stats.total_plays),
        5,
        Rgba([255, 255, 255, 255]),
    );
    draw_bitmap_text(
        &mut img,
        590,
        285,
        &format!("STREAK {}D", stats.longest_streak_days),
        3,
        Rgba([255, 255, 255, 220]),
    );
    draw_bitmap_text(
        &mut img,
        140,
        455,
        "TOP ARTISTS",
        3,
        Rgba([255, 255, 255, 230]),
    );
    for (i, art) in stats.top_artists.iter().take(5).enumerate() {
        let ty = 492 + (i as u32) * 120;
        let line = format!(
            "#{} {} ({}X)",
            i + 1,
            art.artist.to_ascii_uppercase(),
            art.plays
        );
        draw_bitmap_text(
            &mut img,
            140,
            ty,
            &line.chars().take(32).collect::<String>(),
            2,
            Rgba([240, 242, 248, 240]),
        );
    }

    img.save(path)?;
    Ok(())
}

/// Generates a stylish monochrome + orange Share Track Card RGBA image ready for `Ctrl+V` clipboard paste!
pub fn render_share_track_card(
    title: &str,
    artist: &str,
    timestamp_str: &str,
    waveform: &[f32],
    progress_frac: f32,
    cover_bytes: Option<&[u8]>,
) -> RgbaImage {
    let w = 900u32;
    let h = 420u32;
    let mut img = RgbaImage::new(w, h);

    // Sleek dark obsidian gradient backdrop
    for y in 0..h {
        let fy = y as f32 / h as f32;
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let d = ((fx - 0.18).powi(2) + (fy - 0.5).powi(2)).sqrt();
            let glow = (1.0 - d * 1.4).clamp(0.0, 1.0).powf(2.0);
            let r = (12.0 + glow * 46.0) as u8;
            let g = (12.0 + glow * 20.0) as u8;
            let b = (15.0 + glow * 10.0) as u8;
            img.put_pixel(x, y, Rgba([r, g, b, 255]));
        }
    }

    // Subtle outer border
    for x in 0..w {
        img.put_pixel(x, 0, Rgba([46, 48, 56, 255]));
        img.put_pixel(x, h - 1, Rgba([46, 48, 56, 255]));
    }
    for y in 0..h {
        img.put_pixel(0, y, Rgba([46, 48, 56, 255]));
        img.put_pixel(w - 1, y, Rgba([46, 48, 56, 255]));
    }

    // Cover artwork on left (260x260)
    let art_x = 46u32;
    let art_y = 80u32;
    let art_sz = 260u32;
    if let Some(bytes) = cover_bytes {
        if let Ok(cover) = image::load_from_memory(bytes) {
            let resized = cover
                .resize_to_fill(art_sz, art_sz, image::imageops::FilterType::Lanczos3)
                .to_rgba8();
            for y in 0..art_sz {
                for x in 0..art_sz {
                    img.put_pixel(art_x + x, art_y + y, *resized.get_pixel(x, y));
                }
            }
        }
    } else {
        for y in art_y..art_y + art_sz {
            for x in art_x..art_x + art_sz {
                img.put_pixel(x, y, Rgba([28, 30, 36, 255]));
            }
        }
    }

    // Brand label + Title + Artist + Timestamp
    draw_bitmap_text(
        &mut img,
        344,
        86,
        "RUSTSOUND",
        3,
        Rgba([255, 255, 255, 255]),
    );
    draw_bitmap_text(
        &mut img,
        344,
        142,
        &title
            .to_ascii_uppercase()
            .chars()
            .take(26)
            .collect::<String>(),
        3,
        Rgba([255, 255, 255, 255]),
    );
    draw_bitmap_text(
        &mut img,
        344,
        186,
        &artist
            .to_ascii_uppercase()
            .chars()
            .take(32)
            .collect::<String>(),
        2,
        Rgba([170, 174, 188, 255]),
    );
    draw_bitmap_text(
        &mut img,
        344,
        222,
        &format!("AT {}", timestamp_str),
        2,
        Rgba([255, 85, 0, 255]),
    );

    // Waveform bars on bottom-right
    let wf_x = 344u32;
    let wf_y = 268u32;
    let wf_w = 508u32;
    let wf_h = 72u32;
    let bars = 64usize;
    let step = wf_w as f32 / bars as f32;
    for i in 0..bars {
        let amp = if waveform.is_empty() {
            0.25 + 0.55 * ((i as f32 * 0.45).sin().abs())
        } else {
            waveform[(i * waveform.len()) / bars].clamp(0.12, 1.0)
        };
        let bh = (amp * wf_h as f32).max(6.0) as u32;
        let bx = wf_x + (i as f32 * step) as u32;
        let by = wf_y + (wf_h - bh) / 2;
        let frac = i as f32 / bars as f32;
        let col = if frac <= progress_frac {
            Rgba([255, 85, 0, 255])
        } else {
            Rgba([255, 255, 255, 85])
        };
        for yy in by..by + bh {
            for xx in bx..(bx + 4).min(w - 1) {
                img.put_pixel(xx, yy, col);
            }
        }
    }

    img
}

/// Minimal 5x7 crisp bitmap font renderer for ASCII text on exported PNG cards.
fn draw_bitmap_text(img: &mut RgbaImage, x: u32, y: u32, text: &str, scale: u32, col: Rgba<u8>) {
    let mut cx = x;
    for ch in text.chars() {
        let glyph = ascii_5x7(ch);
        for (row_idx, &row_bits) in glyph.iter().enumerate() {
            for bit in 0..5u32 {
                if (row_bits >> (4 - bit)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + bit * scale + sx;
                            let py = y + row_idx as u32 * scale + sy;
                            if px < img.width() && py < img.height() {
                                img.put_pixel(px, py, col);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

fn ascii_5x7(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        '#' => [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '(' => [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02],
        ')' => [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        _ => [0x00; 7],
    }
}
