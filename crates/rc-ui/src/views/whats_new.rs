use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::icons::{Icon, draw_brand_logo, draw_icon};
use crate::kit::{contrast_fg, icon_btn};
use egui::{
    Align, Align2, Area, Color32, Context, CornerRadius, CursorIcon, Frame, Id, Key, Layout,
    Margin, Order, ScrollArea, Sense, Stroke, Vec2,
};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

pub const WHATS_NEW_ITEMS: &[(Icon, &str, &str)] = &[
    (
        Icon::Sparkles,
        "Rustsound 1.2.3 · Плавный запуск, иконка, обои и виджеты",
        "Компактное стартовое окно по центру (460×300) сначала подгружает миксы, ленту и лайки (до 5 сек.), а затем плавно раскрывается в полное окно по центру экрана. Повышена чёткость логотипа Rustsound в шапке, сплеше, трее, панели задач и установщике. Исправлены залипающие встроенные обои и матовое стекло Acrylic, добавлен сброс в 1 клик «Без обоев / Чистый фон», исправлены виджеты рабочего стола и добавлена кнопка поддержки разработчика (ЮMoney) внизу настроек.",
    ),
    (
        Icon::Shield,
        "Rustsound 1.2.2 · Вход, лайки и одно окно",
        "Плеер теперь всегда внутри главного окна. Музыка не заикается, когда открываешь тяжёлые программы. Вход работает в любом браузере на Chromium или Firefox и запоминается. Если SoundCloud просит проверку при лайке, открывается окно с треком: нажми лайк там, и программа его увидит. Добавлен режим WS-прокси, убран прогресс на значке в панели задач.",
    ),
    (
        Icon::Flame,
        "Rustsound 1.2.1 · Рилсы",
        "Листай колёсиком или стрелками. Новые рекомендации подгружаются заранее. Обновление сохраняет список недавних треков, чтобы они не вернулись в следующую подборку.",
    ),
    (
        Icon::Sparkles,
        "Эквалайзер и оформление",
        "Выбирай 10, 15 или 31 полосу, вставляй фильтры PK из Equalizer APO и сохраняй раскладки в студии. Громкость теперь применяется до лимитера.",
    ),
    (
        Icon::Shield,
        "Rustsound 1.2.0 — автоподхват аккаунта и экран входа SoundCloud",
        "Автоматический подхват аккаунта SoundCloud из установленных браузеров, экран входа 1-в-1 с сайтом SoundCloud, быстрый вход по cookie и настройка обхода/прокси прямо на экране входа.",
    ),
    (
        Icon::Sparkles,
        "Живой фон: GIF и зацикленные видео",
        "На фон Glass Studio теперь можно ставить не только картинки, но и анимированные GIF, WebP и зацикленные видео (MP4, WebM, MOV, WMV, AVI, MKV) с автоматической паузой при сворачивании.",
    ),
    (
        Icon::Shield,
        "Rustsound 1.1.1 — вход через SoundCloud",
        "Официальная страница входа открывается во временном изолированном профиле браузера; после входа сессия подключается автоматически. Настройки обхода и прокси также применяются к этому окну.",
    ),
    (
        Icon::Sparkles,
        "Свои настройки звука",
        "Сохраняй эквалайзер, скорость и эффекты одним пресетом. Чтобы смягчить перегруз на басах, включи автоматический запас громкости.",
    ),
    (
        Icon::HeartFilled,
        "Лайки и очередь",
        "Кнопка «Слушать всё» загружает оставшиеся страницы и учитывает фильтр и сортировку. В ленте можно оставить только репосты.",
    ),
    (
        Icon::Sparkles,
        "Rustsound 1.1.0 — визуальный апгрейд и стабильность",
        "Стартовое сплеш-окно по центру с плавным раскрытием, сглаженное меню трея со шрифтом Onest, скользящая анимация плашки сайдбара и обновлённый нижний плеер без обрезки тултипов.",
    ),
    (
        Icon::Lyrics,
        "Ручная синхронизация текста",
        "Расставляйте таймкоды строк и слов, импортируйте и экспортируйте LRC.",
    ),
    (
        Icon::HeartFilled,
        "Discord Rich Presence с обложкой трека",
        "Обложка текущего трека 500×500, прогресс-бар прослушивания, кнопка перехода на SoundCloud и корректное обновление статуса при паузе и завершении.",
    ),
    (
        Icon::Shield,
        "Браузер по умолчанию, CAPTCHA и сетевые настройки",
        "Ссылки и вход открываются вкладкой в реальном браузере по умолчанию (с запасным режимом обхода без VPN), защита от дублей плейлистов, ускоренный старт потоков и исправленные миксы.",
    ),
    (
        Icon::Sliders,
        "Производительность и исправления",
        "Снижена нагрузка в простое на Главной и экране входа, исправлены лимиты памяти Ultra-Lite, добавлены недостающие переводы Zen-режима и текста.",
    ),
];

pub fn render_whats_new_modal(ctx: &Context, open: &mut bool) -> bool {
    if !*open {
        return false;
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        *open = false;
        return true;
    }

    let mut closed = false;
    let screen = ctx.content_rect();

    Area::new(Id::unique("whats_new_bg"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let r = ui.allocate_rect(screen, Sense::click());
            ui.painter()
                .rect_filled(screen, 0.0, Color32::from_rgba_unmultiplied(6, 7, 10, 155));
            if r.clicked() {
                *open = false;
                closed = true;
            }
        });

    Area::new(Id::unique("whats_new_modal"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .show(ctx, |ui| {
            let card_w = 456.0_f32.min(screen.width() - 48.0);
            let max_list_h = (screen.height() - 220.0).clamp(180.0, 340.0);

            Frame::new()
                .fill(Color32::from_rgba_unmultiplied(15, 16, 21, 244))
                .stroke(Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                ))
                .corner_radius(CornerRadius::same(20))
                .inner_margin(Margin::symmetric(22, 18))
                .shadow(egui::Shadow {
                    offset: [0, 14],
                    blur: 36,
                    spread: 0,
                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 140),
                })
                .show(ui, |ui| {
                    ui.set_width(card_w);

                    // Clean header: logo + title + subtle version pill + close X
                    ui.horizontal(|ui| {
                        let (lr, _) = ui.allocate_exact_size(Vec2::new(26.0, 18.0), Sense::hover());
                        draw_brand_logo(ctx, ui.painter(), lr, Color32::WHITE);
                        ui.add_space(4.0);
                        ui.label(txt_bold(
                            loc("What's New", "Что нового"),
                            17.5,
                            Color32::WHITE,
                        ));
                        ui.add_space(4.0);
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(255, 255, 255, 14))
                            .corner_radius(CornerRadius::same(6))
                            .inner_margin(Margin::symmetric(7, 2))
                            .show(ui, |ui| {
                                ui.label(txt_med(
                                    format!("v{APP_VERSION}"),
                                    11.0,
                                    Color32::from_rgb(176, 182, 196),
                                ));
                            });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_btn(
                                ui,
                                "wn_close_x",
                                Icon::Close,
                                Vec2::splat(26.0),
                                12.0,
                                Color32::TRANSPARENT,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                                Color32::from_rgb(156, 162, 176),
                                Color32::WHITE,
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
                    let div_col = Color32::from_rgba_unmultiplied(255, 255, 255, 14);
                    let (div_r, _) = ui.allocate_exact_size(Vec2::new(card_w, 1.0), Sense::hover());
                    ui.painter().rect_filled(div_r, 0.0, div_col);
                    ui.add_space(8.0);

                    ScrollArea::vertical()
                        .max_height(max_list_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            let row_w = (card_w - 18.0).max(200.0);
                            for (i, (ic, title, desc)) in WHATS_NEW_ITEMS.iter().enumerate() {
                                ui.allocate_ui_with_layout(
                                    Vec2::new(row_w, 0.0),
                                    Layout::left_to_right(Align::Min),
                                    |ui| {
                                        let (box_r, _) =
                                            ui.allocate_exact_size(Vec2::splat(30.0), Sense::hover());
                                        ui.painter().rect_filled(
                                            box_r,
                                            CornerRadius::same(9),
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 12),
                                        );
                                        draw_icon(
                                            ui.painter(),
                                            box_r.shrink(7.0),
                                            *ic,
                                            Color32::from_rgb(232, 236, 244),
                                        );
                                        ui.add_space(8.0);
                                        ui.vertical(|ui| {
                                            ui.set_max_width((row_w - 46.0).max(140.0));
                                            ui.label(txt_semi(*title, 13.0, Color32::WHITE));
                                            ui.add_space(1.0);
                                            ui.label(txt_reg(
                                                *desc,
                                                11.5,
                                                Color32::from_rgb(152, 158, 174),
                                            ));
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
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 9),
                                    );
                                    ui.add_space(8.0);
                                }
                            }
                        });

                    ui.add_space(14.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let btn_bg = Color32::WHITE;
                        if ui
                            .add(
                                egui::Button::new(txt_semi(
                                    loc("Continue", "Продолжить"),
                                    13.0,
                                    contrast_fg(btn_bg),
                                ))
                                .fill(btn_bg)
                                .corner_radius(CornerRadius::same(10))
                                .min_size(Vec2::new(124.0, 34.0)),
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

    closed
}
