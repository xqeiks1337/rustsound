use super::*;

fn clamp_classic_queue_width(raw: f32, inner_w: f32) -> f32 {
    let max_w = if inner_w.is_finite() {
        (inner_w * 0.4).clamp(0.0, 460.0)
    } else {
        460.0
    };
    let min_w = 200.0_f32.min(max_w);
    let safe_raw = if raw.is_finite() { raw } else { min_w };
    safe_raw.clamp(min_w, max_w)
}

impl RustsoundApp {
    /// =========================================================================
    /// РЕЖИМ 1 (ПО УМОЛЧАНИЮ): SOUNDCLOUD CLASSIC — 1-в-1 к живому `soundcloud.com`!
    /// =========================================================================
    pub(super) fn render_classic_mode(
        &mut self,
        root_ui: &mut Ui,
        ctx: &Context,
        snap: &PlaybackSnapshot,
    ) {
        let is_light = self.theme.classic_variant == ClassicVariant::Light;
        let (
            page_bg,
            surface_btn,
            surface_hover,
            card_stroke,
            text_primary,
            text_secondary,
            wave_unplayed,
        ) = if is_light {
            (
                Color32::WHITE,
                Color32::from_rgb(242, 242, 242),
                Color32::from_rgb(228, 228, 232),
                Color32::from_rgb(232, 232, 235),
                Color32::from_rgb(18, 18, 18),
                Color32::from_rgb(102, 102, 102),
                Color32::from_rgb(180, 180, 185),
            )
        } else {
            (
                SC_BG_DARK,
                SC_SURFACE_DARK,
                Color32::from_gray(44),
                Color32::from_rgba_unmultiplied(255, 255, 255, 20),
                Color32::WHITE,
                SC_TEXT_SECONDARY_DARK,
                Color32::from_rgba_unmultiplied(255, 255, 255, 220),
            )
        };

        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let telem = self.hub.api.net().telemetry_snapshot();

        // Ensure opaque main-window fill even when clear_color is transparent for secondary viewports.
        ctx.layer_painter(egui::LayerId::background()).rect_filled(
            ctx.content_rect(),
            0.0,
            page_bg,
        );

        // 1. ЕДИНАЯ 46px ВЕРХНЯЯ ШАПКА `#121212` (1-в-1 к сайту + интегрированное перетаскивание и кнопки окна!)
        Panel::top("sc_unified_header")
            .exact_size(52.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(page_bg)
                    .stroke(Stroke::new(1.0, card_stroke))
                    .inner_margin(Margin::symmetric(18, 0)),
            )
            .show(root_ui, |ui| {
                let drag_resp = ui.interact(
                    ui.max_rect(),
                    Id::unique("sc_hdr_drag"),
                    Sense::click_and_drag(),
                );
                let mut hdr_ctrl_busy = false;

                ui.horizontal_centered(|ui| {
                    // Razor-sharp HD Logo + pure white Rustsound wordmark + Back/Forward navigation
                    let (logo_r, logo_resp) =
                        ui.allocate_exact_size(Vec2::new(34.0, 24.0), Sense::click());
                    draw_brand_logo(ctx, ui.painter(), logo_r, text_primary);
                    let wm_resp = ui.add(
                        egui::Button::new(rustsound_wordmark_job(14.5, 1.0, 1.0, false))
                            .frame(false),
                    );
                    hdr_ctrl_busy |= logo_resp.hovered() || wm_resp.hovered();
                    if logo_resp.clicked() || wm_resp.clicked() {
                        self.hub.navigate_to(NavPage::Home);
                    }

                    ui.add_space(6.0);
                    let back_r = icon_btn(
                        ui,
                        "cl_nav_back",
                        Icon::ArrowLeft,
                        Vec2::splat(26.0),
                        13.5,
                        Color32::TRANSPARENT,
                        surface_hover,
                        if self.hub.can_go_back() {
                            text_primary
                        } else {
                            c32_with_alpha(text_secondary, 85)
                        },
                        text_primary,
                        6.0,
                    )
                    .on_hover_text(loc("Back (Mouse4 / Alt+←)", "Назад (Mouse4 / Alt+←)"));
                    hdr_ctrl_busy |= back_r.hovered() || back_r.is_pointer_button_down_on();
                    if back_r.clicked() {
                        self.hub.go_back();
                    }
                    let fwd_r = icon_btn(
                        ui,
                        "cl_nav_fwd",
                        Icon::ArrowRight,
                        Vec2::splat(26.0),
                        13.5,
                        Color32::TRANSPARENT,
                        surface_hover,
                        if self.hub.can_go_forward() {
                            text_primary
                        } else {
                            c32_with_alpha(text_secondary, 85)
                        },
                        text_primary,
                        6.0,
                    )
                    .on_hover_text(loc("Forward (Mouse5 / Alt+→)", "Вперёд (Mouse5 / Alt+→)"));
                    hdr_ctrl_busy |= fwd_r.hovered() || fwd_r.is_pointer_button_down_on();
                    if fwd_r.clicked() {
                        self.hub.go_forward();
                    }

                    ui.add_space(8.0);

                    // Top navigation tabs (Home, Feed, Reels, Friends, Library, Recap) with sliding underline
                    let mut active_tab_rect: Option<Rect> = None;
                    for nav in [
                        NavPage::Home,
                        NavPage::Feed,
                        NavPage::Reels,
                        NavPage::Friends,
                        NavPage::Library,
                        NavPage::Stats,
                    ] {
                        let t = nav.title();
                        let active = self.hub.page == nav;
                        let tab_r = crate::kit::sc_nav_tab_plain(
                            ui,
                            &t,
                            active,
                            46.0,
                            text_primary,
                            text_secondary,
                        );
                        if active {
                            active_tab_rect = Some(tab_r.rect);
                        }
                        hdr_ctrl_busy |= tab_r.hovered() || tab_r.is_pointer_button_down_on();
                        if tab_r.clicked() {
                            self.hub.navigate_to(nav);
                            if nav == NavPage::Library
                                && self.hub.library_tab == LibraryTab::Offline
                            {
                                self.hub.reload_offline_list();
                            }
                        }
                    }
                    if let Some(tr) = active_tab_rect {
                        let anim_id = Id::unique("classic_nav_underline");
                        let animate = !self.hub.prefs.performance_profile.is_lite();
                        let dt = ui.input(|i| i.unstable_dt).clamp(0.001, 0.05);
                        let target_l = tr.left() + 6.0;
                        let target_w = (tr.width() - 12.0).max(8.0);
                        let prev: Option<(f32, f32)> = ui.ctx().data(|d| d.get_temp(anim_id));
                        let (cl, cw) = match prev {
                            Some((pl, pw)) if animate => (
                                crate::anim::exp_smooth(pl, target_l, 19.0, dt),
                                crate::anim::exp_smooth(pw, target_w, 19.0, dt),
                            ),
                            _ => (target_l, target_w),
                        };
                        let settled = (cl - target_l).abs() < 0.35 && (cw - target_w).abs() < 0.35;
                        let (fl, fw) = if settled {
                            (target_l, target_w)
                        } else {
                            (cl, cw)
                        };
                        ui.ctx().data_mut(|d| d.insert_temp(anim_id, (fl, fw)));
                        if !settled {
                            ui.ctx()
                                .request_repaint_after(std::time::Duration::from_millis(16));
                        }
                        ui.painter().rect_filled(
                            Rect::from_min_size(
                                Pos2::new(fl, tr.bottom() - 2.0),
                                Vec2::new(fw, 2.0),
                            ),
                            CornerRadius::same(1),
                            text_primary,
                        );
                    }

                    ui.add_space(14.0);

                    // Flat search box with Live Search Preview v2
                    let sw = (ui.available_width() - 330.0).clamp(160.0, 340.0);
                    let s_out = sc_search_box(
                        ui,
                        &mut self.hub.search_query,
                        &tr("search.placeholder"),
                        sw,
                        surface_btn,
                        text_primary,
                        text_secondary,
                        4.0,
                    );
                    hdr_ctrl_busy |= s_out.focused || ui.rect_contains_pointer(s_out.rect);
                    if s_out.changed {
                        self.hub.notify_search_edited();
                        self.hub.search_anchor_rect = Some(s_out.rect);
                    } else if s_out.focused {
                        self.hub.search_anchor_rect = Some(s_out.rect);
                        if !self.hub.recent_searches.is_empty()
                            || self.hub.search_query.trim().chars().count() >= 2
                        {
                            self.hub.show_search_preview = true;
                        }
                    }
                    if s_out.submitted {
                        self.hub.run_search();
                    }

                    // Правая часть шапки: профиль, индикатор сети, настройки, мини-плеер и кнопки окна
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        hdr_ctrl_busy |=
                            self.draw_window_controls(ui, ctx, text_secondary, surface_hover, true);

                        ui.add_space(6.0);

                        let mini_r = icon_btn(
                            ui,
                            "hdr_mini",
                            Icon::Pin,
                            Vec2::splat(30.0),
                            15.0,
                            Color32::TRANSPARENT,
                            surface_hover,
                            text_secondary,
                            text_primary,
                            6.0,
                        )
                        .on_hover_text("Мини-плеер поверх окон (Ctrl+M)");
                        hdr_ctrl_busy |= mini_r.hovered() || mini_r.is_pointer_button_down_on();
                        if mini_r.clicked() {
                            self.toggle_mini_player(ctx);
                        }

                        let set_r = icon_btn(
                            ui,
                            "hdr_settings",
                            Icon::Settings,
                            Vec2::splat(30.0),
                            15.5,
                            if self.hub.page == NavPage::Settings {
                                surface_btn
                            } else {
                                Color32::TRANSPARENT
                            },
                            surface_hover,
                            if self.hub.page == NavPage::Settings {
                                text_primary
                            } else {
                                text_secondary
                            },
                            text_primary,
                            6.0,
                        )
                        .on_hover_text("Настройки и переключение на наш Glass-дизайн");
                        hdr_ctrl_busy |= set_r.hovered() || set_r.is_pointer_button_down_on();
                        if set_r.clicked() {
                            self.hub.page = NavPage::Settings;
                        }

                        let net_col = if telem.connected_ok {
                            Color32::from_rgb(52, 211, 153)
                        } else {
                            Color32::from_rgb(245, 180, 65)
                        };
                        let net_r = icon_btn(
                            ui,
                            "hdr_net",
                            Icon::Shield,
                            Vec2::splat(30.0),
                            14.5,
                            Color32::TRANSPARENT,
                            surface_hover,
                            net_col,
                            net_col,
                            6.0,
                        )
                        .on_hover_text(format!("РФ Анти-Блок: {}", telem.status_label));
                        hdr_ctrl_busy |= net_r.hovered() || net_r.is_pointer_button_down_on();
                        if net_r.clicked() {
                            self.hub.page = NavPage::Settings;
                        }

                        if let Some(prof) = self.hub.api.current_profile() {
                            ui.add_space(6.0);
                            let short: String = prof.display_name().chars().take(18).collect();
                            let pr = ui.add(
                                egui::Button::new(txt_med(short, 12.5, text_secondary))
                                    .frame(false),
                            );
                            hdr_ctrl_busy |= pr.hovered() || pr.is_pointer_button_down_on();
                            if pr.clicked() {
                                self.hub.open_artist(prof.id);
                            }
                        }
                    });
                });
                if !hdr_ctrl_busy && drag_resp.drag_started_by(egui::PointerButton::Primary) {
                    crate::win_dwm::start_window_drag(self.hwnd, ctx);
                }
                if !hdr_ctrl_busy && drag_resp.double_clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_max));
                }
            });

        // 2. ТОНКАЯ 48px НИЖНЯЯ ПОЛОСА ПЛЕЕРА `#303030` (скрывается, когда активно отдельное окно-капсула)
        if !self.linked_capsule_active {
            let mut pop_out_capsule = false;
            let bar_resp = Panel::bottom("sc_sticky_player")
                .exact_size(54.0)
                .resizable(false)
                .show_separator_line(false)
                .frame(
                    Frame::new()
                        .fill(if is_light {
                            Color32::from_rgb(243, 243, 243)
                        } else {
                            SC_SURFACE_DARK
                        })
                        .stroke(Stroke::new(1.0, card_stroke))
                        .inner_margin(Margin::symmetric(20, 0)),
                )
                .show(root_ui, |ui| {
                    self.draw_soundcloud_bottom_player(
                        ui,
                        snap,
                        text_primary,
                        text_secondary,
                        surface_hover,
                        text_primary,
                    );
                })
                .response;
            bar_resp.container_context_menu(|ui| {
                if ui
                    .button(loc(
                        "Pop out to separate capsule window",
                        "Вынести в отдельное окно-капсулу",
                    ))
                    .clicked()
                {
                    pop_out_capsule = true;
                    ui.close();
                }
            });
            if pop_out_capsule {
                self.glass_layout.linked_capsule.enabled = true;
                let p = self.glass_layout.panel_mut(PanelKind::Player);
                p.detached = false;
                p.dynamic_island = false;
                let _ = self
                    .hub
                    .api
                    .storage()
                    .set_json("glass_layout_v1", &self.glass_layout);
            }
        }

        // 3. ОСНОВНАЯ ЦЕНТРИРОВАННАЯ ОБЛАСТЬ (с настоящим воздухом и правым прозрачным сайдбаром!)
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(page_bg)
                    .inner_margin(Margin::symmetric(24, 20)),
            )
            .show(root_ui, |ui| {
                let avail_w = ui.available_width();
                let avail_h = ui.available_height().max(200.0);
                let max_content_w = 1140.0_f32;
                let side_pad = ((avail_w - max_content_w) * 0.5).max(0.0);
                let inner_w = avail_w.min(max_content_w);

                ui.allocate_ui_with_layout(
                    Vec2::new(avail_w, avail_h),
                    Layout::left_to_right(Align::TOP),
                    |ui| {
                        if side_pad > 1.0 {
                            ui.add_space(side_pad);
                        }

                        if self.hub.page == NavPage::Settings {
                            ui.allocate_ui_with_layout(
                                Vec2::new(inner_w, avail_h),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    let gm_act = self.game_mode.is_active();
                                    let failed_hotkeys = self.hotkeys_handle.failed_actions();
                                    let mut extras = SettingsExtras {
                                        language: &mut self.language,
                                        game_mode: &mut self.game_mode.config,
                                        glass_layout: &mut self.glass_layout,
                                        desktop_widgets: &mut self.desktop_widgets,
                                        listenbrainz_token: &mut self.listenbrainz_token,
                                        capturing_hotkey: &mut self.capturing_hotkey,
                                        failed_hotkeys: &failed_hotkeys,
                                        perf: &self.perf,
                                        game_mode_active: gm_act,
                                        layout_dirty: false,
                                        widgets_dirty: false,
                                        game_mode_dirty: false,
                                        language_dirty: false,
                                    };
                                    let changed = render_settings_view(
                                        ui,
                                        &mut self.hub,
                                        &self.audio,
                                        &mut self.images,
                                        &mut self.theme,
                                        &mut self.studio_drawer,
                                        &mut self.discord_enabled,
                                        &mut extras,
                                        text_primary,
                                        if is_light {
                                            Color32::from_rgb(246, 246, 248)
                                        } else {
                                            Color32::from_rgb(24, 24, 27)
                                        },
                                        card_stroke,
                                        text_primary,
                                        text_secondary,
                                        10.0,
                                    );
                                    let (ld, wd, gd, lang_d) = (
                                        extras.layout_dirty,
                                        extras.widgets_dirty,
                                        extras.game_mode_dirty,
                                        extras.language_dirty,
                                    );
                                    if changed {
                                        self.save_theme();
                                    }
                                    if ld {
                                        let _ = self
                                            .hub
                                            .api
                                            .storage()
                                            .set_json("glass_layout_v1", &self.glass_layout);
                                    }
                                    if wd {
                                        let _ = self
                                            .hub
                                            .api
                                            .storage()
                                            .set_json("desktop_widgets_v1", &self.desktop_widgets);
                                    }
                                    self.hotkeys_handle
                                        .set_paused(self.capturing_hotkey.is_some());
                                    if gd {
                                        let _ = self
                                            .hub
                                            .api
                                            .storage()
                                            .set_json("game_mode_cfg_v1", &self.game_mode.config);
                                        self.hotkeys_handle
                                            .reload(self.game_mode.config.hotkeys.clone());
                                    }
                                    if lang_d {
                                        let _ = self
                                            .hub
                                            .api
                                            .storage()
                                            .set_json("ui_language_v1", &self.language);
                                    }
                                },
                            );
                        } else if self.hub.page == NavPage::Stats {
                            ui.allocate_ui_with_layout(
                                Vec2::new(inner_w, avail_h),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    render_stats_page(
                                        ui,
                                        &mut self.stats_page,
                                        &self.hub.api.storage(),
                                        text_primary,
                                        if is_light {
                                            Color32::from_rgb(244, 244, 248)
                                        } else {
                                            Color32::from_rgb(24, 24, 28)
                                        },
                                        card_stroke,
                                        text_primary,
                                        text_secondary,
                                    );
                                },
                            );
                        } else {
                            let show_sidebar = inner_w > 860.0 && !snap.queue.is_empty();
                            let width_id = Id::unique("classic_queue_width");
                            let queue_width = clamp_classic_queue_width(
                                ui.ctx().data_mut(|d| {
                                    *d.get_temp_mut_or_insert_with(width_id, || {
                                        self.hub
                                            .api
                                            .storage()
                                            .get_json::<f32>("classic_queue_width")
                                            .unwrap_or(inner_w * 0.23)
                                    })
                                }),
                                inner_w,
                            );
                            let main_w = if show_sidebar {
                                (inner_w - queue_width - 20.0).max(0.0)
                            } else {
                                inner_w.max(0.0)
                            };

                            ui.allocate_ui_with_layout(
                                Vec2::new(main_w, avail_h),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    // 1st-of-month Monthly Wrapped recap banner
                                    if let Some((ry, rm)) = self.recap_banner {
                                        Frame::new()
                                            .fill(Color32::from_rgba_unmultiplied(255, 85, 0, 34))
                                            .stroke(Stroke::new(
                                                1.0,
                                                Color32::from_rgba_unmultiplied(255, 85, 0, 128),
                                            ))
                                            .corner_radius(CornerRadius::same(10))
                                            .inner_margin(Margin::symmetric(14, 10))
                                            .show(ui, |ui| {
                                                ui.horizontal(|ui| {
                                                    ui.label(txt_bold(
                                                        tr("stats.recap_ready"),
                                                        13.5,
                                                        text_primary,
                                                    ));
                                                    ui.with_layout(
                                                        Layout::right_to_left(Align::Center),
                                                        |ui| {
                                                            if icon_btn(
                                                                ui,
                                                                "recap_x",
                                                                Icon::Close,
                                                                Vec2::splat(22.0),
                                                                12.0,
                                                                Color32::TRANSPARENT,
                                                                surface_hover,
                                                                text_secondary,
                                                                text_primary,
                                                                6.0,
                                                            )
                                                            .clicked()
                                                            {
                                                                mark_monthly_recap_seen(
                                                                    &self.hub.api.storage(),
                                                                    ry,
                                                                    rm,
                                                                );
                                                                self.recap_banner = None;
                                                            }
                                                            if pill_btn(
                                                                ui,
                                                                "recap_open",
                                                                &tr("stats.open_recap"),
                                                                Some(Icon::BarChart),
                                                                Vec2::new(124.0, 26.0),
                                                                Color32::from_rgb(229, 72, 77),
                                                                Color32::from_rgb(240, 88, 92),
                                                                Color32::WHITE,
                                                                None,
                                                                13.0,
                                                            )
                                                            .clicked()
                                                            {
                                                                mark_monthly_recap_seen(
                                                                    &self.hub.api.storage(),
                                                                    ry,
                                                                    rm,
                                                                );
                                                                self.recap_banner = None;
                                                                self.stats_page.period_idx = 1;
                                                                self.hub.page = NavPage::Stats;
                                                            }
                                                        },
                                                    );
                                                });
                                            });
                                        ui.add_space(10.0);
                                    }

                                    let vis = PageVisuals {
                                        is_classic: true,
                                        is_light,
                                        dynamic_accent_active: false,
                                        accent: text_primary,
                                        secondary_accent: if is_light {
                                            Color32::from_rgb(92, 96, 108)
                                        } else {
                                            Color32::from_rgb(176, 182, 196)
                                        },
                                        wave_accent: text_primary,
                                        card_bg: if is_light {
                                            Color32::from_rgb(246, 246, 248)
                                        } else {
                                            SC_HOVER_DARK
                                        },
                                        card_stroke,
                                        surface_btn,
                                        surface_hover,
                                        text_primary,
                                        text_secondary,
                                        wave_unplayed,
                                        card_rounding: 6.0,
                                        button_rounding: 8.0,
                                        glow: 0.0,
                                        wave_style: WaveStyle::ClassicBars,
                                        density: if self.hub.page == NavPage::Feed {
                                            CardDensity::WideWave
                                        } else {
                                            CardDensity::CompactRows
                                        },
                                        show_comments: true,
                                        show_stats: true,
                                        show_genres: true,
                                    };
                                    render_music_page(
                                        ui,
                                        &mut self.hub,
                                        &self.audio,
                                        snap,
                                        &mut self.images,
                                        &self.theme,
                                        &vis,
                                    );
                                },
                            );

                            if show_sidebar {
                                let (handle, drag) =
                                    ui.allocate_exact_size(Vec2::new(20.0, avail_h), Sense::drag());
                                let drag = drag.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                                let grip =
                                    Rect::from_center_size(handle.center(), Vec2::new(3.0, 44.0));
                                ui.painter().rect_filled(
                                    grip,
                                    2.0,
                                    if drag.hovered() || drag.dragged() {
                                        SC_ORANGE
                                    } else {
                                        card_stroke
                                    },
                                );
                                if drag.dragged() || drag.drag_stopped() {
                                    let w = clamp_classic_queue_width(
                                        queue_width - drag.drag_delta().x,
                                        inner_w,
                                    );
                                    ui.ctx().data_mut(|d| d.insert_temp(width_id, w));
                                    if drag.drag_stopped() {
                                        let _ = self
                                            .hub
                                            .api
                                            .storage()
                                            .set_json("classic_queue_width", &w);
                                    }
                                }
                                ui.allocate_ui_with_layout(
                                    Vec2::new(queue_width, avail_h),
                                    Layout::top_down(Align::LEFT),
                                    |ui| {
                                        self.draw_clean_right_sidebar(
                                            ui,
                                            snap,
                                            text_primary,
                                            text_secondary,
                                            text_primary,
                                        );
                                    },
                                );
                            }
                        }
                    },
                );
            });
    }
}

#[cfg(test)]
mod tests {
    use super::clamp_classic_queue_width;

    #[test]
    fn classic_queue_width_never_panics_on_narrow_or_nan_widths() {
        assert_eq!(clamp_classic_queue_width(300.0, 412.0), 164.8);
        assert_eq!(clamp_classic_queue_width(300.0, 0.0), 0.0);
        assert_eq!(clamp_classic_queue_width(-50.0, 412.0), 164.8);
        assert_eq!(clamp_classic_queue_width(f32::NAN, 412.0), 164.8);
        assert_eq!(clamp_classic_queue_width(300.0, f32::NAN), 300.0);
        assert_eq!(clamp_classic_queue_width(100.0, 1200.0), 200.0);
        assert_eq!(clamp_classic_queue_width(900.0, 1600.0), 460.0);
    }
}
