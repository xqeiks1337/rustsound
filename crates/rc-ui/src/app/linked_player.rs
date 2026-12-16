use super::*;
use crate::win_dwm::{
    LinkedPlayerWindow, bind_linked_player, enable_transparent_rounded_viewport,
    find_hwnd_by_title, hide_window_no_destroy, show_window_no_activate, unbind_linked_player,
};

const LINKED_PLAYER_TITLE: &str = "Rustsound Player";

impl RustsoundApp {
    /// Maintains the linked player window lifecycle without destroying/recreating its OS HWND
    /// when entering/exiting Zen mode, Mini-player, or tray hiding (eliminates the Windows white
    /// caption/border flash on Zen exit and preserves focus & DPI).
    pub(super) fn sync_linked_player(
        &mut self,
        ctx: &Context,
        snap: &PlaybackSnapshot,
        accent: Color32,
        allow_visible: bool,
    ) -> bool {
        let feature_enabled = self.hub.prefs.linked_player
            && !self.safe_mode
            && !ctx.embed_viewports()
            && matches!(self.hub.auth, AuthPhase::Authenticated(_));

        if !feature_enabled {
            if self.linked_player_hwnd != 0 {
                hide_window_no_destroy(self.linked_player_hwnd);
                self.linked_player_hwnd = 0;
            }
            self.linked_player_created = false;
            self.linked_player_styled = false;
            unbind_linked_player(self.hwnd);
            return false;
        }

        let eligible_layout = allow_visible
            && (self.theme.mode == UiMode::SoundCloudClassic
                || (!self.studio_drawer.layout_edit_overlay
                    && !self.glass_layout.edit_mode
                    && self.glass_layout.panel(PanelKind::Player).visible
                    && !self.glass_layout.panel(PanelKind::Player).detached));

        let scale = ctx.pixels_per_point().max(0.5);
        let custom = self.theme.mode == UiMode::CustomGlassStudio;
        let panel = self.glass_layout.panel(PanelKind::Player);
        let width = (ctx.content_rect().width() - 24.0).max(440.0);
        let size = if custom {
            Vec2::new(panel.custom_extent.unwrap_or(960.0).clamp(440.0, width),
                panel.size[1].clamp(48.0,112.0))
        } else {
            Vec2::new(width.min(960.0),54.0)
        };
        let radius = if custom { panel.rounding.clamp(4.0,32.0) as u8 } else { 16 };
        let opacity = if custom { (panel.opacity.clamp(0.2,1.0)*255.0) as u8 } else { 255 };
        let mut player = LinkedPlayerWindow {
            child: self.linked_player_hwnd,
            size: [size.x, size.y],
            offset: self.hub.prefs.linked_player_offset,
            pixels_per_point: scale,
        };
        let screen_pos = if eligible_layout {
            player.screen_position(self.hwnd)
        } else {
            None
        };
        let want_visible = eligible_layout && screen_pos.is_some();

        // If the window has never been created and shouldn't be shown yet (e.g. launched into Zen),
        // don't spawn a hidden viewport prematurely.
        if !want_visible && !self.linked_player_created {
            unbind_linked_player(self.hwnd);
            return false;
        }

        // First-frame creation stays hidden until frameless Win32/DWM styles are applied,
        // preventing any transient standard Windows titlebar/border frame.
        let show_now = want_visible && self.linked_player_styled;

        let mut builder = egui::ViewportBuilder::default()
            .with_title(LINKED_PLAYER_TITLE)
            .with_taskbar(false)
            .with_decorations(false)
            .with_transparent(true)
            .with_resizable(false)
            .with_visible(show_now)
            .with_inner_size(size);
        if !self.linked_player_created
            && let Some([x, y]) = screen_pos
        {
            builder = builder.with_position(Pos2::new(x as f32 / scale, y as f32 / scale));
        }

        self.linked_player_created = true;
        let mut newly_styled = false;

        ctx.show_viewport_immediate(
            egui::ViewportId::from_hash_of(LINKED_PLAYER_TITLE),
            builder,
            |ui, _class| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    self.hub.prefs.linked_player = false;
                    self.hub.save_prefs();
                    return;
                }

                if self.linked_player_hwnd == 0 {
                    self.linked_player_hwnd = find_hwnd_by_title(LINKED_PLAYER_TITLE);
                }
                let child_hwnd = self.linked_player_hwnd;
                player.child = child_hwnd;

                if child_hwnd != 0 && !self.linked_player_styled {
                    enable_transparent_rounded_viewport(child_hwnd);
                    self.linked_player_styled = true;
                    newly_styled = true;
                }

                if !want_visible {
                    if child_hwnd != 0 {
                        hide_window_no_destroy(child_hwnd);
                    }
                    unbind_linked_player(self.hwnd);
                    return;
                }

                if child_hwnd != 0 && self.linked_player_styled {
                    bind_linked_player(self.hwnd, player);
                    show_window_no_activate(child_hwnd);
                }

                let area = ui.max_rect();
                let surface = area.shrink(2.0);
                ui.painter().rect(
                    surface,
                    CornerRadius::same(radius),
                    Color32::from_rgba_unmultiplied(25, 26, 30, opacity),
                    Stroke::new(1.0, Color32::from_white_alpha(28)),
                    StrokeKind::Inside,
                );
                let handle = Rect::from_min_size(
                    area.left_center() - Vec2::new(0.0, 15.0),
                    Vec2::new(25.0, 30.0),
                );
                let drag = ui
                    .interact(handle, ui.scope_id().with("player_handle"), Sense::drag())
                    .on_hover_cursor(egui::CursorIcon::Grab)
                    .on_hover_text(loc("Move the player", "Переместить плеер"));
                for column in 0..2 {
                    for row in 0..3 {
                        ui.painter().circle_filled(
                            handle.center()
                                + Vec2::new(column as f32 * 4.0 - 2.0, row as f32 * 4.0 - 4.0),
                            1.4,
                            Color32::WHITE,
                        );
                    }
                }
                let anchor = drag.id.with("screen_origin");
                if (drag.drag_started() || drag.dragged())
                    && let Some(cursor) = crate::win_dwm::cursor_screen() {
                        let (start, pos) = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(anchor, || (cursor, player.offset)));
                        player.offset = [pos[0] + (cursor[0]-start[0])/scale, pos[1] + (cursor[1]-start[1])/scale];
                        if let Some([x,y]) = player.screen_position(self.hwnd)
                            && let Some([px,py,w,h]) = crate::win_dwm::window_rect_physical(self.hwnd) {
                            player.offset = [(x-px-(w-(size.x*scale).round() as i32)/2) as f32/scale, (y-py-h) as f32/scale-6.0];
                            self.hub.prefs.linked_player_offset = player.offset;
                            bind_linked_player(self.hwnd,player);
                        }
                        ui.ctx().request_repaint();
                }
                if drag.drag_stopped() {
                    ui.data_mut(|d| d.remove::<([f32;2],[f32;2])>(anchor));
                    self.hub.save_prefs();
                }

                let content = Rect::from_min_max(
                    area.min + Vec2::new(26.0, 3.0),
                    area.max - Vec2::new(8.0, 3.0),
                );
                let mut controls = ui.new_child(egui::UiBuilder::new().max_rect(content));
                self.draw_soundcloud_bottom_player(
                    &mut controls,
                    snap,
                    Color32::WHITE,
                    Color32::from_gray(218),
                    Color32::from_black_alpha(115),
                    accent,
                );
            },
        );

        if newly_styled {
            ctx.request_repaint();
        }
        want_visible && self.hub.prefs.linked_player
    }
}
