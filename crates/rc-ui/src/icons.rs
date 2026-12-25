use egui::{
    Color32, ColorImage, Context, CornerRadius, Painter, Pos2, Rect, Shape, Stroke, TextureHandle,
    TextureOptions, Vec2,
};

const BRAND_LOGO_HD_PNG: &[u8] = include_bytes!("../assets/logo_hd.png");
const MAX_CACHED_LOGO_SIZES: usize = 8;

/// Renders an exact-physical-pixel supersampled Rustsound logo texture from the crisp 1024x692 master
/// so tiny header/tray sizes never shimmer from single-level bilinear downsampling.
pub fn get_brand_logo_texture(ctx: &Context, phys_w: u32, phys_h: u32) -> Option<TextureHandle> {
    if phys_w == 0 || phys_h == 0 {
        return None;
    }
    let cache_id = egui::Id::unique("rustsound_logo_exact_cache_v3");
    let src_size_id = egui::Id::unique("rustsound_logo_src_dims_v3");
    let (src_w, src_h) = ctx
        .data(|d| d.get_temp::<(u32, u32)>(src_size_id))
        .unwrap_or((1024, 692));
    let scale = (phys_w as f32 / src_w.max(1) as f32).min(phys_h as f32 / src_h.max(1) as f32);
    let tw = ((src_w as f32 * scale).round() as u32).clamp(8, 512);
    let th = ((src_h as f32 * scale).round() as u32).clamp(6, 384);

    if let Some(tex) = ctx.data(|d| {
        d.get_temp::<Vec<((u32, u32), TextureHandle)>>(cache_id)
            .and_then(|list| list.iter().find(|(k, _)| *k == (tw, th)).map(|(_, t)| t.clone()))
    }) {
        return Some(tex);
    }

    let img = image::load_from_memory(BRAND_LOGO_HD_PNG).ok()?;
    let (actual_sw, actual_sh) = (img.width().max(1), img.height().max(1));
    ctx.data_mut(|d| d.insert_temp(src_size_id, (actual_sw, actual_sh)));
    let scale = (phys_w as f32 / actual_sw as f32).min(phys_h as f32 / actual_sh as f32);
    let tw = ((actual_sw as f32 * scale).round() as u32).clamp(8, 512);
    let th = ((actual_sh as f32 * scale).round() as u32).clamp(6, 384);

    let resized = if tw == actual_sw && th == actual_sh {
        img.to_rgba8()
    } else {
        img.resize_exact(tw, th, image::imageops::FilterType::Lanczos3)
            .to_rgba8()
    };
    let mut raw = resized.into_raw();
    // Slight small-size stroke readability boost keeps thin gear teeth and orbit tips crisp on dark bars.
    let alpha_gamma = if th <= 26 {
        0.82_f32
    } else if th <= 42 {
        0.88_f32
    } else if th <= 68 {
        0.94_f32
    } else {
        1.0_f32
    };
    for px in raw.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 {
            px[0] = 255;
            px[1] = 255;
            px[2] = 255;
            if alpha_gamma < 0.999 {
                let af = (a as f32 / 255.0).powf(alpha_gamma);
                px[3] = (af * 255.0).clamp(0.0, 255.0).round() as u8;
            }
        }
    }
    let color_img = ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &raw);
    let tex = ctx.load_texture(
        format!("rustsound_logo_{tw}x{th}"),
        color_img,
        TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| {
        let mut list = d
            .get_temp::<Vec<((u32, u32), TextureHandle)>>(cache_id)
            .unwrap_or_default();
        list.retain(|(k, _)| *k != (tw, th));
        if list.len() >= MAX_CACHED_LOGO_SIZES {
            let _ = list.remove(0);
        }
        list.push(((tw, th), tex.clone()));
        d.insert_temp(cache_id, list);
    });
    Some(tex)
}

/// Renders a GPU-cached 128×128 smooth radial Gaussian glow texture with subtle Bayer dithering
/// (completely eliminates concentric banding rings on dark/black backgrounds!).
pub fn draw_smooth_radial_glow(
    ctx: &Context,
    painter: &Painter,
    center: Pos2,
    radius: f32,
    color: Color32,
    alpha: f32,
) {
    if radius <= 1.0 || alpha <= 0.002 {
        return;
    }
    let id = egui::Id::unique("rustsound_smooth_radial_glow_128");
    let tex = ctx
        .data(|d| d.get_temp::<TextureHandle>(id))
        .unwrap_or_else(|| {
            const SZ: usize = 128;
            const BAYER4: [[f32; 4]; 4] = [
                [0.0 / 16.0, 8.0 / 16.0, 2.0 / 16.0, 10.0 / 16.0],
                [12.0 / 16.0, 4.0 / 16.0, 14.0 / 16.0, 6.0 / 16.0],
                [3.0 / 16.0, 11.0 / 16.0, 1.0 / 16.0, 9.0 / 16.0],
                [15.0 / 16.0, 7.0 / 16.0, 13.0 / 16.0, 5.0 / 16.0],
            ];
            let mut raw = vec![0u8; SZ * SZ * 4];
            let half = (SZ as f32 - 1.0) * 0.5;
            for y in 0..SZ {
                for x in 0..SZ {
                    let dx = (x as f32 - half) / half;
                    let dy = (y as f32 - half) / half;
                    let d = (dx * dx + dy * dy).sqrt().min(1.0);
                    // Smooth falloff reaching 0 cleanly at edge d=1.0
                    let smooth = (1.0 - d * d).powf(2.4);
                    let dither = (BAYER4[y & 3][x & 3] - 0.5) / 255.0;
                    let a = ((smooth + dither).clamp(0.0, 1.0) * 255.0).round() as u8;
                    let idx = (y * SZ + x) * 4;
                    raw[idx] = 255;
                    raw[idx + 1] = 255;
                    raw[idx + 2] = 255;
                    raw[idx + 3] = a;
                }
            }
            let img = ColorImage::from_rgba_unmultiplied([SZ, SZ], &raw);
            let handle = ctx.load_texture("rustsound_radial_glow", img, TextureOptions::LINEAR);
            ctx.data_mut(|d| d.insert_temp(id, handle.clone()));
            handle
        });

    let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
    let tint = Color32::from_rgba_unmultiplied(
        color.r(),
        color.g(),
        color.b(),
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    );
    painter.image(
        tex.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        tint,
    );
}

/// Draws the razor-sharp aspect-ratio-preserving Rustsound logo snapped 1:1 to physical pixels.
pub fn draw_brand_logo(ctx: &Context, painter: &Painter, rect: Rect, tint: Color32) {
    let ppp = ctx.pixels_per_point().max(1.0);
    let phys_w = (rect.width() * ppp).round().max(1.0) as u32;
    let phys_h = (rect.height() * ppp).round().max(1.0) as u32;
    if let Some(tex) = get_brand_logo_texture(ctx, phys_w, phys_h) {
        let [tw, th] = tex.resolution();
        let draw_w = tw as f32 / ppp;
        let draw_h = th as f32 / ppp;
        // If texture was clamped (e.g. >512px) keep aspect inside rect
        let fit = (rect.width() / draw_w).min(rect.height() / draw_h).min(1.0);
        let final_w = draw_w * fit;
        let final_h = draw_h * fit;
        let c = rect.center();
        let min_x = ((c.x - final_w * 0.5) * ppp).round() / ppp;
        let min_y = ((c.y - final_h * 0.5) * ppp).round() / ppp;
        let fitted = Rect::from_min_size(Pos2::new(min_x, min_y), Vec2::new(final_w, final_h));
        painter.image(
            tex.id(),
            fitted,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            tint,
        );
    } else {
        draw_soundcloud_cloud(painter, rect, tint);
    }
}

/// Pure crisp white color for the unified `Rustsound` wordmark.
fn wordmark_char_color(_idx: usize, alpha_mul: f32) -> Color32 {
    let a = (255.0 * alpha_mul.clamp(0.0, 1.0)) as u8;
    Color32::from_rgba_unmultiplied(255, 255, 255, a)
}

/// Builds an egui `LayoutJob` for the smooth `Rust` (muted red) -> `sound` (white) wordmark,
/// with optional left-to-right sweep reveal (`sweep_progress: 0.0..=1.0`).
pub fn rustsound_wordmark_job(
    font_size: f32,
    alpha: f32,
    sweep_progress: f32,
    uppercase: bool,
) -> egui::text::LayoutJob {
    let text = if uppercase { "RUSTSOUND" } else { "Rustsound" };
    let mut job = egui::text::LayoutJob::default();
    let total = text.chars().count().max(1) as f32;
    let font_id = crate::fonts::font_bold(font_size);

    for (i, ch) in text.chars().enumerate() {
        let char_t = i as f32 / total;
        let reveal = if sweep_progress >= 0.999 {
            1.0
        } else {
            ((sweep_progress * 1.25 - char_t) / 0.28).clamp(0.0, 1.0)
        };
        let col = wordmark_char_color(i, alpha * reveal);
        job.append(
            &ch.to_string(),
            0.0,
            egui::TextFormat {
                font_id: font_id.clone(),
                color: col,
                ..Default::default()
            },
        );
    }
    job
}

/// Paints the `Rust` (red) -> `sound` (white) gradient wordmark directly at `(pos, align)` (great for splash & banners).
#[allow(clippy::too_many_arguments)]
pub fn paint_rustsound_wordmark(
    ctx: &Context,
    painter: &Painter,
    pos: Pos2,
    align: egui::Align2,
    font_size: f32,
    alpha: f32,
    sweep_progress: f32,
    uppercase: bool,
) {
    let job = rustsound_wordmark_job(font_size, alpha, sweep_progress, uppercase);
    let galley = ctx.fonts_mut(|f| f.layout_job(job));
    let rect = align.anchor_size(pos, galley.size());
    painter.galley(rect.min, galley, Color32::WHITE);
}

/// Набор 100% векторных иконок (стиль Lucide, viewBox 24x24, нуль пиксельных юникод-эмодзи!).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Home,
    Feed,
    Library,
    Search,
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Shuffle,
    Repeat,
    RepeatOne,
    Heart,
    HeartFilled,
    Repost,
    Share,
    Link,
    Queue,
    Volume,
    VolumeLow,
    VolumeMute,
    Sliders,
    Settings,
    Sparkles,
    Download,
    Check,
    Trash,
    Refresh,
    Pin,
    Minimize,
    Maximize,
    Close,
    Shield,
    User,
    History,
    Disc,
    Sun,
    Moon,
    Folder,
    Palette,
    Layout,
    ArrowLeft,
    ChevronRight,
    Plus,
    Google,
    Apple,
    Facebook,
    Lyrics,
    BarChart,
    Gamepad,
    Expand,
    ArrowRight,
    Users,
    Flame,
    HelpCircle,
    ListPlus,
    MessageSquare,
    HardDrive,
    Copy,
    YooMoney,
    Telegram,
}

/// Crisp vector YooMoney brand mark: white rounded Cyrillic letter «Ю» (no background disc).
pub fn draw_yoomoney_icon(painter: &Painter, rect: Rect, fg: Color32, cutout: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let stem_x = c.x - s * 0.34;
    let r = s * 0.082;
    let h_half = s * 0.312;
    // Left vertical stem as a single rounded stadium capsule matching the «О» ring height.
    painter.rect_filled(
        Rect::from_center_size(Pos2::new(stem_x, c.y), Vec2::new(r * 2.0, h_half * 2.0)),
        CornerRadius::same(r.ceil().max(1.0) as u8),
        fg,
    );
    // Horizontal connector bridging the stem and the «О» ring with identical stroke thickness.
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(stem_x, c.y - r),
            Pos2::new(c.x - s * 0.06, c.y + r),
        ),
        CornerRadius::same(0),
        fg,
    );
    // Rounded right ring «О» with matching stroke thickness (0.312 - 0.148 = 0.164 = 2*r).
    let ring_center = Pos2::new(c.x + s * 0.12, c.y);
    painter.circle_filled(ring_center, h_half, fg);
    painter.circle_filled(ring_center, s * 0.148, cutout);
}

/// Crisp vector Telegram paper-airplane mark with authentic folded underside depth.
pub fn draw_telegram_icon(painter: &Painter, rect: Rect, fg: Color32, cutout: Color32) {
    let s = rect.width().min(rect.height());
    let x0 = rect.left() + (rect.width() - s) * 0.5;
    let y0 = rect.top() + (rect.height() - s) * 0.5;
    let pt = |x: f32, y: f32| Pos2::new(x0 + (x / 24.0) * s, y0 + (y / 24.0) * s);
    let mix = |w: f32| {
        Color32::from_rgb(
            (fg.r() as f32 * w + cutout.r() as f32 * (1.0 - w)).round() as u8,
            (fg.g() as f32 * w + cutout.g() as f32 * (1.0 - w)).round() as u8,
            (fg.b() as f32 * w + cutout.b() as f32 * (1.0 - w)).round() as u8,
        )
    };
    let fold_mid = mix(0.78);
    let fold_deep = mix(0.60);

    // Every primitive is a triangle so `convex_polygon` is unconditionally strictly convex.
    painter.add(Shape::convex_polygon(
        vec![pt(21.6, 3.8), pt(10.8, 15.0), pt(7.8, 13.7)],
        fold_mid,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![pt(7.8, 13.7), pt(10.8, 15.0), pt(9.8, 19.3)],
        fold_mid,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![pt(9.8, 19.3), pt(13.1, 16.7), pt(10.8, 15.0)],
        fold_deep,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![pt(1.9, 11.4), pt(21.6, 3.8), pt(7.8, 13.7)],
        fg,
        Stroke::NONE,
    ));
    painter.add(Shape::convex_polygon(
        vec![pt(21.6, 3.8), pt(17.9, 20.1), pt(10.8, 15.0)],
        fg,
        Stroke::NONE,
    ));
}

/// Рисует аутентичное белое 7-полосное векторное облако SoundCloud (как в шапке `soundcloud.com`).
pub fn draw_soundcloud_cloud(painter: &Painter, rect: Rect, color: Color32) {
    let w = rect.width();
    let h = rect.height();
    let x0 = rect.left();
    let y_bot = rect.bottom() - h * 0.14;

    // 4 вертикальных звуковых столбика слева от купола (фирменный силуэт SoundCloud)
    let bar_specs: [(f32, f32); 4] = [(0.04, 0.24), (0.14, 0.42), (0.24, 0.36), (0.34, 0.56)];
    let bar_w = (w * 0.06).max(1.6);
    for (bx, bh_frac) in bar_specs {
        let bh = h * bh_frac;
        let r = Rect::from_min_max(
            Pos2::new(x0 + w * bx, y_bot - bh),
            Pos2::new(x0 + w * bx + bar_w, y_bot),
        );
        painter.rect_filled(r, CornerRadius::same((bar_w * 0.5).max(1.0) as u8), color);
    }

    // Правая цельная часть облака (высокий левый пик + плавный правый купол + ровное основание)
    let left_edge = x0 + w * 0.44;
    let right_edge = x0 + w * 0.96;
    let dome_base_h = h * 0.26;
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(left_edge, y_bot - dome_base_h),
            Pos2::new(right_edge - h * 0.16, y_bot),
        ),
        CornerRadius::same(2),
        color,
    );
    // Главный левый круг облака
    painter.circle_filled(Pos2::new(x0 + w * 0.62, y_bot - h * 0.34), h * 0.34, color);
    // Вспомогательный средний выступ
    painter.circle_filled(Pos2::new(x0 + w * 0.49, y_bot - h * 0.25), h * 0.23, color);
    // Правый завершающий круг
    painter.circle_filled(Pos2::new(x0 + w * 0.82, y_bot - h * 0.20), h * 0.20, color);
    // Чистое прямое дно правого облака
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(left_edge, y_bot - h * 0.20),
            Pos2::new(x0 + w * 0.82, y_bot),
        ),
        CornerRadius::ZERO,
        color,
    );
}

/// Рисует чёткую анти-алиасинговую векторную иконку в стиле Lucide (24x24 viewBox).
pub fn draw_icon(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let origin = rect.center() - Vec2::splat(s * 0.5);
    let pt = |x: f32, y: f32| Pos2::new(origin.x + (x / 24.0) * s, origin.y + (y / 24.0) * s);
    let sw = (s * 0.082).clamp(1.25, 2.3);
    let stroke = Stroke::new(sw, color);
    let line = |a: (f32, f32), b: (f32, f32)| {
        painter.line_segment([pt(a.0, a.1), pt(b.0, b.1)], stroke);
    };
    let poly = |pts: &[(f32, f32)], closed: bool| {
        let mapped: Vec<Pos2> = pts.iter().map(|&(x, y)| pt(x, y)).collect();
        if closed {
            painter.add(Shape::closed_line(mapped, stroke));
        } else {
            painter.add(Shape::line(mapped, stroke));
        }
    };
    let fill_poly = |pts: &[(f32, f32)], col: Color32| {
        let mapped: Vec<Pos2> = pts.iter().map(|&(x, y)| pt(x, y)).collect();
        painter.add(Shape::convex_polygon(mapped, col, Stroke::NONE));
    };

    match icon {
        Icon::Home => {
            poly(
                &[
                    (3.5, 10.5),
                    (12.0, 3.5),
                    (20.5, 10.5),
                    (20.5, 20.0),
                    (14.5, 20.0),
                    (14.5, 14.0),
                    (9.5, 14.0),
                    (9.5, 20.0),
                    (3.5, 20.0),
                ],
                true,
            );
        }
        Icon::Feed => {
            // Радио / волны ленты
            painter.circle_filled(pt(12.0, 12.0), s * 0.095, color);
            for (r_frac, start_a, end_a) in [
                (0.24, -0.75, 0.75),
                (0.39, -0.82, 0.82),
                (
                    0.24,
                    std::f32::consts::PI - 0.75,
                    std::f32::consts::PI + 0.75,
                ),
                (
                    0.39,
                    std::f32::consts::PI - 0.82,
                    std::f32::consts::PI + 0.82,
                ),
            ] {
                draw_arc(painter, pt(12.0, 12.0), s * r_frac, start_a, end_a, stroke);
            }
        }
        Icon::Library => {
            line((5.0, 4.5), (5.0, 19.5));
            line((10.0, 4.5), (10.0, 19.5));
            line((15.0, 5.0), (19.5, 19.5));
        }
        Icon::Search => {
            painter.circle_stroke(pt(10.8, 10.8), s * 0.27, stroke);
            line((15.6, 15.6), (20.2, 20.2));
        }
        Icon::Play => {
            // Оптически отцентрованный треугольник Play
            fill_poly(&[(7.2, 4.8), (19.6, 12.0), (7.2, 19.2)], color);
        }
        Icon::Pause => {
            let bw = s * 0.16;
            let bh = s * 0.56;
            let cy = rect.center().y;
            let cx = rect.center().x;
            let gap = s * 0.12;
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(cx - gap * 0.5 - bw, cy - bh * 0.5),
                    Pos2::new(cx - gap * 0.5, cy + bh * 0.5),
                ),
                CornerRadius::same(1),
                color,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    Pos2::new(cx + gap * 0.5, cy - bh * 0.5),
                    Pos2::new(cx + gap * 0.5 + bw, cy + bh * 0.5),
                ),
                CornerRadius::same(1),
                color,
            );
        }
        Icon::SkipBack => {
            fill_poly(&[(18.5, 5.5), (8.5, 12.0), (18.5, 18.5)], color);
            line((6.0, 5.5), (6.0, 18.5));
        }
        Icon::SkipForward => {
            fill_poly(&[(5.5, 5.5), (15.5, 12.0), (5.5, 18.5)], color);
            line((18.0, 5.5), (18.0, 18.5));
        }
        Icon::Shuffle => {
            poly(&[(3.5, 17.0), (8.5, 17.0), (15.5, 7.0), (20.0, 7.0)], false);
            poly(&[(17.2, 4.5), (20.2, 7.0), (17.2, 9.5)], false);
            poly(&[(3.5, 7.0), (8.5, 7.0), (10.5, 9.8)], false);
            poly(&[(13.5, 14.2), (15.5, 17.0), (20.0, 17.0)], false);
            poly(&[(17.2, 14.5), (20.2, 17.0), (17.2, 19.5)], false);
        }
        Icon::Repeat | Icon::RepeatOne => {
            poly(&[(4.5, 11.5), (4.5, 7.5), (19.0, 7.5)], false);
            poly(&[(16.5, 5.0), (19.5, 7.5), (16.5, 10.0)], false);
            poly(&[(19.5, 12.5), (19.5, 16.5), (5.0, 16.5)], false);
            poly(&[(7.5, 14.0), (4.5, 16.5), (7.5, 19.0)], false);
            if icon == Icon::RepeatOne {
                painter.circle_filled(pt(12.0, 12.0), s * 0.08, color);
            }
        }
        Icon::Heart => {
            poly(
                &[
                    (12.0, 20.0),
                    (4.5, 13.0),
                    (3.8, 9.2),
                    (5.6, 6.2),
                    (8.8, 5.5),
                    (12.0, 8.2),
                    (15.2, 5.5),
                    (18.4, 6.2),
                    (20.2, 9.2),
                    (19.5, 13.0),
                ],
                true,
            );
        }
        Icon::HeartFilled => {
            painter.circle_filled(pt(8.2, 9.2), s * 0.195, color);
            painter.circle_filled(pt(15.8, 9.2), s * 0.195, color);
            fill_poly(
                &[(4.0, 11.2), (12.0, 20.0), (20.0, 11.2), (12.0, 8.8)],
                color,
            );
        }
        Icon::Repost => {
            poly(&[(17.0, 3.5), (20.0, 6.5), (17.0, 9.5)], false);
            poly(&[(4.5, 11.5), (4.5, 6.5), (19.5, 6.5)], false);
            poly(&[(7.0, 14.5), (4.0, 17.5), (7.0, 20.5)], false);
            poly(&[(19.5, 12.5), (19.5, 17.5), (4.5, 17.5)], false);
        }
        Icon::Share => {
            line((12.0, 15.0), (12.0, 4.0));
            poly(&[(8.0, 8.0), (12.0, 4.0), (16.0, 8.0)], false);
            poly(
                &[(5.0, 13.5), (5.0, 19.5), (19.0, 19.5), (19.0, 13.5)],
                false,
            );
        }
        Icon::Link => {
            poly(&[(9.5, 14.5), (14.5, 9.5)], false);
            poly(
                &[
                    (7.0, 11.0),
                    (4.8, 13.2),
                    (4.8, 17.0),
                    (8.6, 19.2),
                    (10.8, 17.0),
                ],
                false,
            );
            poly(
                &[
                    (17.0, 13.0),
                    (19.2, 10.8),
                    (19.2, 7.0),
                    (15.4, 4.8),
                    (13.2, 7.0),
                ],
                false,
            );
        }
        Icon::Queue => {
            line((4.0, 6.5), (17.5, 6.5));
            line((4.0, 12.0), (17.5, 12.0));
            line((4.0, 17.5), (12.5, 17.5));
            fill_poly(&[(15.5, 15.0), (20.5, 17.5), (15.5, 20.0)], color);
        }
        Icon::Volume | Icon::VolumeLow | Icon::VolumeMute => {
            fill_poly(
                &[
                    (3.5, 9.2),
                    (7.5, 9.2),
                    (12.2, 5.2),
                    (12.2, 18.8),
                    (7.5, 14.8),
                    (3.5, 14.8),
                ],
                color,
            );
            match icon {
                Icon::Volume => {
                    draw_arc(painter, pt(13.5, 12.0), s * 0.16, -0.75, 0.75, stroke);
                    draw_arc(painter, pt(13.5, 12.0), s * 0.29, -0.82, 0.82, stroke);
                }
                Icon::VolumeLow => {
                    draw_arc(painter, pt(13.5, 12.0), s * 0.18, -0.75, 0.75, stroke);
                }
                Icon::VolumeMute => {
                    line((15.5, 9.0), (20.5, 15.0));
                    line((20.5, 9.0), (15.5, 15.0));
                }
                _ => {}
            }
        }
        Icon::Sliders => {
            for (x, knob_y) in [(6.0, 9.0), (12.0, 15.0), (18.0, 8.0)] {
                line((x, 4.0), (x, knob_y - 2.5));
                line((x, knob_y + 2.5), (x, 20.0));
                painter.circle_stroke(pt(x, knob_y), s * 0.085, stroke);
            }
        }
        Icon::Settings => {
            painter.circle_stroke(pt(12.0, 12.0), s * 0.15, stroke);
            painter.circle_stroke(pt(12.0, 12.0), s * 0.30, stroke);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                let p1 = pt(12.0 + a.cos() * 7.2, 12.0 + a.sin() * 7.2);
                let p2 = pt(12.0 + a.cos() * 9.6, 12.0 + a.sin() * 9.6);
                painter.line_segment([p1, p2], Stroke::new(sw * 1.15, color));
            }
        }
        Icon::Sparkles => {
            // 4-конечная чистая звезда + мини-искра
            poly(
                &[
                    (11.0, 3.0),
                    (13.0, 9.0),
                    (19.0, 11.0),
                    (13.0, 13.0),
                    (11.0, 19.0),
                    (9.0, 13.0),
                    (3.0, 11.0),
                    (9.0, 9.0),
                ],
                true,
            );
            line((18.5, 16.0), (18.5, 20.5));
            line((16.2, 18.25), (20.8, 18.25));
        }
        Icon::Download => {
            line((12.0, 4.0), (12.0, 15.5));
            poly(&[(7.5, 11.5), (12.0, 16.0), (16.5, 11.5)], false);
            poly(
                &[(4.5, 16.5), (4.5, 19.5), (19.5, 19.5), (19.5, 16.5)],
                false,
            );
        }
        Icon::Check => {
            poly(&[(4.5, 12.5), (9.8, 17.8), (19.5, 6.8)], false);
        }
        Icon::Trash => {
            line((4.5, 6.5), (19.5, 6.5));
            poly(&[(9.0, 6.5), (9.0, 4.0), (15.0, 4.0), (15.0, 6.5)], false);
            poly(&[(6.5, 6.5), (7.5, 20.0), (16.5, 20.0), (17.5, 6.5)], false);
            line((10.2, 10.0), (10.2, 16.5));
            line((13.8, 10.0), (13.8, 16.5));
        }
        Icon::Refresh => {
            draw_arc(painter, pt(12.0, 12.0), s * 0.35, 0.25, 5.65, stroke);
            poly(&[(19.0, 2.5), (19.0, 7.5), (14.0, 7.5)], false);
        }
        Icon::Pin => {
            // Иконка "Картинка в картинке / Мини-плеер"
            painter.rect_stroke(
                Rect::from_min_max(pt(3.5, 4.5), pt(20.5, 19.5)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_filled(
                Rect::from_min_max(pt(11.5, 11.5), pt(18.2, 17.2)),
                CornerRadius::same(1),
                color,
            );
        }
        Icon::Minimize => {
            line((4.5, 12.0), (19.5, 12.0));
        }
        Icon::Maximize => {
            painter.rect_stroke(
                Rect::from_min_max(pt(4.8, 4.8), pt(19.2, 19.2)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        Icon::Close => {
            line((5.5, 5.5), (18.5, 18.5));
            line((18.5, 5.5), (5.5, 18.5));
        }
        Icon::Shield => {
            poly(
                &[
                    (12.0, 3.0),
                    (19.5, 6.0),
                    (19.5, 12.5),
                    (12.0, 20.5),
                    (4.5, 12.5),
                    (4.5, 6.0),
                ],
                true,
            );
            poly(&[(9.0, 12.0), (11.2, 14.2), (15.5, 9.6)], false);
        }
        Icon::User => {
            painter.circle_stroke(pt(12.0, 8.2), s * 0.16, stroke);
            draw_arc(painter, pt(12.0, 21.5), s * 0.31, -2.6, -0.54, stroke);
        }
        Icon::History => {
            draw_arc(painter, pt(12.0, 12.0), s * 0.32, -2.5, 2.6, stroke);
            line((12.0, 7.5), (12.0, 12.2));
            line((12.0, 12.2), (15.5, 14.0));
        }
        Icon::Disc => {
            painter.circle_stroke(pt(12.0, 12.0), s * 0.35, stroke);
            painter.circle_stroke(pt(12.0, 12.0), s * 0.10, stroke);
        }
        Icon::Sun => {
            painter.circle_stroke(pt(12.0, 12.0), s * 0.18, stroke);
            for k in 0..8 {
                let a = k as f32 * std::f32::consts::FRAC_PI_4;
                painter.line_segment(
                    [
                        pt(12.0 + a.cos() * 6.8, 12.0 + a.sin() * 6.8),
                        pt(12.0 + a.cos() * 9.5, 12.0 + a.sin() * 9.5),
                    ],
                    stroke,
                );
            }
        }
        Icon::Moon => {
            draw_arc(painter, pt(12.5, 12.0), s * 0.32, 0.55, 4.9, stroke);
            draw_arc(painter, pt(16.0, 9.0), s * 0.22, 1.3, 3.6, stroke);
        }
        Icon::Folder => {
            poly(
                &[
                    (3.5, 6.0),
                    (9.5, 6.0),
                    (11.5, 8.5),
                    (20.5, 8.5),
                    (20.5, 19.0),
                    (3.5, 19.0),
                ],
                true,
            );
        }
        Icon::Palette => {
            painter.circle_stroke(pt(12.0, 12.0), s * 0.34, stroke);
            painter.circle_filled(pt(9.0, 9.5), s * 0.06, color);
            painter.circle_filled(pt(14.5, 9.0), s * 0.06, color);
            painter.circle_filled(pt(16.0, 13.5), s * 0.06, color);
        }
        Icon::Layout => {
            painter.rect_stroke(
                Rect::from_min_max(pt(4.0, 4.0), pt(20.0, 20.0)),
                CornerRadius::same(2),
                stroke,
                egui::StrokeKind::Inside,
            );
            line((4.0, 9.5), (20.0, 9.5));
            line((10.0, 9.5), (10.0, 20.0));
        }
        Icon::ArrowLeft => {
            line((19.0, 12.0), (5.5, 12.0));
            poly(&[(10.5, 6.8), (5.2, 12.0), (10.5, 17.2)], false);
        }
        Icon::ChevronRight => {
            poly(&[(9.5, 6.0), (15.5, 12.0), (9.5, 18.0)], false);
        }
        Icon::Plus => {
            line((12.0, 5.5), (12.0, 18.5));
            line((5.5, 12.0), (18.5, 12.0));
        }
        Icon::Google => {
            // Многоцветная векторная буква G
            let r = s * 0.34;
            let c = pt(12.0, 12.0);
            let gs = (sw * 1.45).max(2.0);
            draw_arc(
                painter,
                c,
                r,
                -0.65,
                0.9,
                Stroke::new(gs, Color32::from_rgb(66, 133, 244)),
            );
            draw_arc(
                painter,
                c,
                r,
                0.9,
                2.35,
                Stroke::new(gs, Color32::from_rgb(52, 168, 83)),
            );
            draw_arc(
                painter,
                c,
                r,
                2.35,
                3.65,
                Stroke::new(gs, Color32::from_rgb(251, 188, 5)),
            );
            draw_arc(
                painter,
                c,
                r,
                3.65,
                5.55,
                Stroke::new(gs, Color32::from_rgb(234, 67, 53)),
            );
            painter.line_segment(
                [pt(12.2, 12.0), pt(19.6, 12.0)],
                Stroke::new(gs, Color32::from_rgb(66, 133, 244)),
            );
        }
        Icon::Apple => {
            painter.circle_filled(pt(9.8, 13.6), s * 0.20, color);
            painter.circle_filled(pt(14.2, 13.6), s * 0.20, color);
            painter.circle_filled(pt(12.0, 16.5), s * 0.16, color);
            // Листок сверху
            painter.line_segment([pt(12.2, 7.6), pt(14.6, 4.6)], Stroke::new(sw * 1.2, color));
        }
        Icon::Facebook => {
            painter.circle_filled(pt(12.0, 12.0), s * 0.39, Color32::from_rgb(24, 119, 242));
            let w_st = Stroke::new((sw * 1.2).max(1.8), Color32::WHITE);
            painter.line_segment([pt(12.8, 20.5), pt(12.8, 9.5)], w_st);
            painter.line_segment([pt(12.8, 9.5), pt(15.2, 8.2)], w_st);
            painter.line_segment([pt(10.0, 13.2), pt(15.2, 13.2)], w_st);
        }
        Icon::Lyrics => {
            let st = Stroke::new(sw, color);
            painter.line_segment([pt(4.0, 6.0), pt(20.0, 6.0)], st);
            painter.line_segment([pt(4.0, 11.0), pt(16.0, 11.0)], st);
            painter.line_segment([pt(4.0, 16.0), pt(13.0, 16.0)], st);
            painter.circle_filled(pt(18.5, 17.5), s * 0.11, color);
            painter.line_segment([pt(20.5, 17.5), pt(20.5, 11.0)], st);
        }
        Icon::BarChart => {
            painter.line_segment([pt(6.0, 20.0), pt(6.0, 12.0)], Stroke::new(sw * 1.5, color));
            painter.line_segment(
                [pt(12.0, 20.0), pt(12.0, 5.0)],
                Stroke::new(sw * 1.5, color),
            );
            painter.line_segment(
                [pt(18.0, 20.0), pt(18.0, 9.0)],
                Stroke::new(sw * 1.5, color),
            );
        }
        Icon::Gamepad => {
            let st = Stroke::new(sw, color);
            let body = Rect::from_min_max(pt(3.0, 7.0), pt(21.0, 17.0));
            painter.rect_stroke(
                body,
                CornerRadius::same((s * 0.2).max(3.0) as u8),
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([pt(6.5, 12.0), pt(10.5, 12.0)], st);
            painter.line_segment([pt(8.5, 10.0), pt(8.5, 14.0)], st);
            painter.circle_filled(pt(16.0, 11.0), s * 0.06, color);
            painter.circle_filled(pt(18.0, 13.0), s * 0.06, color);
        }
        Icon::Expand => {
            let st = Stroke::new(sw, color);
            painter.line_segment([pt(4.0, 9.0), pt(4.0, 4.0)], st);
            painter.line_segment([pt(4.0, 4.0), pt(9.0, 4.0)], st);
            painter.line_segment([pt(15.0, 4.0), pt(20.0, 4.0)], st);
            painter.line_segment([pt(20.0, 4.0), pt(20.0, 9.0)], st);
            painter.line_segment([pt(4.0, 15.0), pt(4.0, 20.0)], st);
            painter.line_segment([pt(4.0, 20.0), pt(9.0, 20.0)], st);
            painter.line_segment([pt(15.0, 20.0), pt(20.0, 20.0)], st);
            painter.line_segment([pt(20.0, 20.0), pt(20.0, 15.0)], st);
        }
        Icon::ArrowRight => {
            let st = Stroke::new(sw, color);
            painter.line_segment([pt(5.0, 12.0), pt(19.0, 12.0)], st);
            painter.line_segment([pt(13.0, 6.0), pt(19.0, 12.0)], st);
            painter.line_segment([pt(13.0, 18.0), pt(19.0, 12.0)], st);
        }
        Icon::Users => {
            let st = Stroke::new(sw, color);
            painter.circle_stroke(pt(9.0, 8.0), s * 0.14, st);
            draw_arc(
                painter,
                pt(9.0, 20.0),
                s * 0.25,
                std::f32::consts::PI,
                std::f32::consts::TAU,
                st,
            );
            painter.circle_stroke(pt(16.5, 9.0), s * 0.11, st);
            draw_arc(
                painter,
                pt(16.5, 19.5),
                s * 0.19,
                std::f32::consts::PI * 1.1,
                std::f32::consts::TAU * 0.95,
                st,
            );
        }
        Icon::Flame => {
            let st = Stroke::new(sw, color);
            painter.add(Shape::line(
                vec![
                    pt(12.0, 3.0),
                    pt(17.5, 10.5),
                    pt(17.0, 16.5),
                    pt(12.0, 20.5),
                    pt(7.0, 16.5),
                    pt(6.5, 11.0),
                    pt(12.0, 3.0),
                ],
                st,
            ));
            painter.circle_filled(pt(12.0, 15.0), s * 0.10, color);
        }
        Icon::HelpCircle => {
            let st = Stroke::new(sw, color);
            painter.circle_stroke(pt(12.0, 12.0), s * 0.40, st);
            draw_arc(
                painter,
                pt(12.0, 9.5),
                s * 0.11,
                std::f32::consts::PI,
                std::f32::consts::TAU * 1.05,
                st,
            );
            painter.line_segment([pt(12.0, 12.2), pt(12.0, 14.0)], st);
            painter.circle_filled(pt(12.0, 16.8), s * 0.055, color);
        }
        Icon::ListPlus => {
            let st = Stroke::new(sw, color);
            painter.line_segment([pt(4.0, 6.0), pt(16.0, 6.0)], st);
            painter.line_segment([pt(4.0, 11.0), pt(14.0, 11.0)], st);
            painter.line_segment([pt(4.0, 16.0), pt(11.0, 16.0)], st);
            painter.line_segment([pt(17.0, 13.0), pt(17.0, 20.0)], st);
            painter.line_segment([pt(13.5, 16.5), pt(20.5, 16.5)], st);
        }
        Icon::MessageSquare => {
            let st = Stroke::new(sw, color);
            painter.add(Shape::line(
                vec![
                    pt(4.0, 5.0),
                    pt(20.0, 5.0),
                    pt(20.0, 16.0),
                    pt(9.0, 16.0),
                    pt(5.0, 20.0),
                    pt(4.0, 16.0),
                    pt(4.0, 5.0),
                ],
                st,
            ));
        }
        Icon::HardDrive => {
            let st = Stroke::new(sw, color);
            let body = Rect::from_min_max(pt(3.5, 7.5), pt(20.5, 17.5));
            painter.rect_stroke(
                body,
                CornerRadius::same((s * 0.12).max(2.0) as u8),
                st,
                egui::StrokeKind::Middle,
            );
            painter.line_segment([pt(3.5, 13.0), pt(20.5, 13.0)], st);
            painter.circle_filled(pt(7.5, 15.2), s * 0.055, color);
        }
        Icon::Copy => {
            let st = Stroke::new(sw, color);
            let r1 = Rect::from_min_max(pt(8.0, 8.0), pt(20.0, 20.0));
            painter.rect_stroke(r1, CornerRadius::same(2), st, egui::StrokeKind::Middle);
            painter.line_segment([pt(5.0, 15.0), pt(5.0, 5.0)], st);
            painter.line_segment([pt(5.0, 5.0), pt(15.0, 5.0)], st);
        }
        Icon::YooMoney => {
            draw_yoomoney_icon(painter, rect, color, Color32::from_rgb(139, 63, 253));
        }
        Icon::Telegram => {
            draw_telegram_icon(painter, rect, color, Color32::from_rgb(42, 171, 238));
        }
    }
}

fn draw_arc(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    start_rad: f32,
    end_rad: f32,
    stroke: Stroke,
) {
    let steps = 16;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start_rad + (end_rad - start_rad) * t;
        pts.push(Pos2::new(
            center.x + a.cos() * radius,
            center.y + a.sin() * radius,
        ));
    }
    painter.add(Shape::line(pts, stroke));
}
