use crate::fonts::{txt_bold, txt_med, txt_reg, txt_semi};
use crate::i18n::loc;
use crate::icons::Icon;
use crate::images::ImageStore;
use crate::kit::{contrast_fg, icon_btn, pill_btn};
use crate::state::DataHub;
use crate::theme::SC_ORANGE;
use crate::widgets::{draw_artwork, format_time_ms};
use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, ScrollArea, Stroke, Ui, Vec2};
use rc_audio::AudioEngine;
use rc_core::UserProfile;
use std::sync::Arc;

/// Система друзей и сообщества SoundCloud: взаимные друзья, подписки, подписчики + «Что слушает друг».
#[allow(clippy::too_many_arguments)]
pub fn render_friends_page(
    ui: &mut Ui,
    hub: &mut DataHub,
    audio: &Arc<AudioEngine>,
    images: &mut ImageStore,
    accent: Color32,
    surface: Color32,
    border: Color32,
    text_primary: Color32,
    text_secondary: Color32,
) {
    let tab_id = ui.scope_id().with("friends_tab_idx");
    let mut tab_idx: usize = ui.data(|d| d.get_temp(tab_id).unwrap_or(0));
    let brand_hi = if accent == Color32::WHITE {
        SC_ORANGE
    } else {
        accent
    };

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.label(txt_bold(
            loc("Friends & Community", "Друзья и Сообщество"),
            24.0,
            text_primary,
        ));
        ui.add_space(12.0);
        if pill_btn(
            ui,
            "friends_refresh",
            loc("Refresh", "Обновить"),
            Some(Icon::Refresh),
            Vec2::new(112.0, 30.0),
            Color32::from_rgba_unmultiplied(255, 255, 255, 14),
            Color32::from_rgba_unmultiplied(255, 255, 255, 28),
            text_primary,
            None,
            15.0,
        )
        .clicked()
        {
            hub.load_social();
        }
    });

    ui.add_space(10.0);
    ui.horizontal_wrapped(|ui| {
        let tabs = [
            format!(
                "{} ({})",
                loc("Mutual Friends", "Взаимные друзья"),
                hub.social.mutual_friends.len()
            ),
            format!(
                "{} ({})",
                loc("Following", "Подписки"),
                hub.social.followings.len()
            ),
            format!(
                "{} ({})",
                loc("Followers", "Подписчики"),
                hub.social.followers.len()
            ),
        ];
        for (i, lbl) in tabs.iter().enumerate() {
            let act = tab_idx == i;
            let bg = if act { Color32::WHITE } else { surface };
            if pill_btn(
                ui,
                ("fr_tab", i),
                lbl,
                None,
                Vec2::new(136.0, 30.0),
                bg,
                if act {
                    Color32::from_rgb(232, 232, 238)
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 24)
                },
                if act { contrast_fg(bg) } else { text_primary },
                Some(border),
                15.0,
            )
            .clicked()
            {
                tab_idx = i;
                ui.data_mut(|d| d.insert_temp(tab_id, tab_idx));
            }
        }
    });

    ui.add_space(14.0);

    if hub.loading_social {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(txt_reg(
                loc(
                    "Loading friends from SoundCloud...",
                    "Загружаем друзей из SoundCloud...",
                ),
                13.5,
                text_secondary,
            ));
        });
        return;
    }

    let users: Vec<UserProfile> = match tab_idx {
        0 => hub.social.mutual_friends.clone(),
        1 => hub.social.followings.clone(),
        _ => hub.social.followers.clone(),
    };

    let avail_w = ui.available_width().max(560.0);
    let left_w = (avail_w * 0.48).max(280.0);
    let right_w = (avail_w - left_w - 16.0).max(260.0);

    ui.horizontal_top(|ui| {
        // Левая колонка: список друзей / подписок
        Frame::new()
            .fill(surface)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(left_w - 28.0);
                    ScrollArea::vertical()
                        .id_salt(("friends_list_scroll", tab_idx))
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if users.is_empty() {
                                ui.add_space(20.0);
                                ui.label(txt_reg(
                                    loc("Nobody here yet. Follow artists & friends to see them here!", "Здесь пока пусто — подписывайся на друзей и артистов!"),
                                    13.0,
                                    text_secondary,
                                ));
                            }
                            for u in &users {
                                let selected = hub.selected_friend.as_ref().is_some_and(|sf| sf.id == u.id);
                                let following = hub.followed_ids.contains(&u.id);
                                Frame::new()
                                    .fill(if selected {
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 18)
                                    } else {
                                        Color32::TRANSPARENT
                                    })
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let av = u.avatar_hq();
                                            draw_artwork(ui, images, av.as_deref(), 44.0, 22.0, brand_hi, false);
                                            ui.add_space(10.0);
                                            ui.vertical(|ui| {
                                                if ui
                                                    .add(egui::Button::new(txt_semi(u.display_name(), 13.5, text_primary)).frame(false))
                                                    .clicked()
                                                {
                                                    hub.open_friend_activity(u.clone());
                                                }
                                                ui.label(txt_reg(
                                                    format!(
                                                        "{} {} · {} {}",
                                                        u.followers_count,
                                                        loc("followers", "подп."),
                                                        u.track_count,
                                                        loc("tracks", "треков")
                                                    ),
                                                    11.5,
                                                    text_secondary,
                                                ));
                                            });
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let f_bg = if following {
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                                                } else {
                                                    Color32::WHITE
                                                };
                                                if pill_btn(
                                                    ui,
                                                    ("fr_foll", u.id),
                                                    if following { loc("Following", "Вы подписаны") } else { loc("Follow", "Подписаться") },
                                                    None,
                                                    Vec2::new(102.0, 26.0),
                                                    f_bg,
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                                                    if following { text_secondary } else { contrast_fg(f_bg) },
                                                    None,
                                                    13.0,
                                                )
                                                .clicked()
                                                {
                                                    hub.toggle_follow(u.id, u.display_name());
                                                }
                                                if icon_btn(
                                                    ui,
                                                    ("fr_act", u.id),
                                                    Icon::ChevronRight,
                                                    Vec2::splat(26.0),
                                                    14.0,
                                                    Color32::TRANSPARENT,
                                                    Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                                                    text_secondary,
                                                    text_primary,
                                                    6.0,
                                                )
                                                .on_hover_text(loc("See friend's likes & tracks", "Посмотреть что слушает"))
                                                .clicked()
                                                {
                                                    hub.open_friend_activity(u.clone());
                                                }
                                            });
                                        });
                                    });
                                ui.add_space(4.0);
                            }
                            ui.add_space(80.0);
                        });
                });
            });

        ui.add_space(16.0);

        // Правая колонка: «Что слушает друг» (последние лайки и релизы выбранного друга)
        Frame::new()
            .fill(surface)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(right_w - 32.0);
                    if let Some(ref friend) = hub.selected_friend.clone() {
                        ui.horizontal(|ui| {
                            let av = friend.avatar_hq();
                            draw_artwork(ui, images, av.as_deref(), 48.0, 24.0, brand_hi, false);
                            ui.add_space(10.0);
                            ui.vertical(|ui| {
                                ui.label(txt_bold(friend.display_name(), 16.0, text_primary));
                                ui.label(txt_reg(loc("Recent likes & tracks", "Недавние лайки и треки"), 12.0, text_secondary));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if pill_btn(
                                    ui,
                                    "fr_open_prof",
                                    loc("Profile", "Профиль"),
                                    None,
                                    Vec2::new(84.0, 28.0),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 16),
                                    Color32::from_rgba_unmultiplied(255, 255, 255, 30),
                                    text_primary,
                                    None,
                                    14.0,
                                )
                                .clicked()
                                {
                                    hub.open_artist(friend.id);
                                }
                            });
                        });
                        ui.add_space(12.0);
                        if hub.loading_friend_activity {
                            ui.spinner();
                        } else if hub.friend_activity.is_empty() {
                            ui.label(txt_reg(loc("No public likes or tracks.", "Нет открытых лайков или треков."), 13.0, text_secondary));
                        } else {
                            let tracks_clone = hub.friend_activity.clone();
                            ScrollArea::vertical()
                                .id_salt(("friend_act_scroll", friend.id))
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    for (idx, tr) in tracks_clone.iter().enumerate() {
                                        ui.horizontal(|ui| {
                                            draw_artwork(ui, images, tr.small_artwork_url().as_deref(), 38.0, 6.0, brand_hi, false);
                                            ui.add_space(8.0);
                                            ui.vertical(|ui| {
                                                if ui
                                                    .add(egui::Button::new(txt_med(&tr.title, 13.0, text_primary)).frame(false))
                                                    .clicked()
                                                {
                                                    audio.play_queue(tracks_clone.clone(), idx);
                                                }
                                                ui.label(txt_reg(
                                                    format!("{} · {}", tr.user.display_name(), format_time_ms(tr.duration_ms())),
                                                    11.5,
                                                    text_secondary,
                                                ));
                                            });
                                        });
                                        ui.add_space(6.0);
                                    }
                                    ui.add_space(80.0);
                                });
                        }
                    } else {
                        ui.add_space(40.0);
                        ui.vertical_centered(|ui| {
                            ui.label(txt_semi(loc("Select a friend on the left", "Выбери друга слева"), 15.0, text_primary));
                            ui.add_space(6.0);
                            ui.label(txt_reg(
                                loc("See their latest liked tracks and listen together!", "Посмотри, какие треки они лайкнули и загрузили!"),
                                12.5,
                                text_secondary,
                            ));
                        });
                    }
                });
            });
    });
}
