use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::icons::{Icon, draw_brand_logo, draw_icon};
use crate::kit::{icon_btn, lerp_color};

fn best_fg(bg: Color32) -> Color32 {
    let ch = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.03928 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    let l = 0.2126 * ch(bg.r()) + 0.7152 * ch(bg.g()) + 0.0722 * ch(bg.b());
    if (l + 0.05) / 0.065 >= 1.05 / (l + 0.05) {
        Color32::from_rgb(17, 18, 20)
    } else {
        Color32::from_rgb(249, 250, 252)
    }
}
use crate::theme::{ClassicVariant, UiMode, UiThemeState, c32_with_alpha, rgba_to_c32};
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, CursorIcon, Frame, Id, Key, Layout,
    Margin, Order, ScrollArea, Sense, Stroke, StrokeKind, Vec2,
};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy)]
pub struct WhatsNewStyle {
    pub accent: Color32,
    pub card_bg: Color32,
    pub card_stroke: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub card_rounding: u8,
    pub button_rounding: u8,
    pub is_light: bool,
}

impl WhatsNewStyle {
    pub fn from_theme(theme: &UiThemeState, live_accent: Color32) -> Self {
        match theme.mode {
            UiMode::SoundCloudClassic => {
                let is_light = theme.classic_variant == ClassicVariant::Light;
                if is_light {
                    Self {
                        accent: Color32::from_rgb(20, 22, 26),
                        card_bg: Color32::from_rgba_unmultiplied(250, 251, 253, 250),
                        card_stroke: Color32::from_rgb(218, 222, 230),
                        text_primary: Color32::from_rgb(18, 20, 24),
                        text_secondary: Color32::from_rgb(96, 102, 114),
                        card_rounding: 18,
                        button_rounding: 10,
                        is_light: true,
                    }
                } else {
                    Self {
                        accent: Color32::from_rgb(252, 89, 20),
                        card_bg: Color32::from_rgba_unmultiplied(21, 25, 29, 248),
                        card_stroke: Color32::from_rgb(41, 45, 50),
                        text_primary: Color32::from_rgb(235, 238, 242),
                        text_secondary: Color32::from_rgb(164, 170, 182),
                        card_rounding: 18,
                        button_rounding: 10,
                        is_light: false,
                    }
                }
            }
            UiMode::CustomGlassStudio => {
                let s = &theme.studio;
                let bg_lum = 0.299 * s.bg_tint[0] as f32
                    + 0.587 * s.bg_tint[1] as f32
                    + 0.114 * s.bg_tint[2] as f32;
                let tp = rgba_to_c32(s.text_primary);
                let fg_lum = 0.299 * tp.r() as f32 + 0.587 * tp.g() as f32 + 0.114 * tp.b() as f32;
                let is_light = bg_lum > 150.0 && fg_lum < 140.0;
                Self {
                    accent: live_accent,
                    card_bg: Color32::from_rgba_unmultiplied(
                        s.card_tint[0],
                        s.card_tint[1],
                        s.card_tint[2],
                        246,
                    ),
                    card_stroke: Color32::from_rgba_unmultiplied(
                        if is_light { 0 } else { 255 },
                        if is_light { 0 } else { 255 },
                        if is_light { 0 } else { 255 },
                        (s.border_opacity.clamp(0.08, 0.45) * 165.0) as u8,
                    ),
                    text_primary: tp,
                    text_secondary: rgba_to_c32(s.text_secondary),
                    card_rounding: s.card_rounding.clamp(10.0, 24.0).round() as u8,
                    button_rounding: s.button_rounding.clamp(6.0, 16.0).round() as u8,
                    is_light,
                }
            }
        }
    }
}

pub struct WhatsNewEntry {
    pub icon: Icon,
    pub version_tag: Option<&'static str>,
    pub title_en: &'static str,
    pub title_ru: &'static str,
    pub desc_en: &'static str,
    pub desc_ru: &'static str,
}

pub const WHATS_NEW_ITEMS: &[WhatsNewEntry] = &[
    WhatsNewEntry {
        icon: Icon::Shield,
        version_tag: Some("1.4.1"),
        title_en: "Hotfix: Startup Crash Previously Reported as GPU Error",
        title_ru: "Хотфикс: падение на старте (которое выглядело как ошибка GPU)",
        desc_en: "Fixed the f32::clamp(200.0, 164.8) panic in Classic mode on narrow/expanding splash windows that caused all GPU backends to fail with a false 'GPU initialization failed' dialog. Hardened dynamic layout clamps in the sleep timer popup and floating panel resize, delayed fallback backend persistence until 5 rendered frames succeed, and stopped UI panics from triggering false GPU fallback loops.",
        desc_ru: "Исправлена паника f32::clamp(200.0, 164.8) в режиме Classic на узком/раскрывающемся окне при старте, из-за которой падали все 5 графических режимов с ложной ошибкой «Сбой инициализации графики (GPU)». Усилены проверки границ в окне таймера сна и плавающих панелях; резервный GPU-бэкенд теперь сохраняется только после 5 успешно отрисованных кадров, а паники интерфейса больше не запускают ложный цикл смены GPU.",
    },
    WhatsNewEntry {
        icon: Icon::Shield,
        version_tag: Some("1.4.0"),
        title_en: "GPU Recovery, Hybrid zapret 2.0 Bypass, Offline Playlists & VK Import",
        title_ru: "Исправление GPU, обход zapret 2.0, скачивание плейлистов и VK",
        desc_en: "Added sanitized crash diagnostics and a 5-stage Windows GPU recovery chain (DX12 → DX12 opaque → Vulkan → OpenGL → WARP) with auto-saved backend and --reset-graphics. Upgraded rc-net with midsld+KeyShare desync, HTTP/2 → HTTP/1.1 fallback, per-network profiles, and an optional elevated winws2/nfqws2 helper (main app stays non-elevated). Added whole-playlist offline downloads, paginated/searchable playlists with live preview, VK SSR + plain-text list import, fixed Google login encoding & cookie capture, added no-VPN registration/help on sign-in, and periodic 30s Year-in-Review checkpointing.",
        desc_ru: "Добавлены очищенные логи падений и 5-ступенчатый откат GPU на Windows (DX12 → DX12 без прозрачности → Vulkan → OpenGL → WARP) с автосохранением рабочего бэкенда и --reset-graphics. В rc-net добавлены стратегия midsld+KeyShare, авто-откат HTTP/2 → HTTP/1.1, профили сетей и опциональный UAC-помощник winws2/nfqws2 (сам Rustsound запускается без прав админа). Добавлено скачивание плейлистов целиком в оффлайн, пагинация и поиск плейлистов (включая живое превью), импорт из VK списком текста, фикс кодировки и куки Google-входа, регистрация через обход и сохранение «Итогов года» каждые 30 сек.",
    },
    WhatsNewEntry {
        icon: Icon::Sparkles,
        version_tag: Some("1.3.0"),
        title_en: "My Wave Redesign, Performance Picker & Installer 1.3",
        title_ru: "Новая «Моя волна», выбор режима и установщик 1.3",
        desc_en: "My Wave is now a full theme-aware hero card with a status badge, current track cover, Next & Like controls, dynamic album accent sync, wave styles (Classic, Mirrored, Neon Curve, Live FFT), and Lite / Ultra-Lite simplification. The 3-step onboarding wizard and Settings profile selector now show real FPS / cover specs and all 10 Studio presets with live color swatches. Rustsound Setup has been redesigned in Obsidian Glass with the embedded Onest font, a Classic / Lite / Ultra-Lite picker, smooth shimmer progress, step checklist, and v1.2.3 → v1.3.0 upgrade screen.",
        desc_ru: "Карточка «Моя волна» получила обновлённый hero-дизайн и полностью подстраивается под тему: основной и вторичный акцент, светлая/тёмная палитра, динамический цвет обложки, скругления, свечение и стиль волны (SoundCloud, зеркальная, линия, FFT). Добавлены статус-бейдж, мини-обложка, кнопки «Следующий» и «Лайк», плюс упрощение для Lite / Ultra-Lite. Обновлён мастер выбора режимов Classic / Lite / Ultra-Lite (реальные метрики 60/30/20 FPS и 224/160/64 px, все 10 пресетов со свотчами, навигация стрелками) и установщик Rustsound-Setup (шрифт Onest, выбор режима ПК, плавный прогресс с чеклистом и экран обновления).",
    },
    WhatsNewEntry {
        icon: Icon::Sparkles,
        version_tag: Some("1.2.3"),
        title_en: "Smooth Launch, Logo, Wallpapers & Widgets",
        title_ru: "Плавный запуск, иконка, обои и виджеты",
        desc_en: "Compact centered startup splash (460×300) preloads mixes, feed, and likes before expanding smoothly. Upgraded logo sharpness across header, splash, tray, taskbar, and installer. Fixed sticky wallpapers and Acrylic glass, added 1-click wallpaper reset, fixed desktop widgets, and added developer support (YooMoney) in Settings.",
        desc_ru: "Компактное стартовое окно по центру (460×300) сначала подгружает миксы, ленту и лайки (до 5 сек.), а затем плавно раскрывается в полное окно по центру экрана. Повышена чёткость логотипа Rustsound в шапке, сплеше, трее, панели задач и установщике. Исправлены залипающие встроенные обои и матовое стекло Acrylic, добавлен сброс в 1 клик «Без обоев / Чистый фон», исправлены виджеты рабочего стола и добавлена кнопка поддержки разработчика (ЮMoney) внизу настроек.",
    },
    WhatsNewEntry {
        icon: Icon::Shield,
        version_tag: Some("1.2.2"),
        title_en: "Sign-in, Likes & Single Window",
        title_ru: "Вход, лайки и одно окно",
        desc_en: "Player is always integrated in the main window. Audio stays smooth under heavy load. Sign-in works with any Chromium or Firefox browser and persists. Added WS-proxy mode and removed taskbar progress overlay.",
        desc_ru: "Плеер теперь всегда внутри главного окна. Музыка не заикается, когда открываешь тяжёлые программы. Вход работает в любом браузере на Chromium или Firefox и запоминается. Если SoundCloud просит проверку при лайке, открывается окно с треком: нажми лайк там, и программа его увидит. Добавлен режим WS-прокси, убран прогресс на значке в панели задач.",
    },
    WhatsNewEntry {
        icon: Icon::Flame,
        version_tag: Some("1.2.1"),
        title_en: "Reels Feed",
        title_ru: "Рилсы",
        desc_en: "Swipe with mouse wheel or arrows. New recommendations preload ahead of time while remembering recent tracks to avoid repeats.",
        desc_ru: "Листай колёсиком или стрелками. Новые рекомендации подгружаются заранее. Обновление сохраняет список недавних треков, чтобы они не вернулись в следующую подборку.",
    },
    WhatsNewEntry {
        icon: Icon::Sparkles,
        version_tag: None,
        title_en: "Equalizer & Studio Styling",
        title_ru: "Эквалайзер и оформление",
        desc_en: "Choose 10, 15, or 31 bands, paste PK filters from Equalizer APO, and save custom Studio layouts. Volume now applies before the limiter.",
        desc_ru: "Выбирай 10, 15 или 31 полосу, вставляй фильтры PK из Equalizer APO и сохраняй раскладки в студии. Громкость теперь применяется до лимитера.",
    },
    WhatsNewEntry {
        icon: Icon::Shield,
        version_tag: Some("1.2.0"),
        title_en: "Auto Account Pickup & SoundCloud Sign-In",
        title_ru: "Автоподхват аккаунта и экран входа SoundCloud",
        desc_en: "Auto-detect SoundCloud sessions from installed browsers, SoundCloud-matched sign-in screen, cookie sign-in, and built-in bypass setup.",
        desc_ru: "Автоматический подхват аккаунта SoundCloud из установленных браузеров, экран входа 1-в-1 с сайтом SoundCloud, быстрый вход по cookie и настройка обхода/прокси прямо на экране входа.",
    },
    WhatsNewEntry {
        icon: Icon::Sparkles,
        version_tag: None,
        title_en: "Live Wallpapers: GIF & Looped Video",
        title_ru: "Живой фон: GIF и зацикленные видео",
        desc_en: "Use animated GIF, WebP, or looped videos (MP4, WebM, MOV, WMV, AVI, MKV) in Glass Studio with auto-pause when minimized.",
        desc_ru: "На фон Glass Studio теперь можно ставить не только картинки, но и анимированные GIF, WebP и зацикленные видео (MP4, WebM, MOV, WMV, AVI, MKV) с автоматической паузой при сворачивании.",
    },
    WhatsNewEntry {
        icon: Icon::Lyrics,
        version_tag: None,
        title_en: "Manual Lyric Sync & Discord Rich Presence",
        title_ru: "Ручная синхронизация текста и Discord Rich Presence",
        desc_en: "Place line/word timestamps, import/export LRC, and show 500×500 track covers with playback progress in Discord.",
        desc_ru: "Расставляйте таймкоды строк и слов, импортируйте и экспортируйте LRC. В Discord отображается обложка 500×500, прогресс-бар и кнопка перехода на SoundCloud.",
    },
    WhatsNewEntry {
        icon: Icon::Sliders,
        version_tag: None,
        title_en: "Performance & Fixes",
        title_ru: "Производительность и исправления",
        desc_en: "Reduced idle CPU usage on Home and Sign-In, tightened Ultra-Lite memory limits, and added missing Zen/Lyrics translations.",
        desc_ru: "Снижена нагрузка в простое на Главной и экране входа, исправлены лимиты памяти Ultra-Lite, добавлены недостающие переводы Zen-режима и текста.",
    },
];

pub fn render_whats_new_modal(ctx: &Context, open: &mut bool, style: WhatsNewStyle) -> bool {
    if !*open {
        return false;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        *open = false;
        return true;
    }

    let mut closed = false;
    let screen = ctx.content_rect();
    let scrim_a = if style.is_light { 110 } else { 165 };

    Area::new(Id::unique("whats_new_bg"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let r = ui.allocate_rect(screen, Sense::click());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(6, 8, 12, scrim_a));
            if r.clicked() {
                *open = false;
                closed = true;
            }
        });

    Area::new(Id::unique("whats_new_modal"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            let card_w = 500.0_f32.min(screen.width() - 48.0);
            let max_list_h = (screen.height() - 220.0).clamp(200.0, 380.0);
            let cr = CornerRadius::same(style.card_rounding);
            let br = CornerRadius::same(style.button_rounding);

            Frame::new()
                .fill(style.card_bg)
                .stroke(Stroke::new(1.0, style.card_stroke))
                .corner_radius(cr)
                .inner_margin(Margin::symmetric(22, 20))
                .shadow(egui::Shadow {
                    offset: [0, 14],
                    blur: 36,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, if style.is_light { 55 } else { 150 }),
                })
                .show(ui, |ui| {
                    ui.set_width(card_w);

                    // Header: crisp brand logo + title + accent version pill + close button
                    ui.horizontal(|ui| {
                        let (lr, _) = ui.allocate_exact_size(Vec2::new(28.0, 19.0), Sense::hover());
                        draw_brand_logo(ctx, ui.painter(), lr, style.text_primary);
                        ui.add_space(6.0);
                        ui.label(txt_bold(
                            loc("What's New", "Что нового"),
                            18.0,
                            style.text_primary,
                        ));
                        ui.add_space(6.0);
                        Frame::new()
                            .fill(c32_with_alpha(style.accent, if style.is_light { 24 } else { 32 }))
                            .stroke(Stroke::new(1.0, c32_with_alpha(style.accent, 85)))
                            .corner_radius(CornerRadius::same(7))
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.label(txt_semi(
                                    format!("v{APP_VERSION}"),
                                    11.0,
                                    if style.is_light {
                                        style.text_primary
                                    } else {
                                        lerp_color(style.accent, Color32::WHITE, 0.35)
                                    },
                                ));
                            });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(
                                ui,
                                "wn_close_x",
                                Icon::Close,
                                Vec2::splat(28.0),
                                12.5,
                                Color32::TRANSPARENT,
                                c32_with_alpha(style.text_primary, 20),
                                style.text_secondary,
                                style.text_primary,
                                8.0,
                            )
                            .clicked()
                            {
                                *open = false;
                                closed = true;
                            }
                        });
                    });

                    ui.add_space(12.0);
                    let div_col = c32_with_alpha(style.text_primary, if style.is_light { 20 } else { 16 });
                    let (div_r, _) = ui.allocate_exact_size(Vec2::new(card_w, 1.0), Sense::hover());
                    ui.painter().rect_filled(div_r, 0.0, div_col);
                    ui.add_space(10.0);

                    ScrollArea::vertical()
                        .max_height(max_list_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let row_w = (card_w - 14.0).max(200.0);
                            for (i, entry) in WHATS_NEW_ITEMS.iter().enumerate() {
                                let is_latest = i == 0;
                                let title = loc(entry.title_en, entry.title_ru);
                                let desc = loc(entry.desc_en, entry.desc_ru);

                                if is_latest {
                                    let hero_fill = lerp_color(
                                        style.card_bg,
                                        style.accent,
                                        if style.is_light { 0.07 } else { 0.12 },
                                    );
                                    let (frame_r, _) = Frame::new()
                                        .fill(hero_fill)
                                        .stroke(Stroke::new(1.0, c32_with_alpha(style.accent, if style.is_light { 68 } else { 88 })))
                                        .corner_radius(CornerRadius::same(13))
                                        .inner_margin(Margin::symmetric(14, 12))
                                        .show(ui, |ui| {
                                            ui.set_width((row_w - 28.0).max(160.0));
                                            ui.horizontal(|ui| {
                                                let (box_r, _) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::hover());
                                                ui.painter().rect(
                                                    box_r,
                                                    CornerRadius::same(9),
                                                    c32_with_alpha(style.accent, if style.is_light { 34 } else { 42 }),
                                                    Stroke::new(1.0, c32_with_alpha(style.accent, 96)),
                                                    StrokeKind::Inside,
                                                );
                                                draw_icon(ui.painter(), box_r.shrink(7.0), entry.icon, style.accent);
                                                ui.add_space(6.0);
                                                ui.vertical(|ui| {
                                                    ui.horizontal(|ui| {
                                                        Frame::new()
                                                            .fill(style.accent)
                                                            .corner_radius(CornerRadius::same(5))
                                                            .inner_margin(Margin::symmetric(6, 1))
                                                            .show(ui, |ui| {
                                                                ui.label(txt_bold(
                                                                    loc("NEW", "НОВОЕ"),
                                                                    9.5,
                                                                    best_fg(style.accent),
                                                                ));
                                                            });
                                                        if let Some(v) = entry.version_tag {
                                                            ui.label(txt_med(
                                                                format!("v{v}"),
                                                                11.0,
                                                                style.text_secondary,
                                                            ));
                                                        }
                                                    });
                                                    ui.add_space(2.0);
                                                    ui.label(txt_bold(title, 13.5, style.text_primary));
                                                });
                                            });
                                            ui.add_space(6.0);
                                            ui.label(txt_reg(desc, 11.8, style.text_secondary));
                                        })
                                        .response
                                        .rect
                                        .split_top_bottom_at_fraction(0.0);
                                    let _ = frame_r;
                                    ui.add_space(10.0);
                                } else {
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(row_w, 0.0),
                                        Layout::left_to_right(Align::Min),
                                        |ui| {
                                            let (box_r, _) =
                                                ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                                            ui.painter().rect_filled(
                                                box_r,
                                                CornerRadius::same(9),
                                                c32_with_alpha(style.text_primary, if style.is_light { 12 } else { 14 }),
                                            );
                                            draw_icon(
                                                ui.painter(),
                                                box_r.shrink(7.0),
                                                entry.icon,
                                                style.text_primary,
                                            );
                                            ui.add_space(8.0);
                                            ui.vertical(|ui| {
                                                ui.set_max_width((row_w - 46.0).max(140.0));
                                                ui.horizontal(|ui| {
                                                    ui.label(txt_semi(title, 12.8, style.text_primary));
                                                    if let Some(v) = entry.version_tag {
                                                        ui.label(txt_med(
                                                            format!("v{v}"),
                                                            10.5,
                                                            style.text_secondary,
                                                        ));
                                                    }
                                                });
                                                ui.add_space(2.0);
                                                ui.label(txt_reg(desc, 11.4, style.text_secondary));
                                            });
                                        },
                                    );
                                    if i + 1 < WHATS_NEW_ITEMS.len() {
                                        ui.add_space(8.0);
                                        let (sr, _) = ui.allocate_exact_size(
                                            Vec2::new(row_w, 1.0),
                                            Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            sr,
                                            0.0,
                                            c32_with_alpha(style.text_primary, if style.is_light { 14 } else { 11 }),
                                        );
                                        ui.add_space(8.0);
                                    }
                                }
                            }
                        });

                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        ui.label(txt_reg(
                            loc("Rustsound · Release notes", "Rustsound · История изменений"),
                            11.0,
                            style.text_secondary,
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui
                                .add(
                                    egui::Button::new(txt_semi(
                                        loc("Continue", "Продолжить"),
                                        13.0,
                                        best_fg(style.accent),
                                    ))
                                    .fill(style.accent)
                                    .corner_radius(br)
                                    .min_size(Vec2::new(132.0, 36.0)),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .clicked()
                            {
                                *open = false;
                                closed = true;
                            }
                        });
                    });
                });
        });

    closed
}
