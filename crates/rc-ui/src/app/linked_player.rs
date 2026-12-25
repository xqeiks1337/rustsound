use super::*;
use crate::layout::{
    LinkedCapsuleSide, PlayerHost, detect_linked_capsule_side, resolve_player_host,
};
use crate::win_dwm::{
    LinkedPlayerWindow, bind_linked_player, enable_transparent_rounded_viewport_with_owner,
    find_hwnd_by_title, hide_window_no_destroy, remove_from_taskbar_com,
    set_linked_capsule_shape, show_window_no_activate, unbind_linked_player,
};

const LINKED_PLAYER_TITLE: &str = "Rustsound Player";

impl RustsoundApp {
    /// Maintains the separate 4-sided linked Player Capsule OS window (`Bottom` / `Top` / `Left` / `Right`)
    /// without destroying/recreating its Win32 HWND when entering Zen, Mini-player, or tray hiding.
    pub(super) fn sync_linked_player(
        &mut self,
        ctx: &Context,
        snap: &PlaybackSnapshot,
        accent: Color32,
        allow_visible: bool,
    ) -> bool {
        let player_panel = self.glass_layout.panel(PanelKind::Player);
        let host = resolve_player_host(
            &player_panel,
            &self.glass_layout.linked_capsule,
            self.safe_mode,
            ctx.embed_viewports(),
        );
        let feature_enabled = host == PlayerHost::LinkedCapsule
            && matches!(self.hub.auth, AuthPhase::Authenticated(_));

        if !feature_enabled {
            if self.linked_player_hwnd != 0 {
                hide_window_no_destroy(self.linked_player_hwnd);
                self.linked_player_hwnd = 0;
            }
            self.linked_player_created = false;
            self.linked_player_styled = false;
            self.linked_player_shown = false;
            self.linked_player_last_size = None;
            self.linked_capsule_drag = None;
            unbind_linked_player(self.hwnd);
            return false;
        }

        let parent_hidden = crate::win_dwm::is_window_hidden_or_minimized(self.hwnd);
        let eligible_layout = allow_visible && !parent_hidden;
        let side = self.glass_layout.linked_capsule.side;
        let is_vertical = side.is_vertical();
        let scale = ctx.pixels_per_point().max(0.5);
        let [max_w, max_h] = crate::win_dwm::monitor_work_area_physical(self.hwnd)
            .map_or([1200.0, 720.0], |[_, _, w, h]| {
                [(w as f32 / scale).max(120.0), (h as f32 / scale).max(60.0)]
            });
        let main_rect = ctx.content_rect();
        let size = if is_vertical {
            let w = 196.0_f32.min(max_w);
            let h = (main_rect.height() - 44.0).clamp(396.0, 560.0).min(max_h);
            Vec2::new(w, h)
        } else {
            let w = (main_rect.width() - 28.0)
                .clamp(620.0, 1180.0)
                .min(max_w - 16.0)
                .max(360.0);
            let h = 62.0_f32.min(max_h);
            Vec2::new(w, h)
        };

        let mut player = LinkedPlayerWindow {
            child: self.linked_player_hwnd,
            side,
            size: [size.x, size.y],
            offset: self.glass_layout.linked_capsule.offset,
            pixels_per_point: scale,
        };
        let screen_pos = if eligible_layout {
            player.screen_position(self.hwnd)
        } else {
            None
        };
        let want_visible = eligible_layout && screen_pos.is_some();

        if !allow_visible && !self.linked_player_created {
            unbind_linked_player(self.hwnd);
            return false;
        }
        if !want_visible && !self.linked_player_created {
            return false;
        }

        // Keep ViewportBuilder::visible permanently `false` so winit never issues
        // `ShowWindow(SW_SHOW)` (which steals focus from the main window or races our Win32
        // hide/show logic). Visibility is driven exclusively via `show_window_no_activate`
        // and `hide_window_no_destroy` plus `WM_SIZE` / `WM_SHOWWINDOW` parent hooks.
        let mut builder = egui::ViewportBuilder::default()
            .with_title(LINKED_PLAYER_TITLE)
            .with_taskbar(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_active(false)
            .with_visible(false)
            .with_inner_size(size);
        if !self.linked_player_created
            && let Some([x, y]) = screen_pos
        {
            builder = builder.with_position(Pos2::new(x as f32 / scale, y as f32 / scale));
        }

        self.linked_player_created = true;
        let mut newly_styled = false;
        let mut layout_dirty = false;
        let is_light = self.theme.mode == UiMode::SoundCloudClassic
            && self.theme.classic_variant == ClassicVariant::Light;
        let bg_fill = if is_light {
            Color32::from_rgb(245, 245, 248)
        } else {
            Color32::from_rgb(24, 25, 29)
        };
        let border_col = if is_light {
            Color32::from_black_alpha(32)
        } else {
            Color32::from_white_alpha(28)
        };
        let text_primary = if is_light {
            Color32::from_rgb(24, 24, 28)
        } else {
            Color32::WHITE
        };
        let text_secondary = if is_light {
            Color32::from_rgb(100, 102, 110)
        } else {
            Color32::from_gray(208)
        };
        let hover_bg = if is_light {
            Color32::from_black_alpha(18)
        } else {
            Color32::from_white_alpha(20)
        };

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(LINKED_PLAYER_TITLE),
            builder,
            |ui, _class| {
                let vctx = ui.ctx().clone();
                if vctx.input(|i| i.viewport().close_requested()) {
                    self.glass_layout.linked_capsule.enabled = false;
                    layout_dirty = true;
                    hide_window_no_destroy(self.linked_player_hwnd);
                    unbind_linked_player(self.hwnd);
                    return;
                }

                if self.linked_player_hwnd == 0 {
                    self.linked_player_hwnd = find_hwnd_by_title(LINKED_PLAYER_TITLE);
                }
                let child_hwnd = self.linked_player_hwnd;
                player.child = child_hwnd;

                if child_hwnd != 0 && !self.linked_player_styled {
                    enable_transparent_rounded_viewport_with_owner(child_hwnd, Some(self.hwnd));
                    self.linked_player_styled = true;
                    newly_styled = true;
                }

                if !allow_visible {
                    if child_hwnd != 0 {
                        hide_window_no_destroy(child_hwnd);
                    }
                    unbind_linked_player(self.hwnd);
                    return;
                }
                if !want_visible {
                    // Main window is minimized or hidden to tray: hide the capsule without
                    // unbinding `LINKED_PLAYER` so `WM_SIZE(SIZE_RESTORED)` / `WM_SHOWWINDOW`
                    // restores it synchronously when the main window returns.
                    if child_hwnd != 0 {
                        hide_window_no_destroy(child_hwnd);
                    }
                    return;
                }

                let radius = if is_vertical { 22 } else { 29 };
                let inset_logical = 1.5_f32;
                if self
                    .linked_player_last_size
                    .is_none_or(|prev| (prev - size).length_sq() > 1.0)
                {
                    self.linked_player_last_size = Some(size);
                    vctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
                }

                if child_hwnd != 0 && self.linked_player_styled {
                    let w_px = (size.x * scale).round().max(1.0) as i32;
                    let h_px = (size.y * scale).round().max(1.0) as i32;
                    set_linked_capsule_shape(
                        child_hwnd,
                        w_px,
                        h_px,
                        inset_logical * scale,
                        radius as f32 * scale,
                        !self.has_alpha_compositing,
                    );
                    if !newly_styled {
                        bind_linked_player(self.hwnd, player);
                        show_window_no_activate(child_hwnd);
                        if !self.linked_player_shown {
                            remove_from_taskbar_com(child_hwnd);
                            self.linked_player_shown = true;
                        }
                    }
                }

                let area = ui.max_rect();
                let surface = area.shrink(inset_logical);
                ui.painter().rect(
                    surface,
                    CornerRadius::same(radius),
                    bg_fill,
                    Stroke::new(1.0, border_col),
                    StrokeKind::Inside,
                );

                // Background right-click menu for side selection & docking back inside
                // (Sense::empty() + container_context_menu never steals primary clicks from player buttons)
                let bg_resp = ui.interact(
                    surface,
                    ui.scope_id().with("linked_capsule_bg"),
                    Sense::empty(),
                );
                attach_linked_capsule_context_menu(
                    &bg_resp,
                    &mut self.glass_layout.linked_capsule,
                    &mut layout_dirty,
                );

                // 6-dot drag handle (left on Bottom/Top, top on Left/Right)
                let handle = if is_vertical {
                    Rect::from_min_size(
                        Pos2::new(surface.center().x - 18.0, surface.top() + 3.0),
                        Vec2::new(36.0, 18.0),
                    )
                } else {
                    Rect::from_min_size(
                        Pos2::new(surface.left() + 8.0, surface.center().y - 16.0),
                        Vec2::new(22.0, 32.0),
                    )
                };
                let drag = ui
                    .interact(handle, ui.scope_id().with("player_handle"), Sense::drag())
                    .on_hover_cursor(if self.linked_capsule_drag.is_some() {
                        egui::CursorIcon::Grabbing
                    } else {
                        egui::CursorIcon::Grab
                    })
                    .on_hover_text(loc(
                        "Drag to any side (Bottom / Top / Left / Right) · Right-click for menu",
                        "Перетащи к любой стороне (Снизу / Сверху / Слева / Справа) · ПКМ — меню",
                    ));
                attach_linked_capsule_context_menu(
                    &drag,
                    &mut self.glass_layout.linked_capsule,
                    &mut layout_dirty,
                );

                let dot_col = if drag.hovered() || drag.dragged() {
                    accent
                } else {
                    text_secondary.gamma_multiply(0.75)
                };
                if is_vertical {
                    for col in 0..3 {
                        for row in 0..2 {
                            ui.painter().circle_filled(
                                handle.center()
                                    + Vec2::new(col as f32 * 5.0 - 5.0, row as f32 * 4.5 - 2.25),
                                1.5,
                                dot_col,
                            );
                        }
                    }
                } else {
                    for col in 0..2 {
                        for row in 0..3 {
                            ui.painter().circle_filled(
                                handle.center()
                                    + Vec2::new(col as f32 * 4.5 - 2.25, row as f32 * 5.0 - 5.0),
                                1.5,
                                dot_col,
                            );
                        }
                    }
                }

                let drag_origin_id = drag.id.with("screen_drag_origin");
                if (drag.drag_started() || drag.dragged())
                    && let Some(cursor) = crate::win_dwm::cursor_screen()
                    && let Some(parent_rc) = crate::win_dwm::window_rect_physical(self.hwnd)
                {
                    let (start_cursor, start_offset) = ui.data_mut(|d| {
                        *d.get_temp_mut_or_insert_with(drag_origin_id, || {
                            (cursor, self.glass_layout.linked_capsule.offset)
                        })
                    });
                    let preview_side = detect_linked_capsule_side(cursor, parent_rc);
                    self.linked_capsule_drag = Some(preview_side);
                    if preview_side == side {
                        let dx = (cursor[0] - start_cursor[0]) / scale;
                        let dy = (cursor[1] - start_cursor[1]) / scale;
                        let next_off = if is_vertical {
                            [0.0, (start_offset[1] + dy).clamp(-260.0, 260.0)]
                        } else {
                            [(start_offset[0] + dx).clamp(-360.0, 360.0), 0.0]
                        };
                        self.glass_layout.linked_capsule.offset = next_off;
                        player.offset = next_off;
                        bind_linked_player(self.hwnd, player);
                    }
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                    vctx.request_repaint();
                }
                if drag.drag_stopped() {
                    ui.data_mut(|d| d.remove::<([f32; 2], [f32; 2])>(drag_origin_id));
                    if let Some(target_side) = self.linked_capsule_drag.take()
                        && target_side != side
                    {
                        self.glass_layout.linked_capsule.side = target_side;
                        self.glass_layout.linked_capsule.offset = [0.0, 0.0];
                        self.hub.push_toast(format!(
                            "{}: {}",
                            loc("Player capsule", "Капсула плеера"),
                            if self.language == LanguageSetting::English {
                                target_side.label_en()
                            } else {
                                target_side.label_ru()
                            }
                        ));
                    }
                    layout_dirty = true;
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }

                let content = if is_vertical {
                    Rect::from_min_max(
                        surface.min + Vec2::new(10.0, 24.0),
                        surface.max - Vec2::new(10.0, 10.0),
                    )
                } else {
                    Rect::from_min_max(
                        surface.min + Vec2::new(34.0, 4.0),
                        surface.max - Vec2::new(14.0, 4.0),
                    )
                };
                let mut controls = ui.new_child(egui::UiBuilder::new().max_rect(content));
                let panel_state = (
                    self.lyrics_open,
                    self.dsp_open,
                    self.sleep_timer_open,
                    self.hub.add_to_playlist_track.is_some(),
                    self.glass_layout.panel(PanelKind::Queue).visible,
                    self.hub.page,
                    self.hub.like_alert_seq,
                );
                let capsule_accent = if self.theme.mode == UiMode::CustomGlassStudio
                    && accent != Color32::WHITE
                {
                    accent
                } else {
                    SC_ORANGE
                };
                if is_vertical {
                    self.draw_vertical_capsule_player(
                        &mut controls,
                        snap,
                        text_primary,
                        text_secondary,
                        hover_bg,
                        capsule_accent,
                    );
                } else {
                    self.draw_soundcloud_bottom_player(
                        &mut controls,
                        snap,
                        text_primary,
                        text_secondary,
                        hover_bg,
                        capsule_accent,
                    );
                }
                let opens_root_panel = (!panel_state.0 && self.lyrics_open)
                    || (!panel_state.1 && self.dsp_open)
                    || (!panel_state.2 && self.sleep_timer_open)
                    || (!panel_state.3 && self.hub.add_to_playlist_track.is_some())
                    || (panel_state.4 != self.glass_layout.panel(PanelKind::Queue).visible)
                    || (panel_state.5 != self.hub.page)
                    || (panel_state.6 != self.hub.like_alert_seq);
                if opens_root_panel {
                    // Popups opened from the secondary viewport render cleanly in the main window.
                    self.sleep_timer_anchor = None;
                    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Focus);
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
            },
        );

        if layout_dirty {
            let _ = self
                .hub
                .api
                .storage()
                .set_json("glass_layout_v1", &self.glass_layout);
        }
        if newly_styled {
            ctx.request_repaint();
        }
        want_visible
            && self.linked_player_styled
            && self.linked_player_hwnd != 0
            && self.glass_layout.linked_capsule.enabled
    }

    /// Draws a glowing target edge indicator on the main window while dragging the separate capsule.
    pub(super) fn draw_linked_capsule_drop_preview(&self, ctx: &Context, accent: Color32) {
        let Some(side) = self.linked_capsule_drag else {
            return;
        };
        let bounds = ctx.content_rect();
        let fg = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            Id::unique("linked_capsule_drop_preview"),
        ));
        let fill = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 52);
        let stroke = Stroke::new(
            2.0,
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 220),
        );
        let pad = 10.0;
        let zone = match side {
            LinkedCapsuleSide::Bottom => Rect::from_min_max(
                Pos2::new(bounds.left() + 60.0, bounds.bottom() - 42.0),
                Pos2::new(bounds.right() - 60.0, bounds.bottom() - pad),
            ),
            LinkedCapsuleSide::Top => Rect::from_min_max(
                Pos2::new(bounds.left() + 60.0, bounds.top() + 42.0),
                Pos2::new(bounds.right() - 60.0, bounds.top() + 74.0),
            ),
            LinkedCapsuleSide::Left => Rect::from_min_max(
                Pos2::new(bounds.left() + pad, bounds.top() + 70.0),
                Pos2::new(bounds.left() + 44.0, bounds.bottom() - 70.0),
            ),
            LinkedCapsuleSide::Right => Rect::from_min_max(
                Pos2::new(bounds.right() - 44.0, bounds.top() + 70.0),
                Pos2::new(bounds.right() - pad, bounds.bottom() - 70.0),
            ),
        };
        fg.rect(zone, CornerRadius::same(16), fill, stroke, StrokeKind::Inside);
        let label = format!(
            "{} · {}",
            loc("Dock capsule", "Капсула"),
            if self.language == LanguageSetting::English {
                side.label_en()
            } else {
                side.label_ru()
            }
        );
        let pill = Rect::from_center_size(zone.center(), Vec2::new(152.0, 26.0));
        fg.rect(
            pill,
            CornerRadius::same(13),
            Color32::from_rgba_unmultiplied(18, 19, 24, 232),
            stroke,
            StrokeKind::Inside,
        );
        fg.text(
            pill.center(),
            Align2::CENTER_CENTER,
            label,
            crate::fonts::font_semibold(11.5),
            Color32::WHITE,
        );
    }
}

fn attach_linked_capsule_context_menu(
    resp: &egui::Response,
    cfg: &mut crate::layout::LinkedCapsuleConfig,
    dirty: &mut bool,
) {
    let build = |ui: &mut Ui| {
        ui.label(txt_semi(
            loc("Capsule position", "Позиция окна-капсулы"),
            11.5,
            Color32::from_gray(180),
        ));
        ui.separator();
        for (side, icon, ru, en) in [
            (LinkedCapsuleSide::Bottom, "▼", "Снизу окна", "Bottom of window"),
            (LinkedCapsuleSide::Top, "▲", "Сверху окна", "Top of window"),
            (LinkedCapsuleSide::Left, "◀", "Слева от окна", "Left of window"),
            (LinkedCapsuleSide::Right, "▶", "Справа от окна", "Right of window"),
        ] {
            let active = cfg.side == side;
            let text = if active {
                format!("✓ {icon} {}", loc(en, ru))
            } else {
                format!("   {icon} {}", loc(en, ru))
            };
            if ui.button(text).clicked() {
                cfg.side = side;
                cfg.offset = [0.0, 0.0];
                *dirty = true;
                ui.close();
            }
        }
        ui.separator();
        if ui
            .button(loc("Reset offset", "Сбросить смещение"))
            .clicked()
        {
            cfg.offset = [0.0, 0.0];
            *dirty = true;
            ui.close();
        }
        if ui
            .button(loc("Dock inside main window", "Вернуть внутрь главного окна"))
            .clicked()
        {
            cfg.enabled = false;
            *dirty = true;
            ui.close();
        }
    };
    if resp.sense.senses_click() {
        resp.context_menu(build);
    } else {
        resp.container_context_menu(build);
    }
}
