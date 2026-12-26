use super::*;

impl RustsoundApp {
    /// =========================================================================
    /// РЕЖИМ 2 (НАША КАРТОЧКА): OBSIDIAN GLASS STUDIO (Apple Music / Arc DX12)
    /// =========================================================================
    pub(super) fn render_custom_glass_mode(
        &mut self,
        root_ui: &mut Ui,
        ctx: &Context,
        snap: &PlaybackSnapshot,
        accent: Color32,
    ) {
        self.glass_layout.ensure_all_panels();
        let s = self.theme.studio.clone();
        let text_primary = rgba_to_c32(s.text_primary);
        let text_secondary = rgba_to_c32(s.text_secondary);
        let panel_alpha = (s.panel_opacity.clamp(0.18, 0.96) * 225.0) as u8;
        let card_bg = Color32::from_rgba_unmultiplied(
            s.card_tint[0],
            s.card_tint[1],
            s.card_tint[2],
            panel_alpha,
        );
        let dock_bg = Color32::from_rgba_unmultiplied(
            s.card_tint[0].saturating_sub(4),
            s.card_tint[1].saturating_sub(4),
            s.card_tint[2].saturating_sub(3),
            panel_alpha.saturating_add(12),
        );
        let card_stroke = Color32::from_rgba_unmultiplied(
            255,
            255,
            255,
            (s.border_opacity.clamp(0.0, 0.6) * 180.0) as u8,
        );
        let surface_btn = Color32::from_rgba_unmultiplied(255, 255, 255, 16);
        let surface_hover = Color32::from_rgba_unmultiplied(255, 255, 255, 30);
        let edit_stroke = Stroke::new(1.5, c32_with_alpha(accent, 210));
        let show_edit = self.studio_drawer.layout_edit_overlay || self.glass_layout.edit_mode;
        let gap = (s.panel_gap.clamp(4.0, 26.0)) as i8;
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let gm_active = self.game_mode.is_active();
        let mut layout_changed = false;
        let floating_strip = self.has_floating_player_strip();
        let p_cfg = self.glass_layout.panel(PanelKind::Player);
        let desired_h = if s.compact_player {
            p_cfg.size[1].clamp(48.0, 62.0)
        } else {
            p_cfg.size[1].clamp(48.0, 112.0)
        };
        let capsule_padding_y = 8.0;
        let mut body_rect = ctx.content_rect();
        if floating_strip {
            body_rect.max.y = (body_rect.max.y - (desired_h + capsule_padding_y * 2.0))
                .max(body_rect.min.y + 40.0);
            ctx.layer_painter(egui::LayerId::background()).rect_filled(
                body_rect,
                0.0,
                Color32::from_rgb(s.bg_tint[0], s.bg_tint[1], s.bg_tint[2]),
            );
        }

        let allow_os_backdrop = self
            .last_dwm_backdrop
            .is_some_and(|b| b != DwmBackdrop::Solid);
        let bg_painter = ctx.layer_painter(egui::LayerId::background());
        match self.glass_layout.background_mode {
            GlassBackgroundMode::TransparentDesktop => {
                if !allow_os_backdrop {
                    bg_painter.rect_filled(
                        body_rect,
                        0.0,
                        Color32::from_rgb(s.bg_tint[0], s.bg_tint[1], s.bg_tint[2]),
                    );
                }
            }
            GlassBackgroundMode::AcrylicGlass => {
                let tint_alpha = if allow_os_backdrop { 96 } else { 255 };
                bg_painter.rect_filled(
                    body_rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(
                        s.bg_tint[0],
                        s.bg_tint[1],
                        s.bg_tint[2],
                        tint_alpha,
                    ),
                );
            }
            GlassBackgroundMode::Wallpaper => {
                let allow_wallpaper =
                    self.hub.prefs.performance_profile != PerformanceProfile::UltraLite;
                let is_focused = ctx.input(|i| i.viewport().focused.unwrap_or(true))
                    || crate::win_dwm::is_foreground_process_window();
                // Pause live animated wallpapers automatically when unfocused (leaving Rustsound & its
                // attached capsule), in game mode, battery saver, minimized, or animations disabled.
                let live_paused = !is_focused
                    || gm_active
                    || self.game_mode.is_battery_saver_active()
                    || !self.hub.prefs.animations_enabled
                    || ctx.input(|i| i.viewport().minimized.unwrap_or(false));
                let wp_path = s.custom_wallpaper.as_deref().filter(|_| allow_wallpaper);
                let wallpaper = if wp_path.is_some() {
                    self.live_wallpaper
                        .wallpaper_texture(
                            ctx,
                            wp_path,
                            live_paused,
                            is_focused,
                            self.hub.prefs.performance_profile.is_lite(),
                        )
                        .cloned()
                } else {
                    self.live_wallpaper.stop();
                    None
                };
                if let Some(texture) = wallpaper {
                    bg_painter.rect_filled(
                        body_rect,
                        0.0,
                        Color32::from_rgb(s.bg_tint[0], s.bg_tint[1], s.bg_tint[2]),
                    );
                    let size = texture.resolution_vec2();
                    if size.x > 1.0
                        && size.y > 1.0
                        && body_rect.width() > 1.0
                        && body_rect.height() > 1.0
                    {
                        let ratio = (size.x / size.y) / (body_rect.width() / body_rect.height());
                        let uv_size = if ratio > 1.0 {
                            Vec2::new(1.0 / ratio, 1.0)
                        } else {
                            Vec2::new(1.0, ratio)
                        };
                        let uv = Rect::from_center_size(Pos2::new(0.5, 0.5), uv_size);
                        bg_painter.image(texture.id(), body_rect, uv, Color32::from_gray(148));
                        bg_painter.rect_filled(body_rect, 0.0, Color32::from_black_alpha(54));
                    }
                } else if wp_path.is_none()
                    && !gm_active
                    && !self.hub.prefs.performance_profile.is_lite()
                    && s.widgets.show_ambient_glow
                {
                    if !allow_os_backdrop {
                        bg_painter.rect_filled(
                            body_rect,
                            0.0,
                            Color32::from_rgb(s.bg_tint[0], s.bg_tint[1], s.bg_tint[2]),
                        );
                    }
                    self.draw_dx12_glass_backdrop(ctx, accent, false, body_rect);
                } else if !floating_strip {
                    let tint_alpha = if allow_os_backdrop {
                        match s.dwm_backdrop {
                            DwmBackdrop::Transparent => 104,
                            DwmBackdrop::Acrylic => 96,
                            DwmBackdrop::Mica => 136,
                            DwmBackdrop::Solid => 255,
                        }
                    } else {
                        255
                    };
                    bg_painter.rect_filled(
                        body_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(
                            s.bg_tint[0],
                            s.bg_tint[1],
                            s.bg_tint[2],
                            tint_alpha,
                        ),
                    );
                }
            }
        }

        // 2. Frosted 40px Glass Top Header
        let hdr_alpha = if allow_os_backdrop {
            match self.glass_layout.background_mode {
                GlassBackgroundMode::TransparentDesktop => 176,
                GlassBackgroundMode::AcrylicGlass => 182,
                GlassBackgroundMode::Wallpaper => match s.dwm_backdrop {
                    DwmBackdrop::Solid => 235,
                    _ => 188,
                },
            }
        } else {
            245
        };
        Panel::top("glass_top_bar")
            .exact_size(40.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(
                        s.bg_tint[0],
                        s.bg_tint[1],
                        s.bg_tint[2],
                        hdr_alpha,
                    ))
                    .inner_margin(Margin::symmetric(18, 0)),
            )
            .show(root_ui, |ui| {
                let drag_resp = ui.interact(
                    ui.max_rect(),
                    Id::unique("glass_hdr_drag"),
                    Sense::click_and_drag(),
                );
                let mut hdr_ctrl_busy = false;

                ui.horizontal_centered(|ui| {
                    let (cr, _) = ui.allocate_exact_size(Vec2::new(30.0, 21.0), Sense::hover());
                    draw_brand_logo(ctx, ui.painter(), cr, text_primary);
                    ui.add_space(4.0);
                    ui.label(rustsound_wordmark_job(14.0, 1.0, 1.0, false));
                    ui.add_space(6.0);
                    let back_r = icon_btn(
                        ui,
                        "gl_nav_back",
                        Icon::ArrowLeft,
                        Vec2::splat(24.0),
                        13.0,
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
                    .on_hover_text(loc("Back (Mouse4)", "Назад (Mouse4)"));
                    hdr_ctrl_busy |= back_r.hovered() || back_r.is_pointer_button_down_on();
                    if back_r.clicked() {
                        self.hub.go_back();
                    }
                    let fwd_r = icon_btn(
                        ui,
                        "gl_nav_fwd",
                        Icon::ArrowRight,
                        Vec2::splat(24.0),
                        13.0,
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
                    .on_hover_text(loc("Forward (Mouse5)", "Вперёд (Mouse5)"));
                    hdr_ctrl_busy |= fwd_r.hovered() || fwd_r.is_pointer_button_down_on();
                    if fwd_r.clicked() {
                        self.hub.go_forward();
                    }
                    if gm_active {
                        ui.add_space(8.0);
                        Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(255, 85, 0, 32))
                            .stroke(Stroke::new(
                                1.0,
                                Color32::from_rgba_unmultiplied(255, 85, 0, 140),
                            ))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(8, 2))
                            .show(ui, |ui| {
                                ui.label(txt_bold(tr("game.active_badge"), 10.0, SC_ORANGE));
                            });
                    }

                    ui.add_space(14.0);
                    let sw = (ui.available_width() - 410.0).clamp(130.0, 300.0);
                    let s_out = sc_search_box(
                        ui,
                        &mut self.hub.search_query,
                        &tr("search.placeholder_short"),
                        sw,
                        surface_btn,
                        text_primary,
                        text_secondary,
                        8.0,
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

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        hdr_ctrl_busy |=
                            self.draw_window_controls(ui, ctx, text_secondary, surface_hover, true);
                        ui.add_space(6.0);

                        let mini_r = icon_btn(
                            ui,
                            "gl_mini",
                            Icon::Pin,
                            Vec2::splat(28.0),
                            14.0,
                            Color32::TRANSPARENT,
                            surface_hover,
                            text_secondary,
                            text_primary,
                            7.0,
                        )
                        .on_hover_text(tr("player.mini_tooltip"));
                        hdr_ctrl_busy |= mini_r.hovered() || mini_r.is_pointer_button_down_on();
                        if mini_r.clicked() {
                            self.toggle_mini_player(ctx);
                        }

                        let ed_r = pill_btn(
                            ui,
                            "gl_layout_edit",
                            loc("Panels", "Панели"),
                            Some(Icon::Layout),
                            Vec2::new(88.0, 26.0),
                            if show_edit {
                                Color32::WHITE
                            } else {
                                surface_btn
                            },
                            if show_edit {
                                Color32::from_rgb(230, 230, 235)
                            } else {
                                surface_hover
                            },
                            if show_edit { SC_BG_DARK } else { text_primary },
                            Some(if show_edit { accent } else { card_stroke }),
                            8.0,
                        )
                        .on_hover_text(tr("layout.edit_mode"));
                        hdr_ctrl_busy |= ed_r.hovered() || ed_r.is_pointer_button_down_on();
                        if ed_r.clicked() {
                            let next = !show_edit;
                            self.glass_layout.edit_mode = next;
                            self.studio_drawer.layout_edit_overlay = next;
                            layout_changed = true;
                        }

                        let st_r = pill_btn(
                            ui,
                            "gl_studio_btn",
                            &tr("nav.studio"),
                            Some(Icon::Palette),
                            Vec2::new(92.0, 26.0),
                            if self.studio_drawer.open {
                                Color32::WHITE
                            } else {
                                surface_btn
                            },
                            if self.studio_drawer.open {
                                Color32::from_rgb(230, 230, 235)
                            } else {
                                surface_hover
                            },
                            if self.studio_drawer.open {
                                SC_BG_DARK
                            } else {
                                text_primary
                            },
                            Some(card_stroke),
                            8.0,
                        )
                        .on_hover_text(loc(
                            "Custom Design (Ctrl+E)",
                            "Оформление / Custom (Ctrl+E)",
                        ));
                        hdr_ctrl_busy |= st_r.hovered() || st_r.is_pointer_button_down_on();
                        if st_r.clicked() {
                            self.studio_drawer.open = !self.studio_drawer.open;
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

        let bounds = Rect::from_min_max(
            Pos2::new(ctx.content_rect().left(), ctx.content_rect().top() + 42.0),
            ctx.content_rect().max,
        );

        // Update any ongoing drag/resize interaction cleanly before rendering panels
        if self.handle_panel_drag_and_resize(ctx, bounds, accent) {
            layout_changed = true;
        }

        let dragging_kind = self.active_panel_drag.as_ref().map(|d| d.kind);

        // 3. Player Capsule / Bar (skipped inside main window when detached or hosted in linked capsule OS window)
        if p_cfg.visible
            && !p_cfg.detached
            && !self.linked_capsule_active
            && p_cfg.dock != DockEdge::Free
            && dragging_kind != Some(PanelKind::Player)
        {
            let cap_fill = Color32::from_rgba_unmultiplied(
                s.card_tint[0].max(22),
                s.card_tint[1].max(22),
                s.card_tint[2].max(25),
                self.glass_layout.effective_panel_alpha(PanelKind::Player),
            );
            let cap_stroke = if show_edit {
                edit_stroke
            } else {
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30))
            };
            let is_full_bar =
                s.player_style == PlayerStyle::FullBottomBar && p_cfg.custom_extent.is_none();
            let capsule_r = p_cfg.rounding.clamp(4.0, 32.0) as u8;

            match p_cfg.dock {
                DockEdge::Bottom | DockEdge::Top => {
                    let is_bottom = p_cfg.dock == DockEdge::Bottom;
                    let outer_pad_y = if is_full_bar { 0.0 } else { capsule_padding_y };
                    let panel_id = if is_bottom {
                        "glass_player_dock_b"
                    } else {
                        "glass_player_dock_t"
                    };
                    let panel = if is_bottom {
                        Panel::bottom(panel_id)
                    } else {
                        Panel::top(panel_id)
                    };
                    panel
                        .exact_size(desired_h + outer_pad_y * 2.0)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(Frame::NONE)
                        .show(root_ui, |ui| {
                            let full_rect = ui.max_rect();
                            let avail_w = full_rect.width();
                            let max_cap_w = (avail_w - 32.0).max(0.0);
                            let cap_w = if let Some(ext) = p_cfg.custom_extent {
                                ext.max(520.0).min(max_cap_w)
                            } else if is_full_bar {
                                avail_w
                            } else if s.player_style == PlayerStyle::CornerCapsule {
                                (avail_w * 0.72).max(560.0).min(max_cap_w)
                            } else {
                                max_cap_w.min(1200.0)
                            };
                            let cap_x = if s.player_style == PlayerStyle::CornerCapsule
                                && p_cfg.custom_extent.is_none()
                            {
                                (full_rect.right() - cap_w - 14.0).max(full_rect.left() + 14.0)
                            } else {
                                full_rect.center().x - cap_w * 0.5
                            };
                            let cap_y = full_rect.top() + outer_pad_y;
                            let cap_rect = Rect::from_min_size(
                                Pos2::new(cap_x, cap_y),
                                Vec2::new(cap_w, desired_h),
                            );
                            let centered = !(s.player_style == PlayerStyle::CornerCapsule
                                && p_cfg.custom_extent.is_none());
                            let card_shadow = if is_full_bar {
                                egui::Shadow::NONE
                            } else {
                                egui::Shadow {
                                    offset: [0, 6],
                                    blur: 20,
                                    spread: 0,
                                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 110),
                                }
                            };

                            ui.scope_builder(egui::UiBuilder::new().max_rect(cap_rect), |ui| {
                                let frame_resp = Frame::new()
                                    .fill(cap_fill)
                                    .stroke(cap_stroke)
                                    .corner_radius(CornerRadius::same(capsule_r))
                                    .shadow(card_shadow)
                                    .inner_margin(Margin::symmetric(14, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.set_height(ui.available_height());
                                        ui.horizontal_centered(|ui| {
                                            let grip = self.draw_drag_grip(
                                                ui,
                                                "pl_dock_grip",
                                                false,
                                                cap_rect,
                                                PanelKind::Player,
                                                text_secondary,
                                                accent,
                                                show_edit,
                                            );
                                            self.attach_panel_context_menu(
                                                &grip,
                                                PanelKind::Player,
                                                &mut layout_changed,
                                            );
                                            if show_edit {
                                                self.draw_edit_toolbar_strip(
                                                    ui,
                                                    PanelKind::Player,
                                                    &mut layout_changed,
                                                    accent,
                                                    text_secondary,
                                                    false,
                                                );
                                            }
                                            self.draw_soundcloud_bottom_player(
                                                ui,
                                                snap,
                                                text_primary,
                                                text_secondary,
                                                surface_hover,
                                                accent,
                                            );
                                        });
                                    })
                                    .response;
                                self.attach_panel_context_menu(
                                    &frame_resp,
                                    PanelKind::Player,
                                    &mut layout_changed,
                                );
                            });

                            self.attach_edge_resize_handles(
                                ui,
                                ctx,
                                PanelKind::Player,
                                cap_rect,
                                bounds,
                                p_cfg.dock,
                                centered,
                                accent,
                                show_edit,
                            );
                        });
                }
                DockEdge::Left | DockEdge::Right => {
                    let is_left = p_cfg.dock == DockEdge::Left;
                    let side_w = p_cfg.size[0].clamp(176.0, 300.0);
                    let panel_id = if is_left {
                        "glass_player_dock_l"
                    } else {
                        "glass_player_dock_r"
                    };
                    let panel = if is_left {
                        Panel::left(panel_id)
                    } else {
                        Panel::right(panel_id)
                    };
                    panel
                        .exact_size(side_w + 16.0)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(Frame::NONE)
                        .show(root_ui, |ui| {
                            let outer = Margin {
                                left: if is_left { gap.max(8) } else { 4 },
                                right: if is_left { 4 } else { gap.max(8) },
                                top: 6,
                                bottom: 8,
                            };
                            let frame_resp = Frame::new()
                                .fill(cap_fill)
                                .stroke(cap_stroke)
                                .corner_radius(CornerRadius::same(capsule_r.max(12)))
                                .outer_margin(outer)
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.vertical(|ui| {
                                        ui.horizontal(|ui| {
                                            let grip = self.draw_drag_grip(
                                                ui,
                                                "pl_side_grip",
                                                true,
                                                ui.max_rect(),
                                                PanelKind::Player,
                                                text_secondary,
                                                accent,
                                                show_edit,
                                            );
                                            self.attach_panel_context_menu(
                                                &grip,
                                                PanelKind::Player,
                                                &mut layout_changed,
                                            );
                                            if show_edit {
                                                self.draw_edit_toolbar_strip(
                                                    ui,
                                                    PanelKind::Player,
                                                    &mut layout_changed,
                                                    accent,
                                                    text_secondary,
                                                    false,
                                                );
                                            }
                                        });
                                        ui.add_space(4.0);
                                        self.draw_vertical_capsule_player(
                                            ui,
                                            snap,
                                            text_primary,
                                            text_secondary,
                                            surface_hover,
                                            accent,
                                        );
                                    });
                                })
                                .response;
                            self.attach_panel_context_menu(
                                &frame_resp,
                                PanelKind::Player,
                                &mut layout_changed,
                            );
                            self.attach_edge_resize_handles(
                                ui,
                                ctx,
                                PanelKind::Player,
                                frame_resp.rect,
                                bounds,
                                p_cfg.dock,
                                false,
                                accent,
                                show_edit,
                            );
                        });
                }
                DockEdge::Free => {}
            }
        }

        // 4. Optional Docked Search Panel
        let sr_cfg = self.glass_layout.panel(PanelKind::Search);
        if sr_cfg.visible
            && sr_cfg.dock != DockEdge::Free
            && dragging_kind != Some(PanelKind::Search)
        {
            self.render_docked_auxiliary_panel(
                root_ui,
                ctx,
                PanelKind::Search,
                &sr_cfg,
                s.card_tint,
                accent,
                text_primary,
                text_secondary,
                surface_btn,
                snap,
                bounds,
                gap,
                show_edit,
                &mut layout_changed,
            );
        }

        // 5. Glass Navigation Dock (Left / IconsOnlyLeft / Right / Top / Bottom — draggable in Edit Mode!)
        let sidebar_inset = s.sidebar_inset.clamp(0.0, 22.0) as i8;
        let dock_radius = s.card_rounding.clamp(8.0, 12.0) as u8;
        if self.active_nav_drag.is_none() {
            match s.dock_position {
                DockPos::Left | DockPos::IconsOnlyLeft => {
                    let compact = s.dock_position == DockPos::IconsOnlyLeft;
                    let side_w = if compact {
                        70.0
                    } else {
                        s.sidebar_width.clamp(170.0, 270.0)
                    };
                    let max_width = (root_ui.available_width() - 180.0).clamp(170.0, 270.0);
                    let panel = Panel::left(if compact {
                        "glass_dock_li"
                    } else {
                        "glass_dock_l"
                    })
                    .exact_size(side_w.min(max_width))
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(Frame::NONE)
                    .show(root_ui, |ui| {
                        let resp = Frame::new()
                            .fill(dock_bg)
                            .stroke(if show_edit {
                                edit_stroke
                            } else {
                                Stroke::new(1.0, card_stroke)
                            })
                            .corner_radius(CornerRadius {
                                nw: if sidebar_inset == 0 { 0 } else { dock_radius },
                                sw: if sidebar_inset == 0 { 0 } else { dock_radius },
                                ne: dock_radius,
                                se: dock_radius,
                            })
                            .outer_margin(Margin {
                                left: sidebar_inset,
                                right: 8,
                                top: 10,
                                bottom: 10,
                            })
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_min_size(ui.available_size());
                                if show_edit {
                                    self.draw_nav_edit_header(ui, accent, text_secondary, compact);
                                    ui.add_space(4.0);
                                }
                                self.draw_glass_dock(
                                    ui,
                                    compact,
                                    accent,
                                    text_primary,
                                    text_secondary,
                                    surface_btn,
                                    surface_hover,
                                    s.button_rounding.clamp(6.0, 10.0),
                                );
                            })
                            .response;
                        if show_edit {
                            self.attach_nav_context_menu(&resp);
                        }
                    });
                    if !compact {
                        let edge = panel.response.rect.right() - 8.0;
                        let handle = Rect::from_min_max(
                            Pos2::new(edge - 5.0, panel.response.rect.top() + 10.0),
                            Pos2::new(edge + 5.0, panel.response.rect.bottom() - 10.0),
                        );
                        let response = root_ui.interact(
                            handle,
                            Id::unique("sidebar_resize_left"),
                            Sense::drag(),
                        );
                        if response.hovered() || response.dragged() {
                            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                        }
                        if response.dragged() {
                            let dx = ctx.input(|i| i.pointer.delta().x);
                            if dx.abs() > 0.01 {
                                let base = s.sidebar_width.min(max_width);
                                self.theme.studio.sidebar_width =
                                    (base + dx).clamp(170.0, max_width);
                            }
                        }
                        if response.drag_stopped() {
                            self.save_theme();
                        }
                    }
                }
                DockPos::Right => {
                    let max_width = (root_ui.available_width() - 180.0).clamp(170.0, 270.0);
                    let panel = Panel::right("glass_dock_r")
                        .exact_size(s.sidebar_width.clamp(170.0, max_width))
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(Frame::NONE)
                        .show(root_ui, |ui| {
                            let resp = Frame::new()
                                .fill(dock_bg)
                                .stroke(if show_edit {
                                    edit_stroke
                                } else {
                                    Stroke::new(1.0, card_stroke)
                                })
                                .corner_radius(CornerRadius::same(s.card_rounding as u8))
                                .outer_margin(Margin {
                                    left: 4,
                                    right: sidebar_inset,
                                    top: 6,
                                    bottom: 6,
                                })
                                .inner_margin(Margin::same(10))
                                .show(ui, |ui| {
                                    ui.set_min_size(ui.available_size());
                                    if show_edit {
                                        self.draw_nav_edit_header(
                                            ui,
                                            accent,
                                            text_secondary,
                                            false,
                                        );
                                        ui.add_space(4.0);
                                    }
                                    self.draw_glass_dock(
                                        ui,
                                        false,
                                        accent,
                                        text_primary,
                                        text_secondary,
                                        surface_btn,
                                        surface_hover,
                                        s.button_rounding.clamp(6.0, 10.0),
                                    );
                                })
                                .response;
                            if show_edit {
                                self.attach_nav_context_menu(&resp);
                            }
                        });
                    let edge = panel.response.rect.left() + 4.0;
                    let handle = Rect::from_min_max(
                        Pos2::new(edge - 5.0, panel.response.rect.top() + 6.0),
                        Pos2::new(edge + 5.0, panel.response.rect.bottom() - 6.0),
                    );
                    let response =
                        root_ui.interact(handle, Id::unique("sidebar_resize_right"), Sense::drag());
                    if response.hovered() || response.dragged() {
                        ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                    }
                    if response.dragged() {
                        let dx = ctx.input(|i| i.pointer.delta().x);
                        if dx.abs() > 0.01 {
                            let base = s.sidebar_width.min(max_width);
                            self.theme.studio.sidebar_width = (base - dx).clamp(170.0, max_width);
                        }
                    }
                    if response.drag_stopped() {
                        self.save_theme();
                    }
                }
                DockPos::Top | DockPos::Bottom => {
                    let is_top = s.dock_position == DockPos::Top;
                    let pid = if is_top {
                        "glass_dock_t"
                    } else {
                        "glass_dock_b"
                    };
                    let panel = if is_top {
                        Panel::top(pid)
                    } else {
                        Panel::bottom(pid)
                    };
                    panel
                        .exact_size(50.0)
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(Frame::NONE)
                        .show(root_ui, |ui| {
                            let resp = Frame::new()
                                .fill(dock_bg)
                                .stroke(if show_edit {
                                    edit_stroke
                                } else {
                                    Stroke::new(1.0, card_stroke)
                                })
                                .corner_radius(CornerRadius::same(s.card_rounding as u8))
                                .outer_margin(Margin::symmetric(gap, 4))
                                .inner_margin(Margin::symmetric(14, 6))
                                .show(ui, |ui| {
                                    ui.horizontal_centered(|ui| {
                                        if show_edit {
                                            self.draw_nav_edit_grip(ui, accent, text_secondary);
                                        }
                                        let h_navs = [
                                            NavPage::Home,
                                            NavPage::Feed,
                                            NavPage::Reels,
                                            NavPage::Friends,
                                            NavPage::Library,
                                            NavPage::Stats,
                                            NavPage::Search,
                                            NavPage::Settings,
                                        ];
                                        let animate = !self.hub.prefs.performance_profile.is_lite();
                                        let dt = ui.input(|i| i.unstable_dt).clamp(0.001, 0.05);
                                        let h_pill_id = Id::unique(("gd_tb_pill_anim", is_top));
                                        if let Some((px, pw)) =
                                            ui.ctx().data(|d| d.get_temp::<(f32, f32)>(h_pill_id))
                                        {
                                            let pill_y =
                                                ui.available_rect_before_wrap().center().y - 15.0;
                                            let pr = Rect::from_min_size(
                                                Pos2::new(px, pill_y),
                                                Vec2::new(pw, 30.0),
                                            );
                                            ui.painter().rect_filled(
                                                pr,
                                                CornerRadius::same(s.button_rounding as u8),
                                                surface_hover,
                                            );
                                        }
                                        let mut active_rect: Option<Rect> = None;
                                        for nav in h_navs {
                                            let active = self.hub.page == nav;
                                            let t = nav.title();
                                            let btn_r = pill_btn(
                                                ui,
                                                ("gd_tb", nav as u8),
                                                &t,
                                                Some(crate::state::nav_page_icon(nav)),
                                                Vec2::new(76.0, 30.0),
                                                Color32::TRANSPARENT,
                                                surface_btn,
                                                if active { text_primary } else { text_secondary },
                                                None,
                                                s.button_rounding,
                                            );
                                            if active {
                                                active_rect = Some(btn_r.rect);
                                            }
                                            if btn_r.clicked() {
                                                self.hub.navigate_to(nav);
                                            }
                                        }
                                        if let Some(tr) = active_rect {
                                            let prev: Option<(f32, f32)> =
                                                ui.ctx().data(|d| d.get_temp(h_pill_id));
                                            let (nx, nw) = match prev {
                                                Some((px, pw)) if animate => (
                                                    crate::anim::exp_smooth(
                                                        px,
                                                        tr.left(),
                                                        19.0,
                                                        dt,
                                                    ),
                                                    crate::anim::exp_smooth(
                                                        pw,
                                                        tr.width(),
                                                        19.0,
                                                        dt,
                                                    ),
                                                ),
                                                _ => (tr.left(), tr.width()),
                                            };
                                            let settled = (nx - tr.left()).abs() < 0.35
                                                && (nw - tr.width()).abs() < 0.35;
                                            let (fx, fw) = if settled {
                                                (tr.left(), tr.width())
                                            } else {
                                                (nx, nw)
                                            };
                                            ui.ctx()
                                                .data_mut(|d| d.insert_temp(h_pill_id, (fx, fw)));
                                            if !settled {
                                                ui.ctx().request_repaint_after(
                                                    std::time::Duration::from_millis(16),
                                                );
                                            }
                                        }
                                    });
                                })
                                .response;
                            if show_edit {
                                self.attach_nav_context_menu(&resp);
                            }
                        });
                }
            }
        }

        // 6. Queue Panel (now controlled by PanelKind::Queue — movable to Right / Left / Top / Bottom / Free!)
        let q_cfg = self.glass_layout.panel(PanelKind::Queue);
        if q_cfg.visible
            && q_cfg.dock != DockEdge::Free
            && dragging_kind != Some(PanelKind::Queue)
            && self.hub.page != NavPage::Settings
            && !self.studio_drawer.open
        {
            self.render_docked_auxiliary_panel(
                root_ui,
                ctx,
                PanelKind::Queue,
                &q_cfg,
                s.card_tint,
                accent,
                text_primary,
                text_secondary,
                surface_btn,
                snap,
                bounds,
                gap,
                show_edit,
                &mut layout_changed,
            );
        }

        // 6b. Optional Docked Stats Panel
        let st_cfg = self.glass_layout.panel(PanelKind::Stats);
        if st_cfg.visible
            && st_cfg.dock != DockEdge::Free
            && dragging_kind != Some(PanelKind::Stats)
            && self.hub.page != NavPage::Stats
        {
            self.stats_page
                .refresh_if_needed(&self.hub.api.storage(), false);
            self.render_docked_auxiliary_panel(
                root_ui,
                ctx,
                PanelKind::Stats,
                &st_cfg,
                s.card_tint,
                accent,
                text_primary,
                text_secondary,
                surface_btn,
                snap,
                bounds,
                gap,
                show_edit,
                &mut layout_changed,
            );
        }

        // 7. Central Content Area
        let center_fill = match self.glass_layout.background_mode {
            GlassBackgroundMode::TransparentDesktop => Color32::from_rgba_unmultiplied(
                s.bg_tint[0],
                s.bg_tint[1],
                s.bg_tint[2],
                s.bg_tint[3].clamp(192, 214),
            ),
            GlassBackgroundMode::AcrylicGlass | GlassBackgroundMode::Wallpaper => {
                Color32::TRANSPARENT
            }
        };
        CentralPanel::default()
            .frame(
                Frame::new()
                    .fill(center_fill)
                    .inner_margin(Margin::symmetric((gap + 8).min(30), 12)),
            )
            .show(root_ui, |ui| {
                if show_edit {
                    ui.painter().rect_stroke(
                        ui.max_rect(),
                        CornerRadius::same(s.card_rounding as u8),
                        edit_stroke,
                        StrokeKind::Inside,
                    );
                    Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(18, 20, 26, 226))
                        .stroke(Stroke::new(1.0, c32_with_alpha(accent, 140)))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(14, 8))
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(txt_semi(tr("layout.edit_hint"), 12.0, text_primary));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if pill_btn(
                                        ui,
                                        "ed_done_btn",
                                        &tr("layout.done"),
                                        Some(Icon::Check),
                                        Vec2::new(84.0, 24.0),
                                        Color32::WHITE,
                                        Color32::from_rgb(230, 230, 236),
                                        SC_BG_DARK,
                                        None,
                                        10.0,
                                    )
                                    .clicked()
                                    {
                                        self.glass_layout.edit_mode = false;
                                        self.studio_drawer.layout_edit_overlay = false;
                                        layout_changed = true;
                                    }
                                    if pill_btn(
                                        ui,
                                        "ed_reset_btn",
                                        &tr("layout.reset"),
                                        Some(Icon::Refresh),
                                        Vec2::new(112.0, 24.0),
                                        surface_btn,
                                        surface_hover,
                                        text_primary,
                                        None,
                                        10.0,
                                    )
                                    .clicked()
                                    {
                                        self.glass_layout = GlassLayoutState::default();
                                        self.glass_layout.edit_mode = true;
                                        self.theme.studio.widgets.show_right_sidebar = true;
                                        self.save_theme();
                                        layout_changed = true;
                                    }
                                });
                            });
                        });
                    ui.add_space(8.0);
                }

                if self.hub.page == NavPage::Settings {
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
                        accent,
                        card_bg,
                        card_stroke,
                        text_primary,
                        text_secondary,
                        s.card_rounding,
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
                        layout_changed = true;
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
                } else if self.hub.page == NavPage::Stats {
                    render_stats_page(
                        ui,
                        &mut self.stats_page,
                        &self.hub.api.storage(),
                        accent,
                        card_bg,
                        card_stroke,
                        text_primary,
                        text_secondary,
                    );
                } else {
                    let bg_lum = 0.299 * s.bg_tint[0] as f32
                        + 0.587 * s.bg_tint[1] as f32
                        + 0.114 * s.bg_tint[2] as f32;
                    let fg_lum = 0.299 * text_primary.r() as f32
                        + 0.587 * text_primary.g() as f32
                        + 0.114 * text_primary.b() as f32;
                    let is_light_studio = bg_lum > 150.0 && fg_lum < 140.0;
                    let vis = PageVisuals {
                        is_classic: false,
                        is_light: is_light_studio,
                        dynamic_accent_active: s.dynamic_album_accent,
                        accent,
                        secondary_accent: rgba_to_c32(s.secondary_accent),
                        wave_accent: accent,
                        card_bg,
                        card_stroke,
                        surface_btn,
                        surface_hover,
                        text_primary,
                        text_secondary,
                        wave_unplayed: Color32::from_rgba_unmultiplied(210, 215, 228, 120),
                        card_rounding: s.card_rounding,
                        button_rounding: s.button_rounding,
                        glow: s.glow_intensity,
                        wave_style: s.wave_style,
                        density: s.card_density,
                        show_comments: s.widgets.show_waveform_comments,
                        show_stats: s.widgets.show_track_stats,
                        show_genres: s.widgets.show_genre_badges,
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
                }
            });

        // 8. Floating (`DockEdge::Free`) OR Actively Dragged Panels (smooth live movement + 8-edge resizing)
        if p_cfg.visible
            && !p_cfg.detached
            && !self.linked_capsule_active
            && (p_cfg.dock == DockEdge::Free || dragging_kind == Some(PanelKind::Player))
        {
            let is_dragging_this = dragging_kind == Some(PanelKind::Player);
            let p_rect = if is_dragging_this {
                self.active_panel_drag.as_ref().unwrap().current_rect
            } else {
                self.glass_layout
                    .compute_panel_rect(PanelKind::Player, bounds)
            };
            let capsule_r = if s.player_style == PlayerStyle::CornerCapsule {
                (p_rect.height().min(p_rect.width()) * 0.5).min(32.0) as u8
            } else {
                p_cfg.rounding.clamp(6.0, 32.0) as u8
            };
            let cap_fill = Color32::from_rgba_unmultiplied(
                s.card_tint[0].max(16),
                s.card_tint[1].max(17),
                s.card_tint[2].max(21),
                self.glass_layout.effective_panel_alpha(PanelKind::Player),
            );
            let frame = Frame::new()
                .fill(cap_fill)
                .stroke(if show_edit || is_dragging_this {
                    Stroke::new(1.5, accent)
                } else {
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 30))
                })
                .corner_radius(CornerRadius::same(capsule_r))
                .inner_margin(Margin::symmetric(14, 6));
            let area = Area::new(Id::unique("gl_float_player_island"))
                .order(if is_dragging_this {
                    Order::Foreground
                } else {
                    Order::Middle
                })
                .fixed_pos(p_rect.min)
                .show(ctx, |ui| {
                    let inner_w = (p_rect.width() - 28.0).max(160.0);
                    let inner_h = (p_rect.height() - 12.0).max(40.0);
                    let is_horizontal =
                        p_rect.width() >= 500.0 && p_rect.width() >= p_rect.height() * 1.45;
                    let fr = frame
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            ui.set_height(inner_h);
                            if is_horizontal {
                                ui.horizontal_centered(|ui| {
                                    let grip = self.draw_drag_grip(
                                        ui,
                                        "pl_free_grip",
                                        false,
                                        p_rect,
                                        PanelKind::Player,
                                        text_secondary,
                                        accent,
                                        show_edit,
                                    );
                                    self.attach_panel_context_menu(
                                        &grip,
                                        PanelKind::Player,
                                        &mut layout_changed,
                                    );
                                    if show_edit {
                                        self.draw_edit_toolbar_strip(
                                            ui,
                                            PanelKind::Player,
                                            &mut layout_changed,
                                            accent,
                                            text_secondary,
                                            false,
                                        );
                                    }
                                    self.draw_soundcloud_bottom_player(
                                        ui,
                                        snap,
                                        text_primary,
                                        text_secondary,
                                        surface_hover,
                                        accent,
                                    );
                                });
                            } else {
                                ui.vertical(|ui| {
                                    ui.horizontal(|ui| {
                                        let grip = self.draw_drag_grip(
                                            ui,
                                            "pl_free_vgrip",
                                            true,
                                            p_rect,
                                            PanelKind::Player,
                                            text_secondary,
                                            accent,
                                            show_edit,
                                        );
                                        self.attach_panel_context_menu(
                                            &grip,
                                            PanelKind::Player,
                                            &mut layout_changed,
                                        );
                                        if show_edit {
                                            self.draw_edit_toolbar_strip(
                                                ui,
                                                PanelKind::Player,
                                                &mut layout_changed,
                                                accent,
                                                text_secondary,
                                                false,
                                            );
                                        }
                                    });
                                    self.draw_vertical_capsule_player(
                                        ui,
                                        snap,
                                        text_primary,
                                        text_secondary,
                                        surface_hover,
                                        accent,
                                    );
                                });
                            }
                        })
                        .response;
                    self.attach_panel_context_menu(&fr, PanelKind::Player, &mut layout_changed);
                });
            if !is_dragging_this {
                self.attach_edge_resize_handles(
                    root_ui,
                    ctx,
                    PanelKind::Player,
                    area.response.rect,
                    bounds,
                    DockEdge::Free,
                    false,
                    accent,
                    show_edit,
                );
            }
        }

        for kind in [PanelKind::Queue, PanelKind::Stats, PanelKind::Search] {
            let cfg = self.glass_layout.panel(kind);
            if !cfg.visible {
                continue;
            }
            if kind == PanelKind::Queue
                && (self.hub.page == NavPage::Settings || self.studio_drawer.open)
            {
                continue;
            }
            if kind == PanelKind::Stats && self.hub.page == NavPage::Stats {
                continue;
            }
            let is_dragging_this = dragging_kind == Some(kind);
            if cfg.dock != DockEdge::Free && !is_dragging_this {
                continue;
            }
            if kind == PanelKind::Stats {
                self.stats_page
                    .refresh_if_needed(&self.hub.api.storage(), false);
            }
            let rect = if is_dragging_this {
                self.active_panel_drag.as_ref().unwrap().current_rect
            } else {
                self.glass_layout.compute_panel_rect(kind, bounds)
            };
            let mut frame = self.glass_layout.glass_frame(kind, s.card_tint, accent);
            if is_dragging_this {
                frame = frame.stroke(Stroke::new(1.5, accent));
            }
            let area = Area::new(Id::unique(("gl_float_aux_panel", kind as u8)))
                .order(if is_dragging_this {
                    Order::Foreground
                } else {
                    Order::Middle
                })
                .fixed_pos(rect.min)
                .show(ctx, |ui| {
                    let fr = frame
                        .show(ui, |ui| {
                            ui.set_width((rect.width() - 28.0).max(160.0));
                            ui.set_max_height((rect.height() - 20.0).max(40.0));
                            ui.horizontal(|ui| {
                                let grip = self.draw_drag_grip(
                                    ui,
                                    ("aux_fgrip", kind as u8),
                                    true,
                                    rect,
                                    kind,
                                    text_secondary,
                                    accent,
                                    show_edit,
                                );
                                self.attach_panel_context_menu(&grip, kind, &mut layout_changed);
                                ui.label(txt_semi(tr(kind.i18n_key()), 11.5, accent));
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if show_edit {
                                        self.draw_edit_toolbar_strip(
                                            ui,
                                            kind,
                                            &mut layout_changed,
                                            accent,
                                            text_secondary,
                                            true,
                                        );
                                    } else if icon_btn(
                                        ui,
                                        ("aux_close", kind as u8),
                                        Icon::Close,
                                        Vec2::splat(20.0),
                                        11.0,
                                        Color32::TRANSPARENT,
                                        surface_hover,
                                        text_secondary,
                                        text_primary,
                                        5.0,
                                    )
                                    .clicked()
                                    {
                                        self.glass_layout.panel_mut(kind).visible = false;
                                        if kind == PanelKind::Queue {
                                            self.theme.studio.widgets.show_right_sidebar = false;
                                            self.save_theme();
                                        }
                                        layout_changed = true;
                                    }
                                });
                            });
                            ui.add_space(4.0);
                            match kind {
                                PanelKind::Queue => {
                                    self.draw_clean_right_sidebar(
                                        ui,
                                        snap,
                                        text_primary,
                                        text_secondary,
                                        accent,
                                    );
                                }
                                PanelKind::Stats => {
                                    self.draw_floating_stats_widget(
                                        ui,
                                        text_primary,
                                        text_secondary,
                                        accent,
                                    );
                                }
                                PanelKind::Search => {
                                    self.draw_floating_search_widget(
                                        ui,
                                        text_primary,
                                        text_secondary,
                                        surface_btn,
                                    );
                                }
                                _ => {}
                            }
                        })
                        .response;
                    if kind != PanelKind::Queue {
                        self.attach_panel_context_menu(&fr, kind, &mut layout_changed);
                    }
                });
            if !is_dragging_this {
                self.attach_edge_resize_handles(
                    root_ui,
                    ctx,
                    kind,
                    area.response.rect,
                    bounds,
                    DockEdge::Free,
                    false,
                    accent,
                    show_edit,
                );
            }
        }

        // Floating preview if Navigation Dock is currently being dragged
        if let Some(ref nd) = self.active_nav_drag {
            let nr = nd.current_rect;
            Area::new(Id::unique("gl_float_nav_preview"))
                .order(Order::Foreground)
                .fixed_pos(nr.min)
                .show(ctx, |ui| {
                    Frame::new()
                        .fill(dock_bg)
                        .stroke(Stroke::new(1.5, accent))
                        .corner_radius(CornerRadius::same(s.card_rounding as u8))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_min_size(Vec2::new(
                                (nr.width() - 24.0).max(60.0),
                                (nr.height() - 24.0).max(40.0),
                            ));
                            ui.centered_and_justified(|ui| {
                                ui.label(txt_semi(
                                    loc("Navigation Dock", "Навигационный док"),
                                    12.5,
                                    accent,
                                ));
                            });
                        });
                });
        }

        if layout_changed {
            let _ = self
                .hub
                .api
                .storage()
                .set_json("glass_layout_v1", &self.glass_layout);
        }

        // 9. Живая студия кастомизации (Figma / Apple Settings поверх интерфейса)
        if self.studio_drawer.open {
            let screen = ctx.content_rect();
            let dw = 356.0;
            Area::new(Id::unique("rc_studio_panel"))
                .order(Order::Foreground)
                .fixed_pos(Pos2::new((screen.right() - dw - 14.0).max(12.0), 48.0))
                .show(ctx, |ui| {
                    ui.set_width(dw);
                    ui.set_max_height((screen.height() - 134.0).max(260.0));
                    let mut st_layout_dirty = false;
                    let changed = render_studio_drawer(
                        ui,
                        &mut self.theme,
                        &mut self.studio_drawer,
                        &mut self.glass_layout,
                        &mut st_layout_dirty,
                        &mut self.hub,
                        accent,
                    );
                    if changed {
                        self.save_theme();
                    }
                    if st_layout_dirty {
                        let _ = self
                            .hub
                            .api
                            .storage()
                            .set_json("glass_layout_v1", &self.glass_layout);
                    }
                });
        }
    }

    pub(super) fn handle_panel_drag_and_resize(
        &mut self,
        ctx: &Context,
        bounds: Rect,
        accent: Color32,
    ) -> bool {
        let mut layout_changed = false;
        let pointer_down = ctx.input(|i| i.pointer.primary_down());
        let pointer_pos = ctx.input(|i| i.pointer.interact_pos().or(i.pointer.hover_pos()));

        if let Some(mut drag) = self.active_panel_drag.take() {
            if pointer_down {
                if let Some(pos) = pointer_pos {
                    let delta = pos - drag.press_origin;
                    let sz = drag.current_rect.size();
                    let raw_min = drag.start_min + delta;
                    let clamped_min = Pos2::new(
                        raw_min
                            .x
                            .clamp(bounds.left(), (bounds.right() - sz.x).max(bounds.left())),
                        raw_min
                            .y
                            .clamp(bounds.top(), (bounds.bottom() - sz.y).max(bounds.top())),
                    );
                    drag.current_rect = Rect::from_min_size(clamped_min, sz);
                    drag.preview_dock = detect_drop_edge(pos, bounds, true);
                    let fg = ctx.layer_painter(egui::LayerId::new(
                        Order::Foreground,
                        Id::unique("panel_drop_zones"),
                    ));
                    paint_drop_zones(&fg, bounds, drag.preview_dock, accent, true);
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                self.active_panel_drag = Some(drag);
            } else {
                let p_cfg = self.glass_layout.panel_mut(drag.kind);
                p_cfg.dock = drag.preview_dock;
                if drag.preview_dock == DockEdge::Free {
                    self.glass_layout
                        .set_free_pos_from_rect(drag.kind, drag.current_rect, bounds);
                } else if drag.kind == PanelKind::Player
                    && drag.preview_dock != DockEdge::Top
                    && self.theme.studio.player_style == PlayerStyle::TopBar
                {
                    self.theme.studio.player_style = PlayerStyle::FloatingIsland;
                    self.save_theme();
                }
                layout_changed = true;
            }
        }

        if let Some(mut nd) = self.active_nav_drag.take() {
            if pointer_down {
                if let Some(pos) = pointer_pos {
                    let delta = pos - nd.press_origin;
                    let sz = nd.current_rect.size();
                    let raw_min = nd.start_min + delta;
                    let clamped_min = Pos2::new(
                        raw_min
                            .x
                            .clamp(bounds.left(), (bounds.right() - sz.x).max(bounds.left())),
                        raw_min
                            .y
                            .clamp(bounds.top(), (bounds.bottom() - sz.y).max(bounds.top())),
                    );
                    nd.current_rect = Rect::from_min_size(clamped_min, sz);
                    nd.preview_edge = detect_drop_edge(pos, bounds, false);
                    let fg = ctx.layer_painter(egui::LayerId::new(
                        Order::Foreground,
                        Id::unique("nav_drop_zones"),
                    ));
                    paint_drop_zones(&fg, bounds, nd.preview_edge, accent, false);
                    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                }
                self.active_nav_drag = Some(nd);
            } else {
                let next_pos = match nd.preview_edge {
                    DockEdge::Top => DockPos::Top,
                    DockEdge::Bottom => DockPos::Bottom,
                    DockEdge::Right => DockPos::Right,
                    DockEdge::Left | DockEdge::Free => {
                        if self.theme.studio.dock_position == DockPos::IconsOnlyLeft {
                            DockPos::IconsOnlyLeft
                        } else {
                            DockPos::Left
                        }
                    }
                };
                if next_pos != self.theme.studio.dock_position {
                    self.theme.studio.dock_position = next_pos;
                    self.save_theme();
                }
            }
        }

        if let Some((kind, edge, last_pos)) = self.active_panel_resize.take() {
            if pointer_down {
                if let Some(pos) = pointer_pos {
                    let step = pos - last_pos;
                    if step.length_sq() > 0.01 {
                        let centered = kind == PanelKind::Player
                            && !(self.theme.studio.player_style == PlayerStyle::CornerCapsule
                                && self
                                    .glass_layout
                                    .panel(PanelKind::Player)
                                    .custom_extent
                                    .is_none());
                        self.glass_layout
                            .resize_from_edge(kind, edge, step, bounds, centered);
                        layout_changed = true;
                    }
                    ctx.set_cursor_icon(edge.cursor());
                    self.active_panel_resize = Some((kind, edge, pos));
                } else {
                    self.active_panel_resize = Some((kind, edge, last_pos));
                }
            } else {
                layout_changed = true;
            }
        }

        layout_changed
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn render_docked_auxiliary_panel(
        &mut self,
        root_ui: &mut Ui,
        ctx: &Context,
        kind: PanelKind,
        cfg: &crate::layout::PanelLayoutConfig,
        card_tint: [u8; 4],
        accent: Color32,
        text_primary: Color32,
        text_secondary: Color32,
        surface_btn: Color32,
        snap: &PlaybackSnapshot,
        bounds: Rect,
        gap: i8,
        show_edit: bool,
        layout_changed: &mut bool,
    ) {
        let mut frame = self.glass_layout.glass_frame(kind, card_tint, accent);
        let pid_base = match kind {
            PanelKind::Queue => "glass_queue",
            PanelKind::Stats => "glass_stats",
            PanelKind::Search => "glass_search",
            _ => "glass_aux",
        };
        let (panel, outer_margin, is_horiz) = match cfg.dock {
            DockEdge::Left => (
                Panel::left((pid_base, "l")),
                Margin {
                    left: gap,
                    right: 4,
                    top: 6,
                    bottom: 6,
                },
                false,
            ),
            DockEdge::Right => (
                Panel::right((pid_base, "r")),
                Margin {
                    left: 4,
                    right: gap,
                    top: 6,
                    bottom: 6,
                },
                false,
            ),
            DockEdge::Top => (Panel::top((pid_base, "t")), Margin::symmetric(gap, 4), true),
            DockEdge::Bottom => (
                Panel::bottom((pid_base, "b")),
                Margin::symmetric(gap, 4),
                true,
            ),
            DockEdge::Free => return,
        };
        let max_side_w = (bounds.width() * 0.42).clamp(190.0, 440.0);
        let horiz_margin = (outer_margin.left as f32 + outer_margin.right as f32).max(0.0);
        let vert_margin = (outer_margin.top as f32 + outer_margin.bottom as f32).max(0.0);
        let extent = if is_horiz {
            let inner_h = match kind {
                PanelKind::Search => cfg.size[1].clamp(44.0, 72.0),
                PanelKind::Stats => cfg.size[1].clamp(74.0, 180.0),
                _ => cfg.size[1].clamp(140.0, 320.0),
            };
            inner_h + vert_margin
        } else {
            let inner_w = match kind {
                PanelKind::Queue => cfg.size[0].clamp(190.0, max_side_w),
                _ => cfg.size[0].clamp(180.0, max_side_w.min(360.0)),
            };
            inner_w + horiz_margin
        };
        frame = frame.outer_margin(outer_margin);

        panel
            .exact_size(extent)
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::NONE)
            .show(root_ui, |ui| {
                let fr = frame
                    .show(ui, |ui| {
                        // Fill the entire allocated panel width so empty/narrow content never leaves an empty strip on the right.
                        ui.set_width(ui.available_width());
                        if is_horiz {
                            ui.set_min_height(ui.available_height());
                        }
                        ui.horizontal(|ui| {
                            let grip = self.draw_drag_grip(
                                ui,
                                (pid_base, "dock_grip"),
                                !is_horiz,
                                ui.max_rect(),
                                kind,
                                text_secondary,
                                accent,
                                show_edit,
                            );
                            self.attach_panel_context_menu(&grip, kind, layout_changed);
                            if kind != PanelKind::Queue || show_edit {
                                ui.label(txt_semi(tr(kind.i18n_key()), 11.5, accent));
                            }
                            if show_edit {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    self.draw_edit_toolbar_strip(
                                        ui,
                                        kind,
                                        layout_changed,
                                        accent,
                                        text_secondary,
                                        true,
                                    );
                                });
                            }
                        });
                        if show_edit || kind != PanelKind::Queue {
                            ui.add_space(4.0);
                        }
                        match kind {
                            PanelKind::Queue => {
                                self.draw_clean_right_sidebar(
                                    ui,
                                    snap,
                                    text_primary,
                                    text_secondary,
                                    accent,
                                );
                            }
                            PanelKind::Stats => {
                                self.draw_floating_stats_widget(
                                    ui,
                                    text_primary,
                                    text_secondary,
                                    accent,
                                );
                            }
                            PanelKind::Search => {
                                self.draw_floating_search_widget(
                                    ui,
                                    text_primary,
                                    text_secondary,
                                    surface_btn,
                                );
                            }
                            _ => {}
                        }
                    })
                    .response;
                if kind != PanelKind::Queue {
                    self.attach_panel_context_menu(&fr, kind, layout_changed);
                }
                self.attach_edge_resize_handles(
                    ui, ctx, kind, fr.rect, bounds, cfg.dock, false, accent, show_edit,
                );
            });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_drag_grip(
        &mut self,
        ui: &mut Ui,
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        horizontal_dots: bool,
        panel_rect: Rect,
        kind: PanelKind,
        fg: Color32,
        accent: Color32,
        show_edit: bool,
    ) -> egui::Response {
        let sz = if horizontal_dots {
            Vec2::new(24.0, 16.0)
        } else {
            Vec2::new(16.0, 28.0)
        };
        let (rect, resp) = ui.allocate_exact_size(sz, Sense::click_and_drag());
        let hot = resp.hovered() || resp.dragged() || show_edit;
        let dot_col = if resp.hovered() || resp.dragged() {
            accent
        } else if show_edit {
            c32_with_alpha(accent, 210)
        } else {
            c32_with_alpha(fg, 145)
        };
        let p = ui.painter();
        if hot {
            p.rect_filled(
                rect,
                CornerRadius::same(5),
                Color32::from_rgba_unmultiplied(
                    255,
                    255,
                    255,
                    if resp.hovered() { 26 } else { 14 },
                ),
            );
        }
        let c = rect.center();
        if horizontal_dots {
            for r_off in [-2.5_f32, 2.5] {
                for c_off in [-5.0_f32, 0.0, 5.0] {
                    p.circle_filled(Pos2::new(c.x + c_off, c.y + r_off), 1.3, dot_col);
                }
            }
        } else {
            for c_off in [-2.5_f32, 2.5] {
                for r_off in [-5.0_f32, 0.0, 5.0] {
                    p.circle_filled(Pos2::new(c.x + c_off, c.y + r_off), 1.3, dot_col);
                }
            }
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            let press_origin = ui
                .ctx()
                .input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()))
                .unwrap_or(rect.center());
            let mut drag_rect = panel_rect;
            if kind == PanelKind::Player
                && matches!(
                    self.glass_layout.panel(kind).dock,
                    DockEdge::Left | DockEdge::Right
                )
            {
                drag_rect = Rect::from_min_size(
                    panel_rect.min,
                    Vec2::new(
                        panel_rect.width().max(190.0),
                        panel_rect.height().min(360.0),
                    ),
                );
            }
            self.active_panel_drag = Some(ActivePanelDrag {
                kind,
                start_min: drag_rect.min,
                press_origin,
                current_rect: drag_rect,
                preview_dock: self.glass_layout.panel(kind).dock,
            });
        }
        let _ = id_salt;
        resp.on_hover_text(loc(
            "Drag to move (Top / Bottom / Left / Right / Free) · Right-click for options",
            "Перетащи (Сверху / Снизу / Слева / Справа / Свободно) · ПКМ для настроек",
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn attach_edge_resize_handles(
        &mut self,
        ui: &Ui,
        ctx: &Context,
        kind: PanelKind,
        rect: Rect,
        bounds: Rect,
        dock: DockEdge,
        centered_horizontal: bool,
        accent: Color32,
        show_edit: bool,
    ) {
        let _ = centered_horizontal;
        let screen = ctx.content_rect();
        let os_guard = 6.0;
        let edges: &[ResizeEdge] = match dock {
            DockEdge::Bottom => {
                if kind == PanelKind::Player {
                    &[ResizeEdge::Top, ResizeEdge::Left, ResizeEdge::Right]
                } else {
                    &[ResizeEdge::Top]
                }
            }
            DockEdge::Top => {
                if kind == PanelKind::Player {
                    &[ResizeEdge::Bottom, ResizeEdge::Left, ResizeEdge::Right]
                } else {
                    &[ResizeEdge::Bottom]
                }
            }
            DockEdge::Left => &[ResizeEdge::Right],
            DockEdge::Right => &[ResizeEdge::Left],
            DockEdge::Free => &[
                ResizeEdge::TopLeft,
                ResizeEdge::TopRight,
                ResizeEdge::BottomLeft,
                ResizeEdge::BottomRight,
                ResizeEdge::Top,
                ResizeEdge::Bottom,
                ResizeEdge::Left,
                ResizeEdge::Right,
            ],
        };

        let thick = 6.0;
        let corner_sz = 12.0;
        for &edge in edges {
            let r = match edge {
                ResizeEdge::Top => Rect::from_min_max(
                    Pos2::new(rect.left() + corner_sz, rect.top() - thick * 0.5),
                    Pos2::new(rect.right() - corner_sz, rect.top() + thick * 0.5),
                ),
                ResizeEdge::Bottom => Rect::from_min_max(
                    Pos2::new(rect.left() + corner_sz, rect.bottom() - thick * 0.5),
                    Pos2::new(rect.right() - corner_sz, rect.bottom() + thick * 0.5),
                ),
                ResizeEdge::Left => Rect::from_min_max(
                    Pos2::new(rect.left() - thick * 0.5, rect.top() + corner_sz),
                    Pos2::new(rect.left() + thick * 0.5, rect.bottom() - corner_sz),
                ),
                ResizeEdge::Right => Rect::from_min_max(
                    Pos2::new(rect.right() - thick * 0.5, rect.top() + corner_sz),
                    Pos2::new(rect.right() + thick * 0.5, rect.bottom() - corner_sz),
                ),
                ResizeEdge::TopLeft => {
                    Rect::from_center_size(rect.left_top(), Vec2::splat(corner_sz))
                }
                ResizeEdge::TopRight => {
                    Rect::from_center_size(rect.right_top(), Vec2::splat(corner_sz))
                }
                ResizeEdge::BottomLeft => {
                    Rect::from_center_size(rect.left_bottom(), Vec2::splat(corner_sz))
                }
                ResizeEdge::BottomRight => {
                    Rect::from_center_size(rect.right_bottom(), Vec2::splat(corner_sz))
                }
            };
            if r.width() <= 2.0 || r.height() <= 2.0 {
                continue;
            }
            // Don't block OS window border resize grip
            if r.center().x <= screen.left() + os_guard
                || r.center().x >= screen.right() - os_guard
                || r.center().y <= screen.top() + os_guard
                || r.center().y >= screen.bottom() - os_guard
            {
                continue;
            }
            let _ = bounds;
            let resp = ui.interact(
                r,
                Id::unique(("panel_rsz", kind as u8, dock as u8, edge as u8)),
                Sense::drag(),
            );
            if resp.hovered() {
                ctx.set_cursor_icon(edge.cursor());
                let p = ctx.layer_painter(egui::LayerId::new(
                    Order::Foreground,
                    Id::unique("rsz_hint"),
                ));
                p.rect_filled(
                    r.shrink(1.0),
                    CornerRadius::same(2),
                    c32_with_alpha(accent, 180),
                );
            } else if show_edit
                && matches!(
                    edge,
                    ResizeEdge::TopLeft
                        | ResizeEdge::TopRight
                        | ResizeEdge::BottomLeft
                        | ResizeEdge::BottomRight
                )
            {
                let p = ctx.layer_painter(egui::LayerId::new(
                    Order::Foreground,
                    Id::unique("rsz_dots"),
                ));
                p.circle_filled(r.center(), 3.2, c32_with_alpha(accent, 190));
            }
            if resp.drag_started_by(egui::PointerButton::Primary) {
                let start_pos = ctx
                    .input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()))
                    .unwrap_or(r.center());
                self.active_panel_resize = Some((kind, edge, start_pos));
            }
        }
    }

    pub(super) fn draw_edit_toolbar_strip(
        &mut self,
        ui: &mut Ui,
        kind: PanelKind,
        layout_changed: &mut bool,
        accent: Color32,
        text_secondary: Color32,
        allow_hide: bool,
    ) {
        let cur_dock = self.glass_layout.panel(kind).dock;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (edge, lbl) in [
                (DockEdge::Top, "▲"),
                (DockEdge::Bottom, "▼"),
                (DockEdge::Left, "◀"),
                (DockEdge::Right, "▶"),
                (DockEdge::Free, "✦"),
            ] {
                let act = cur_dock == edge;
                if pill_btn(
                    ui,
                    ("ed_dk", kind as u8, edge as u8),
                    lbl,
                    None,
                    Vec2::new(22.0, 20.0),
                    if act {
                        accent
                    } else {
                        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                    },
                    Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                    if act { SC_BG_DARK } else { text_secondary },
                    None,
                    5.0,
                )
                .on_hover_text(tr(edge.i18n_key()))
                .clicked()
                {
                    self.glass_layout.panel_mut(kind).dock = edge;
                    if kind == PanelKind::Player
                        && edge != DockEdge::Top
                        && self.theme.studio.player_style == PlayerStyle::TopBar
                    {
                        self.theme.studio.player_style = PlayerStyle::FloatingIsland;
                        self.save_theme();
                    }
                    *layout_changed = true;
                }
            }
            if allow_hide
                && icon_btn(
                    ui,
                    ("ed_hide", kind as u8),
                    Icon::Close,
                    Vec2::splat(20.0),
                    10.0,
                    Color32::TRANSPARENT,
                    Color32::from_rgba_unmultiplied(255, 85, 0, 50),
                    text_secondary,
                    Color32::WHITE,
                    5.0,
                )
                .clicked()
            {
                self.glass_layout.panel_mut(kind).visible = false;
                if kind == PanelKind::Queue {
                    self.theme.studio.widgets.show_right_sidebar = false;
                    self.save_theme();
                }
                *layout_changed = true;
            }
        });
    }

    pub(super) fn attach_panel_context_menu(
        &mut self,
        resp: &egui::Response,
        kind: PanelKind,
        layout_changed: &mut bool,
    ) {
        let mut cur_dock = self.glass_layout.panel(kind).dock;
        let is_edit = self.glass_layout.edit_mode;
        let mut chosen_dock: Option<DockEdge> = None;
        let mut pop_out_linked = false;
        let mut reset_ext = false;
        let mut toggle_edit = false;
        let mut hide_panel = false;
        let mut reset_all = false;

        let build = |ui: &mut Ui| {
            ui.set_min_width(210.0);
            ui.label(txt_semi(tr(kind.i18n_key()), 12.0, Color32::WHITE));
            ui.separator();
            for edge in [
                DockEdge::Bottom,
                DockEdge::Top,
                DockEdge::Left,
                DockEdge::Right,
                DockEdge::Free,
            ] {
                let mark = if cur_dock == edge { "✓ " } else { "   " };
                if ui
                    .button(format!("{mark}{}", tr(edge.i18n_key())))
                    .clicked()
                {
                    cur_dock = edge;
                    chosen_dock = Some(edge);
                    ui.close();
                }
            }
            if kind == PanelKind::Player {
                ui.separator();
                if ui
                    .button(loc(
                        "Pop out to separate capsule window",
                        "Вынести в отдельное окно-капсулу",
                    ))
                    .clicked()
                {
                    pop_out_linked = true;
                    ui.close();
                }
                if ui
                    .button(loc("Full Capsule Width", "Во всю ширину"))
                    .clicked()
                {
                    reset_ext = true;
                    ui.close();
                }
            }
            ui.separator();
            let ed_lbl = if is_edit {
                loc("Exit Edit Layout Mode", "Выйти из режима панелей")
            } else {
                loc("Edit All Panels...", "Настроить все панели...")
            };
            if ui.button(ed_lbl).clicked() {
                toggle_edit = true;
                ui.close();
            }
            if kind != PanelKind::Player && ui.button(loc("Hide Panel", "Скрыть панель")).clicked()
            {
                hide_panel = true;
                ui.close();
            }
            if ui.button(tr("layout.reset")).clicked() {
                reset_all = true;
                ui.close();
            }
        };

        if resp.sense.senses_click() {
            resp.context_menu(build);
        } else {
            resp.container_context_menu(build);
        }

        if let Some(edge) = chosen_dock {
            self.glass_layout.panel_mut(kind).dock = edge;
            if kind == PanelKind::Player
                && edge != DockEdge::Top
                && self.theme.studio.player_style == PlayerStyle::TopBar
            {
                self.theme.studio.player_style = PlayerStyle::FloatingIsland;
                self.save_theme();
            }
            *layout_changed = true;
        }
        if pop_out_linked {
            self.glass_layout.linked_capsule.enabled = true;
            let p = self.glass_layout.panel_mut(PanelKind::Player);
            p.detached = false;
            p.dynamic_island = false;
            *layout_changed = true;
        }
        if reset_ext {
            self.glass_layout.panel_mut(PanelKind::Player).custom_extent = None;
            *layout_changed = true;
        }
        if toggle_edit {
            let next = !self.glass_layout.edit_mode;
            self.glass_layout.edit_mode = next;
            self.studio_drawer.layout_edit_overlay = next;
            *layout_changed = true;
        }
        if hide_panel {
            self.glass_layout.panel_mut(kind).visible = false;
            if kind == PanelKind::Queue {
                self.theme.studio.widgets.show_right_sidebar = false;
                self.save_theme();
            }
            *layout_changed = true;
        }
        if reset_all {
            self.glass_layout = GlassLayoutState::default();
            self.theme.studio.widgets.show_right_sidebar = true;
            self.save_theme();
            *layout_changed = true;
        }
    }

    pub(super) fn draw_nav_edit_header(
        &mut self,
        ui: &mut Ui,
        accent: Color32,
        text_secondary: Color32,
        compact: bool,
    ) {
        ui.horizontal(|ui| {
            self.draw_nav_edit_grip(ui, accent, text_secondary);
            if !compact {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    for (pos, lbl) in [
                        (DockPos::Right, "▶"),
                        (DockPos::Left, "◀"),
                        (DockPos::Bottom, "▼"),
                        (DockPos::Top, "▲"),
                    ] {
                        let act = self.theme.studio.dock_position == pos;
                        if pill_btn(
                            ui,
                            ("nav_ed_p", pos as u8),
                            lbl,
                            None,
                            Vec2::new(20.0, 18.0),
                            if act {
                                accent
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 16)
                            },
                            Color32::from_rgba_unmultiplied(255, 255, 255, 36),
                            if act { SC_BG_DARK } else { text_secondary },
                            None,
                            5.0,
                        )
                        .clicked()
                        {
                            self.theme.studio.dock_position = pos;
                            self.save_theme();
                        }
                    }
                });
            }
        });
    }

    pub(super) fn draw_nav_edit_grip(
        &mut self,
        ui: &mut Ui,
        accent: Color32,
        text_secondary: Color32,
    ) {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(22.0, 16.0), Sense::click_and_drag());
        let col = if resp.hovered() || resp.dragged() {
            accent
        } else {
            text_secondary
        };
        for r_off in [-2.5_f32, 2.5] {
            for c_off in [-4.5_f32, 0.0, 4.5] {
                ui.painter().circle_filled(
                    Pos2::new(rect.center().x + c_off, rect.center().y + r_off),
                    1.3,
                    col,
                );
            }
        }
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
        if resp.drag_started_by(egui::PointerButton::Primary) {
            let press_origin = ui
                .ctx()
                .input(|i| i.pointer.press_origin().or(i.pointer.interact_pos()))
                .unwrap_or(rect.center());
            let start_rect =
                Rect::from_min_size(rect.min - Vec2::splat(10.0), Vec2::new(140.0, 120.0));
            let cur_edge = match self.theme.studio.dock_position {
                DockPos::Top => DockEdge::Top,
                DockPos::Bottom => DockEdge::Bottom,
                DockPos::Right => DockEdge::Right,
                DockPos::Left | DockPos::IconsOnlyLeft => DockEdge::Left,
            };
            self.active_nav_drag = Some(ActiveNavDrag {
                start_min: start_rect.min,
                press_origin,
                current_rect: start_rect,
                preview_edge: cur_edge,
            });
        }
        resp.on_hover_text(loc(
            "Drag Navigation Dock (Left / Right / Top / Bottom)",
            "Перетащи панель навигации (Слева / Справа / Сверху / Снизу)",
        ));
    }

    pub(super) fn attach_nav_context_menu(&mut self, resp: &egui::Response) {
        resp.context_menu(|ui| {
            ui.set_min_width(180.0);
            for pos in [
                DockPos::Left,
                DockPos::IconsOnlyLeft,
                DockPos::Right,
                DockPos::Top,
                DockPos::Bottom,
            ] {
                let mark = if self.theme.studio.dock_position == pos {
                    "✓ "
                } else {
                    "   "
                };
                if ui.button(format!("{mark}{}", pos.title())).clicked() {
                    self.theme.studio.dock_position = pos;
                    self.save_theme();
                    ui.close();
                }
            }
        });
    }

    pub(super) fn draw_floating_stats_widget(
        &mut self,
        ui: &mut Ui,
        text_primary: Color32,
        text_secondary: Color32,
        accent: Color32,
    ) {
        ui.label(txt_semi(tr("stats.month"), 12.0, accent));
        ui.add_space(4.0);
        ui.label(txt_bold(
            format!(
                "{} min · {} tracks",
                self.stats_page.cached_summary.total_minutes,
                self.stats_page.cached_summary.total_plays
            ),
            13.5,
            text_primary,
        ));
        if let Some(top) = self.stats_page.cached_summary.top_artists.first() {
            ui.label(txt_reg(format!("#1 {}", top.artist), 11.5, text_secondary));
        }
    }

    pub(super) fn draw_floating_search_widget(
        &mut self,
        ui: &mut Ui,
        text_primary: Color32,
        text_secondary: Color32,
        surface_btn: Color32,
    ) {
        let s_out = sc_search_box(
            ui,
            &mut self.hub.search_query,
            &tr("search.placeholder_short"),
            ui.available_width().max(140.0),
            surface_btn,
            text_primary,
            text_secondary,
            12.0,
        );
        if s_out.changed {
            self.hub.notify_search_edited();
            self.hub.search_anchor_rect = Some(s_out.rect);
        } else if s_out.focused {
            self.hub.search_anchor_rect = Some(s_out.rect);
        }
        if s_out.submitted {
            self.hub.run_search();
        }
    }
}
