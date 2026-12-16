use super::*;

/// Чистое мини-превью Карточки 1 (монохромный `#121212` SoundCloud с белым облаком и оранжевой волной).
pub(super) fn draw_classic_preview(ui: &mut Ui, variant: ClassicVariant) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 114.0), Sense::hover());
    let p = ui.painter_at(rect);

    let (bg, bar, tile, logo_col) = match variant {
        ClassicVariant::Dark => (
            SC_BG_DARK,
            SC_SURFACE_DARK,
            Color32::from_rgb(36, 36, 40),
            Color32::WHITE,
        ),
        ClassicVariant::Light => (
            Color32::WHITE,
            Color32::from_rgb(240, 240, 240),
            Color32::from_rgb(225, 225, 228),
            SC_BG_DARK,
        ),
    };

    p.rect_filled(rect, CornerRadius::same(8), bg);
    // Тонкая верхняя шапка с логотипом Rustsound
    let cloud_r = Rect::from_min_size(rect.min + Vec2::new(10.0, 5.0), Vec2::new(18.0, 14.0));
    draw_brand_logo(ui.ctx(), &p, cloud_r, logo_col);
    p.rect_filled(
        Rect::from_min_size(rect.min + Vec2::new(40.0, 10.0), Vec2::new(22.0, 4.0)),
        CornerRadius::same(2),
        logo_col,
    );
    p.rect_filled(
        Rect::from_min_size(rect.min + Vec2::new(72.0, 7.0), Vec2::new(80.0, 10.0)),
        CornerRadius::same(2),
        bar,
    );

    // Безрамочные квадратные плитки обложек как на Discover
    let tile_y = rect.top() + 28.0;
    let tile_sz = 48.0;
    for k in 0..4 {
        let tx = rect.left() + 12.0 + k as f32 * (tile_sz + 10.0);
        if tx + tile_sz > rect.right() - 10.0 {
            break;
        }
        p.rect_filled(
            Rect::from_min_size(Pos2::new(tx, tile_y), Vec2::splat(tile_sz)),
            CornerRadius::same(4),
            tile,
        );
        p.rect_filled(
            Rect::from_min_size(Pos2::new(tx, tile_y + tile_sz + 5.0), Vec2::new(36.0, 4.0)),
            CornerRadius::same(2),
            c32_with_alpha(logo_col, 190),
        );
    }

    // Нижняя 48px-полоса плеера `#303030` + 2px оранжевый скруббер
    let bot = Rect::from_min_max(Pos2::new(rect.left(), rect.bottom() - 18.0), rect.max);
    p.rect_filled(bot, CornerRadius::same(3), bar);
    p.circle_filled(Pos2::new(bot.left() + 18.0, bot.center().y), 5.5, logo_col);
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(bot.left() + 34.0, bot.center().y - 1.0),
            Vec2::new(90.0, 2.0),
        ),
        CornerRadius::ZERO,
        Color32::from_rgba_unmultiplied(255, 255, 255, 45),
    );
    p.rect_filled(
        Rect::from_min_size(
            Pos2::new(bot.left() + 34.0, bot.center().y - 1.0),
            Vec2::new(44.0, 2.0),
        ),
        CornerRadius::ZERO,
        SC_ORANGE,
    );
}

/// Чистое мини-превью Карточки 2 (Obsidian / Apple Music / Arc Glass).
pub(super) fn draw_glass_studio_preview(ui: &mut Ui, accent: Color32) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 114.0), Sense::hover());
    let p = ui.painter_at(rect);

    p.rect_filled(rect, CornerRadius::same(8), Color32::from_rgb(11, 12, 16));
    // Спокойное размытое свечение сверху (без кислотных шаров)
    p.circle_filled(
        rect.min + Vec2::new(rect.width() * 0.35, 10.0),
        58.0,
        c32_with_alpha(accent, 38),
    );

    // Стеклянный док слева
    let dock = Rect::from_min_size(
        rect.min + Vec2::new(8.0, 8.0),
        Vec2::new(42.0, rect.height() - 16.0),
    );
    p.rect_filled(
        dock,
        CornerRadius::same(8),
        Color32::from_rgba_unmultiplied(255, 255, 255, 16),
    );
    p.rect_stroke(
        dock,
        CornerRadius::same(8),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28)),
        StrokeKind::Inside,
    );

    // Карточки контента с воздухом
    let cx = dock.right() + 10.0;
    for k in 0..3 {
        let tx = cx + k as f32 * 54.0;
        if tx + 44.0 > rect.right() - 8.0 {
            break;
        }
        let cr = Rect::from_min_size(Pos2::new(tx, rect.top() + 10.0), Vec2::new(44.0, 56.0));
        p.rect_filled(
            cr,
            CornerRadius::same(7),
            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
        );
        p.rect_stroke(
            cr,
            CornerRadius::same(7),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
            StrokeKind::Inside,
        );
    }

    // Парящий стеклянный остров плеера
    let island = Rect::from_min_max(
        Pos2::new(cx, rect.bottom() - 30.0),
        Pos2::new(rect.right() - 10.0, rect.bottom() - 8.0),
    );
    p.rect_filled(
        island,
        CornerRadius::same(11),
        Color32::from_rgba_unmultiplied(255, 255, 255, 20),
    );
    p.rect_stroke(
        island,
        CornerRadius::same(11),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 34)),
        StrokeKind::Inside,
    );
    p.circle_filled(
        Pos2::new(island.left() + 14.0, island.center().y),
        5.5,
        Color32::WHITE,
    );
}
