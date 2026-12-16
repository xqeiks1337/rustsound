use crate::fonts::{font_medium, font_regular};
use crate::icons::draw_soundcloud_cloud;
use crate::images::ImageStore;
use crate::theme::{WaveStyle, c32_with_alpha};
use egui::{
    Color32, CornerRadius, CursorIcon, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    ViewportCommand,
};
use rc_audio::SPECTRUM_BARS;
use rc_core::TrackComment;

pub fn format_time_secs(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

pub fn format_time_ms(ms: u64) -> String {
    format_time_secs(ms as f64 / 1000.0)
}

pub fn format_compact_num(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

/// Отрисовывает обложку трека/плейлиста с чистым тонким 1px краем (как `--imageBorder-color` на soundcloud.com).
pub fn draw_artwork(
    ui: &mut Ui,
    images: &mut ImageStore,
    url: Option<&str>,
    size: f32,
    rounding: f32,
    accent: Color32,
    is_active_playing: bool,
) -> Rect {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    // Never request, decode, or pin offscreen covers into the GPU texture cache.
    if !ui.is_rect_visible(rect.expand(120.0)) {
        return rect;
    }
    let cr = CornerRadius::same(rounding.clamp(0.0, size * 0.5) as u8);

    if let Some(u) = url {
        if let Some(tex) = images.get_or_load(ui.ctx(), u) {
            egui::Image::from_texture(tex)
                .corner_radius(cr)
                .fit_to_exact_size(Vec2::splat(size))
                .paint_at(ui, rect);
        } else {
            paint_placeholder_cover(ui, rect, cr);
        }
    } else {
        paint_placeholder_cover(ui, rect, cr);
    }

    // Фирменная деликатная внутренняя рамка обложки (hsla(0,0%,100%,0.12))
    ui.painter().rect_stroke(
        rect,
        cr,
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 26)),
        StrokeKind::Inside,
    );

    if is_active_playing {
        let t = ui.input(|i| i.time) as f32;
        ui.painter()
            .rect_filled(rect, cr, Color32::from_black_alpha(105));
        let bar_w = (size * 0.065).clamp(2.5, 4.5);
        let gap = bar_w * 0.75;
        let total_w = bar_w * 3.0 + gap * 2.0;
        let base_x = rect.center().x - total_w * 0.5;
        let bottom_y = rect.center().y + size * 0.14;
        for b in 0..3 {
            let h = size * (0.10 + 0.18 * ((t * 6.2 + b as f32 * 1.9).sin() * 0.5 + 0.5));
            let br = Rect::from_min_max(
                Pos2::new(base_x + b as f32 * (bar_w + gap), bottom_y - h),
                Pos2::new(base_x + b as f32 * (bar_w + gap) + bar_w, bottom_y),
            );
            ui.painter().rect_filled(br, CornerRadius::same(1), accent);
        }
    }

    rect
}

fn paint_placeholder_cover(ui: &mut Ui, rect: Rect, cr: CornerRadius) {
    ui.painter()
        .rect_filled(rect, cr, Color32::from_rgb(32, 32, 36));
    let cloud_rect = Rect::from_center_size(
        rect.center(),
        Vec2::new(rect.width() * 0.44, rect.height() * 0.25),
    );
    draw_soundcloud_cloud(
        ui.painter(),
        cloud_rect,
        Color32::from_rgba_unmultiplied(255, 255, 255, 55),
    );
}

pub struct WaveformParams<'a> {
    pub id_salt: u64,
    pub peaks: Option<&'a [f32]>,
    pub spectrum: &'a [f32; SPECTRUM_BARS],
    pub progress: f32,
    pub buffered: f32,
    pub duration_ms: u64,
    pub style: WaveStyle,
    pub accent: Color32,
    pub unplayed: Color32,
    pub glow: f32,
    pub comments: Option<&'a [TrackComment]>,
    pub show_comments: bool,
    pub show_time_badges: bool,
    pub is_playing_this: bool,
}

/// Интерактивная звуковая волна SoundCloud (1-в-1 к сайту: оранжево-белая с отражением,
/// чёрными `#121212` плашками времени и круглыми метками комментариев).
pub fn draw_interactive_waveform(ui: &mut Ui, size: Vec2, p: WaveformParams<'_>) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click_and_drag());
    if resp.hovered() || resp.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }

    let mut sought = None;
    if (resp.clicked() || resp.dragged())
        && rect.width() > 4.0
        && let Some(pos) = resp.interact_pointer_pos()
    {
        sought = Some(((pos.x - rect.left()) / rect.width()).clamp(0.0, 0.999));
    }

    let hover_frac = resp
        .hover_pos()
        .map(|pos| ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0));

    let painter = ui.painter_at(rect);
    let fallback_peaks = generated_pseudo_peaks(p.id_salt, 128);
    let peaks = p.peaks.filter(|data| !data.is_empty()).unwrap_or(&fallback_peaks);
    // Keep the beat map stationary, animate only the advancing playhead.
    let pulse = if p.is_playing_this && ui.is_rect_visible(rect) && ui.style().animation_time > 0.0 {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        0.13 + 0.09 * (ui.input(|i| i.time) as f32 * 6.0).sin()
    } else { 0.0 };

    match p.style {
        WaveStyle::ClassicBars => {
            // Точный рендер волны с живого soundcloud.com: плотные тонкие бары 2px + 1px зазор,
            // верхние 68% яркие (#FF5500 / #FFFFFF), нижние 28% приглушённое отражение
            let baseline_y = rect.top() + rect.height() * 0.68;
            let max_up = rect.height() * 0.64;
            let max_down = rect.height() * 0.27;
            let bars = (rect.width() / 3.0).floor().clamp(36.0, 210.0) as usize;
            let step_x = rect.width() / bars as f32;
            let bar_w = (step_x - 1.0).max(1.4);

            for i in 0..bars {
                let t = i as f32 / bars as f32;
                let pk_idx = ((t * peaks.len() as f32) as usize).min(peaks.len().saturating_sub(1));
                let near = (1.0 - (t - p.progress).abs() * 18.0).max(0.0);
                let amp = (peaks[pk_idx] * (1.0 + pulse * near)).clamp(0.07, 1.0);

                let played = t <= p.progress;
                let hovered = hover_frac
                    .map(|hf| {
                        (t > p.progress && t <= hf)
                            || (t <= p.progress && t >= hf && p.is_playing_this)
                    })
                    .unwrap_or(false);

                let top_col = if played {
                    p.accent
                } else if hovered {
                    c32_with_alpha(p.accent, 185)
                } else {
                    p.unplayed
                };

                let bot_col = c32_with_alpha(top_col, (top_col.a() as f32 * 0.45) as u8);
                let x0 = rect.left() + i as f32 * step_x;
                let up_rect = Rect::from_min_max(
                    Pos2::new(x0, baseline_y - amp * max_up),
                    Pos2::new(x0 + bar_w, baseline_y - 0.8),
                );
                let down_rect = Rect::from_min_max(
                    Pos2::new(x0, baseline_y + 1.0),
                    Pos2::new(x0 + bar_w, baseline_y + 1.0 + amp * max_down),
                );
                painter.rect_filled(up_rect, CornerRadius::ZERO, top_col);
                painter.rect_filled(down_rect, CornerRadius::ZERO, bot_col);
            }

            // Фирменные мини-бейджи времени `#121212` прямо на линии волны (как на скриншоте!)
            if p.show_time_badges && p.duration_ms > 0 {
                let cur_ms = (p.progress as f64 * p.duration_ms as f64) as u64;
                if p.is_playing_this || p.progress > 0.005 {
                    draw_wave_time_pill(
                        &painter,
                        Pos2::new(rect.left(), baseline_y - 14.0),
                        &format_time_ms(cur_ms),
                        p.accent,
                    );
                }
                let dur_str = format_time_ms(p.duration_ms);
                let dur_w = dur_str.len() as f32 * 6.0 + 10.0;
                draw_wave_time_pill(
                    &painter,
                    Pos2::new(rect.right() - dur_w, baseline_y - 14.0),
                    &dur_str,
                    Color32::from_rgb(200, 200, 205),
                );
            }
        }
        WaveStyle::MirroredBars => {
            let cy = rect.center().y;
            let half_h = rect.height() * 0.44;
            let bars = (rect.width() / 4.0).floor().clamp(28.0, 140.0) as usize;
            let step_x = rect.width() / bars as f32;
            let bar_w = (step_x * 0.62).max(1.8);
            for i in 0..bars {
                let t = i as f32 / bars as f32;
                let pk_idx = ((t * peaks.len() as f32) as usize).min(peaks.len().saturating_sub(1));
                let amp = peaks[pk_idx].clamp(0.08, 1.0);
                let col = if t <= p.progress {
                    p.accent
                } else if hover_frac.map(|hf| t <= hf).unwrap_or(false) {
                    c32_with_alpha(p.accent, 145)
                } else {
                    p.unplayed
                };
                let x0 = rect.left() + i as f32 * step_x;
                let r = Rect::from_min_max(
                    Pos2::new(x0, cy - amp * half_h),
                    Pos2::new(x0 + bar_w, cy + amp * half_h),
                );
                painter.rect_filled(r, CornerRadius::same(2), col);
            }
        }
        WaveStyle::NeonCurve => {
            let cy = rect.center().y;
            let half_h = rect.height() * 0.42;
            let pts_count = 72usize;
            let mut upper = Vec::with_capacity(pts_count);
            for i in 0..pts_count {
                let t = i as f32 / (pts_count - 1) as f32;
                let pk_idx = ((t * peaks.len() as f32) as usize).min(peaks.len().saturating_sub(1));
                let amp = peaks[pk_idx].clamp(0.06, 1.0);
                let x = rect.left() + t * rect.width();
                upper.push(Pos2::new(x, cy - amp * half_h));
            }
            painter.add(egui::Shape::line(
                upper.clone(),
                Stroke::new(1.5, p.unplayed),
            ));
            let split = ((p.progress * pts_count as f32).ceil() as usize).clamp(0, pts_count);
            if split >= 2 {
                if p.glow > 0.1 {
                    painter.add(egui::Shape::line(
                        upper[..split].to_vec(),
                        Stroke::new(4.5, c32_with_alpha(p.accent, (p.glow * 55.0) as u8)),
                    ));
                }
                painter.add(egui::Shape::line(
                    upper[..split].to_vec(),
                    Stroke::new(2.2, p.accent),
                ));
            }
        }
        WaveStyle::LiveFftSpectrum => {
            let bottom = rect.bottom() - 2.0;
            let max_h = rect.height() * 0.86;
            let step_x = rect.width() / SPECTRUM_BARS as f32;
            let bar_w = (step_x * 0.64).max(2.0);
            for i in 0..SPECTRUM_BARS {
                let t = i as f32 / SPECTRUM_BARS as f32;
                let amp = if p.is_playing_this {
                    p.spectrum[i].clamp(0.05, 1.0)
                } else {
                    let pk_idx =
                        ((t * peaks.len() as f32) as usize).min(peaks.len().saturating_sub(1));
                    peaks[pk_idx] * 0.50
                };
                let col = if t <= p.progress {
                    p.accent
                } else {
                    c32_with_alpha(p.unplayed, 130)
                };
                let x0 = rect.left() + i as f32 * step_x;
                painter.rect_filled(
                    Rect::from_min_max(
                        Pos2::new(x0, bottom - amp * max_h),
                        Pos2::new(x0 + bar_w, bottom),
                    ),
                    CornerRadius::same(2),
                    col,
                );
            }
        }
    }

    // Тайм-комментарии на волне (кружки на базовой линии + всплывающий комментарий)
    if p.show_comments
        && p.duration_ms > 0
        && let Some(comments) = p.comments
    {
        let baseline_y = rect.top() + rect.height() * 0.68 + 6.0;
        let cur_ms = (p.progress as f64 * p.duration_ms as f64) as i64;
        let mut active_comment: Option<(&TrackComment, f32)> = None;

        for c in comments.iter().take(40) {
            let cf = (c.timestamp_ms as f32 / p.duration_ms as f32).clamp(0.02, 0.98);
            let cx = rect.left() + cf * rect.width();
            painter.circle_filled(
                Pos2::new(cx, baseline_y),
                4.0,
                Color32::from_rgb(36, 36, 40),
            );
            painter.circle_stroke(
                Pos2::new(cx, baseline_y),
                4.0,
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 130)),
            );
            let diff = (cur_ms - c.timestamp_ms as i64).abs();
            if p.is_playing_this && diff < 2200 {
                active_comment = Some((c, cx));
            }
        }

        if let Some((c, cx)) = active_comment {
            let snippet = if c.body.chars().count() > 46 {
                format!("{}…", c.body.chars().take(45).collect::<String>())
            } else {
                c.body.clone()
            };
            let label = format!("{}  {}", c.user_name, snippet);
            let galley = painter.layout_no_wrap(label, font_regular(11.0), Color32::WHITE);
            let bw = galley.size().x + 14.0;
            let bh = galley.size().y + 6.0;
            let bx = (cx - bw * 0.5).clamp(rect.left(), (rect.right() - bw).max(rect.left()));
            let bubble = Rect::from_min_size(Pos2::new(bx, rect.top() + 2.0), Vec2::new(bw, bh));
            painter.rect_filled(
                bubble,
                CornerRadius::same(4),
                Color32::from_rgba_unmultiplied(18, 18, 18, 225),
            );
            painter.galley(bubble.min + Vec2::new(7.0, 3.0), galley, Color32::WHITE);
        }
    }

    // Таймкод под курсором при наведении
    if let (Some(hf), Some(hp)) = (hover_frac, resp.hover_pos())
        && p.duration_ms > 0
    {
        let hover_str = format_time_ms((hf as f64 * p.duration_ms as f64) as u64);
        let galley = painter.layout_no_wrap(hover_str, font_medium(10.5), p.accent);
        let tw = galley.size().x + 10.0;
        let th = galley.size().y + 4.0;
        let tx = (hp.x - tw * 0.5).clamp(rect.left(), (rect.right() - tw).max(rect.left()));
        let tag = Rect::from_min_size(Pos2::new(tx, rect.bottom() - th - 1.0), Vec2::new(tw, th));
        painter.rect_filled(
            tag,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(18, 18, 18, 225),
        );
        painter.galley(tag.min + Vec2::new(5.0, 2.0), galley, p.accent);
    }

    sought
}

fn draw_wave_time_pill(painter: &egui::Painter, pos: Pos2, text: &str, color: Color32) {
    let galley = painter.layout_no_wrap(text.to_string(), font_medium(10.0), color);
    let r = Rect::from_min_size(pos, galley.size() + Vec2::new(8.0, 4.0));
    painter.rect_filled(
        r,
        CornerRadius::same(2),
        Color32::from_rgba_unmultiplied(18, 18, 18, 232),
    );
    painter.galley(pos + Vec2::new(4.0, 2.0), galley, color);
}

fn generated_pseudo_peaks(seed: u64, count: usize) -> Vec<f32> {
    let mut s = seed.wrapping_add(0x9E3779B97F4A7C15);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        s ^= s >> 12;
        s ^= s << 25;
        s ^= s >> 27;
        let r = ((s.wrapping_mul(0x2545F4914F6CDD1D) >> 32) as f32) / (u32::MAX as f32);
        let env = ((i as f32 / count as f32) * std::f32::consts::PI).sin();
        out.push((0.20 + r * 0.65 * (0.35 + 0.65 * env)).clamp(0.12, 0.96));
    }
    out
}

/// Обрабатывает ресайз за края и углы нашего безрамочного окна Windows.
pub fn handle_frameless_resize_borders(ctx: &egui::Context, is_maximized: bool) {
    if is_maximized {
        return;
    }
    let screen = ctx.content_rect();
    let grip = 5.0;
    let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };

    let left = pos.x <= screen.left() + grip;
    let right = pos.x >= screen.right() - grip;
    let top = pos.y <= screen.top() + grip;
    let bottom = pos.y >= screen.bottom() - grip;

    // Never steal clicks from the top-right window control buttons (Minimize / Maximize / Close)
    if pos.y <= screen.top() + 34.0 && pos.x >= screen.right() - 132.0 {
        return;
    }

    use egui::ResizeDirection;
    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some(ResizeDirection::NorthWest),
        (_, true, true, _) => Some(ResizeDirection::NorthEast),
        (true, _, _, true) => Some(ResizeDirection::SouthWest),
        (_, true, _, true) => Some(ResizeDirection::SouthEast),
        (true, _, _, _) => Some(ResizeDirection::West),
        (_, true, _, _) => Some(ResizeDirection::East),
        (_, _, true, _) => Some(ResizeDirection::North),
        (_, _, _, true) => Some(ResizeDirection::South),
        _ => None,
    };

    if let Some(d) = dir {
        let icon = match d {
            ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
            ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
            ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
            ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        };
        ctx.set_cursor_icon(icon);
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
        }
    }
}
