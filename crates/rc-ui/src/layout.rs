use egui::{Color32, CornerRadius, Pos2, Rect, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PanelKind {
    Player,
    Search,
    Queue,
    #[doc(hidden)]
    Lyrics,
    Stats,
}

impl PanelKind {
    pub fn all() -> &'static [PanelKind] {
        &[
            PanelKind::Player,
            PanelKind::Queue,
            PanelKind::Stats,
            PanelKind::Search,
        ]
    }

    pub fn i18n_key(self) -> &'static str {
        match self {
            PanelKind::Player => "layout.panel_player",
            PanelKind::Search => "layout.panel_search",
            PanelKind::Queue => "layout.panel_queue",
            PanelKind::Lyrics => "layout.panel_stats",
            PanelKind::Stats => "layout.panel_stats",
        }
    }

    pub fn min_size(self) -> Vec2 {
        match self {
            PanelKind::Player => Vec2::new(190.0, 52.0),
            PanelKind::Queue => Vec2::new(220.0, 160.0),
            PanelKind::Search => Vec2::new(220.0, 42.0),
            PanelKind::Stats | PanelKind::Lyrics => Vec2::new(190.0, 110.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum DockEdge {
    #[default]
    Free,
    Top,
    Bottom,
    Left,
    Right,
}

impl DockEdge {
    pub fn i18n_key(self) -> &'static str {
        match self {
            DockEdge::Free => "layout.dock_free",
            DockEdge::Top => "layout.dock_top",
            DockEdge::Bottom => "layout.dock_bottom",
            DockEdge::Left => "layout.dock_left",
            DockEdge::Right => "layout.dock_right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum GlassBackgroundMode {
    /// True per-pixel transparent window showing desktop behind floating islands.
    #[default]
    TransparentDesktop,
    /// Frosted Acrylic blur behind panels.
    AcrylicGlass,
    /// Solid / Ambient wallpaper backdrop.
    Wallpaper,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PanelLayoutConfig {
    pub visible: bool,
    pub dock: DockEdge,
    /// Normalized anchor position `(0.0..=1.0)` inside the main viewport when `dock == Free`.
    pub pos_norm: [f32; 2],
    pub size: [f32; 2],
    pub opacity: f32,
    pub rounding: f32,
    /// Optional explicit width override when `Player` / `Search` is docked `Top` or `Bottom`.
    #[serde(default)]
    pub custom_extent: Option<f32>,
    /// Renders this panel in its own independent OS-level transparent viewport outside the main window.
    #[serde(default)]
    pub detached: bool,
    /// When detached at top edge (or enabled), collapses Player Capsule into a compact Dynamic Island pill.
    #[serde(default)]
    pub dynamic_island: bool,
    /// Saved screen coordinates for detached OS window.
    #[serde(default = "default_detached_pos")]
    pub detached_pos: [f32; 2],
}

fn default_detached_pos() -> [f32; 2] {
    [420.0, 14.0]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayoutProfile {
    pub name: String,
    pub background_mode: GlassBackgroundMode,
    pub panels: HashMap<PanelKind, PanelLayoutConfig>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum LinkedCapsuleSide {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

impl LinkedCapsuleSide {
    pub fn is_vertical(self) -> bool {
        matches!(self, Self::Left | Self::Right)
    }

    pub fn all() -> [Self; 4] {
        [Self::Bottom, Self::Top, Self::Left, Self::Right]
    }

    pub fn label_ru(self) -> &'static str {
        match self {
            Self::Bottom => "Снизу",
            Self::Top => "Сверху",
            Self::Left => "Слева",
            Self::Right => "Справа",
        }
    }

    pub fn label_en(self) -> &'static str {
        match self {
            Self::Bottom => "Bottom",
            Self::Top => "Top",
            Self::Left => "Left",
            Self::Right => "Right",
        }
    }
}

fn default_linked_capsule_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct LinkedCapsuleConfig {
    #[serde(default = "default_linked_capsule_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub side: LinkedCapsuleSide,
    #[serde(default)]
    pub offset: [f32; 2],
}

impl Default for LinkedCapsuleConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            side: LinkedCapsuleSide::Bottom,
            offset: [0.0, 0.0],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerHost {
    LinkedCapsule,
    DetachedWidget,
    InsideMain,
}

pub fn resolve_player_host(
    player_panel: &PanelLayoutConfig,
    linked_capsule: &LinkedCapsuleConfig,
    safe_mode: bool,
    embed_viewports: bool,
) -> PlayerHost {
    if !player_panel.visible {
        return PlayerHost::InsideMain;
    }
    if player_panel.detached {
        return PlayerHost::DetachedWidget;
    }
    if linked_capsule.enabled && !safe_mode && !embed_viewports {
        return PlayerHost::LinkedCapsule;
    }
    PlayerHost::InsideMain
}

/// Maps a physical screen cursor position to the nearest side of `parent_rect` (`[x, y, w, h]`).
pub fn detect_linked_capsule_side(
    cursor_phys: [f32; 2],
    parent_rect_phys: [i32; 4],
) -> LinkedCapsuleSide {
    let [px, py, pw, ph] = parent_rect_phys;
    let half_w = (pw as f32 * 0.5).max(1.0);
    let half_h = (ph as f32 * 0.5).max(1.0);
    let dx = (cursor_phys[0] - (px as f32 + half_w)) / half_w;
    let dy = (cursor_phys[1] - (py as f32 + half_h)) / half_h;
    if dx.abs() > dy.abs() {
        if dx < 0.0 {
            LinkedCapsuleSide::Left
        } else {
            LinkedCapsuleSide::Right
        }
    } else if dy < 0.0 {
        LinkedCapsuleSide::Top
    } else {
        LinkedCapsuleSide::Bottom
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GlassLayoutState {
    #[serde(default)]
    pub background_mode: GlassBackgroundMode,
    #[serde(default)]
    pub edit_mode: bool,
    #[serde(default)]
    pub panels: HashMap<PanelKind, PanelLayoutConfig>,
    #[serde(default)]
    pub linked_capsule: LinkedCapsuleConfig,
    #[serde(default)]
    pub active_profile: String,
    #[serde(default)]
    pub profiles: Vec<LayoutProfile>,
}

impl Default for GlassLayoutState {
    fn default() -> Self {
        let mut panels = HashMap::new();
        panels.insert(
            PanelKind::Player,
            PanelLayoutConfig {
                visible: true,
                dock: DockEdge::Bottom,
                pos_norm: [0.5, 0.94],
                size: [860.0, 62.0],
                opacity: 0.84,
                rounding: 22.0,
                custom_extent: None,
                detached: false,
                dynamic_island: false,
                detached_pos: default_detached_pos(),
            },
        );
        panels.insert(
            PanelKind::Search,
            PanelLayoutConfig {
                visible: false,
                dock: DockEdge::Top,
                pos_norm: [0.5, 0.08],
                size: [360.0, 44.0],
                opacity: 0.78,
                rounding: 16.0,
                custom_extent: None,
                detached: false,
                dynamic_island: false,
                detached_pos: default_detached_pos(),
            },
        );
        panels.insert(
            PanelKind::Queue,
            PanelLayoutConfig {
                visible: true,
                dock: DockEdge::Right,
                pos_norm: [0.98, 0.5],
                size: [274.0, 420.0],
                opacity: 0.74,
                rounding: 16.0,
                custom_extent: None,
                detached: false,
                dynamic_island: false,
                detached_pos: default_detached_pos(),
            },
        );
        panels.insert(
            PanelKind::Stats,
            PanelLayoutConfig {
                visible: false,
                dock: DockEdge::Left,
                pos_norm: [0.16, 0.82],
                size: [240.0, 148.0],
                opacity: 0.74,
                rounding: 16.0,
                custom_extent: None,
                detached: false,
                dynamic_island: false,
                detached_pos: default_detached_pos(),
            },
        );
        Self {
            background_mode: GlassBackgroundMode::TransparentDesktop,
            edit_mode: false,
            panels,
            linked_capsule: LinkedCapsuleConfig::default(),
            active_profile: "Default Islands".to_string(),
            profiles: Vec::new(),
        }
    }
}

impl GlassLayoutState {
    pub fn ensure_all_panels(&mut self) {
        self.ensure_all_panels_inner();
    }

    /// Keeps `background_mode` aligned when switching DWM backdrop styles or applying presets
    /// so `Solid` / `Mica` / `Acrylic` / `Transparent` never leave an older mode stuck.
    pub fn sync_background_mode_for_backdrop(&mut self, backdrop: crate::theme::DwmBackdrop) {
        self.background_mode = match backdrop {
            crate::theme::DwmBackdrop::Acrylic => GlassBackgroundMode::AcrylicGlass,
            crate::theme::DwmBackdrop::Transparent => GlassBackgroundMode::TransparentDesktop,
            crate::theme::DwmBackdrop::Solid | crate::theme::DwmBackdrop::Mica => {
                GlassBackgroundMode::Wallpaper
            }
        };
    }

    /// Guaranteed 1-click escape from any custom image, GIF/video, ambient shader, or Mica/Acrylic
    /// backdrop back to a clean solid Glass Studio background.
    pub fn reset_to_clean_background(
        &mut self,
        studio: &mut crate::theme::CustomStudioConfig,
    ) {
        studio.custom_wallpaper = None;
        studio.widgets.show_ambient_glow = false;
        studio.dwm_backdrop = crate::theme::DwmBackdrop::Solid;
        self.background_mode = GlassBackgroundMode::Wallpaper;
    }

    fn ensure_all_panels_inner(&mut self) {
        self.panels.remove(&PanelKind::Lyrics);
        let def = Self::default();
        for kind in PanelKind::all() {
            self.panels
                .entry(*kind)
                .or_insert_with(|| def.panels[kind].clone());
        }
    }

    pub fn panel(&self, kind: PanelKind) -> PanelLayoutConfig {
        let def_kind = if kind == PanelKind::Lyrics {
            PanelKind::Stats
        } else {
            kind
        };
        self.panels
            .get(&def_kind)
            .cloned()
            .unwrap_or_else(|| Self::default().panels[&def_kind].clone())
    }

    pub fn panel_mut(&mut self, kind: PanelKind) -> &mut PanelLayoutConfig {
        self.ensure_all_panels();
        let def_kind = if kind == PanelKind::Lyrics {
            PanelKind::Stats
        } else {
            kind
        };
        self.panels.get_mut(&def_kind).unwrap()
    }

    /// Computes screen position & clamped size for a floating/docked panel inside `bounds`.
    pub fn compute_panel_rect(&self, kind: PanelKind, bounds: Rect) -> Rect {
        let cfg = self.panel(kind);
        let pad = 14.0;
        let min_sz = kind.min_size();
        let max_w = (bounds.width() - pad * 2.0).max(min_sz.x);
        let max_h = (bounds.height() - pad * 2.0).max(min_sz.y);
        let w = cfg.size[0].clamp(min_sz.x, max_w);
        let h = cfg.size[1].clamp(min_sz.y, max_h);

        let pos = match cfg.dock {
            DockEdge::Top => Pos2::new(bounds.center().x - w * 0.5, bounds.top() + pad),
            DockEdge::Bottom => Pos2::new(bounds.center().x - w * 0.5, bounds.bottom() - h - pad),
            DockEdge::Left => Pos2::new(bounds.left() + pad, bounds.center().y - h * 0.5),
            DockEdge::Right => Pos2::new(bounds.right() - w - pad, bounds.center().y - h * 0.5),
            DockEdge::Free => {
                let x =
                    bounds.left() + cfg.pos_norm[0].clamp(0.0, 1.0) * (bounds.width() - w).max(0.0);
                let y =
                    bounds.top() + cfg.pos_norm[1].clamp(0.0, 1.0) * (bounds.height() - h).max(0.0);
                Pos2::new(x, y)
            }
        };
        Rect::from_min_size(pos, Vec2::new(w, h))
    }

    /// Updates `pos_norm` from an arbitrary screen rectangle inside `bounds`.
    pub fn set_free_pos_from_rect(&mut self, kind: PanelKind, rect: Rect, bounds: Rect) {
        let cfg = self.panel_mut(kind);
        cfg.dock = DockEdge::Free;
        let avail_w = (bounds.width() - rect.width()).max(1.0);
        let avail_h = (bounds.height() - rect.height()).max(1.0);
        cfg.pos_norm = [
            ((rect.left() - bounds.left()) / avail_w).clamp(0.0, 1.0),
            ((rect.top() - bounds.top()) / avail_h).clamp(0.0, 1.0),
        ];
    }

    /// Resizes a panel smoothly from one of its edges/corners.
    pub fn resize_from_edge(
        &mut self,
        kind: PanelKind,
        edge: ResizeEdge,
        delta: Vec2,
        bounds: Rect,
        centered_horizontal: bool,
    ) {
        let cfg = self.panel_mut(kind);
        let dock = cfg.dock;
        let min_sz = kind.min_size();
        let max_w = (bounds.width() - 24.0).max(min_sz.x);
        let max_h = (bounds.height() - 24.0).max(min_sz.y);

        if kind == PanelKind::Player && matches!(dock, DockEdge::Top | DockEdge::Bottom) {
            // Adjust horizontal extent symmetrically if centered, or directly from side
            let mul = if centered_horizontal { 2.0 } else { 1.0 };
            let cur_w = cfg
                .custom_extent
                .unwrap_or((bounds.width() - 28.0).max(540.0));
            let mut next_w = cur_w;
            if edge.has_left() {
                next_w -= delta.x * mul;
            }
            if edge.has_right() {
                next_w += delta.x * mul;
            }
            if edge.has_left() || edge.has_right() {
                let clamped = next_w.clamp(520.0, (bounds.width() - 16.0).max(540.0));
                if clamped >= bounds.width() - 32.0 {
                    cfg.custom_extent = None;
                } else {
                    cfg.custom_extent = Some(clamped);
                }
            }
            let mut next_h = cfg.size[1];
            if edge.has_top() && dock == DockEdge::Bottom {
                next_h -= delta.y;
            } else if edge.has_bottom() && dock == DockEdge::Top {
                next_h += delta.y;
            }
            cfg.size[1] = next_h.clamp(48.0, 112.0);
            return;
        }

        if matches!(dock, DockEdge::Left | DockEdge::Right) {
            let mut next_w = cfg.size[0];
            if edge.has_right() && dock == DockEdge::Left {
                next_w += delta.x;
            } else if edge.has_left() && dock == DockEdge::Right {
                next_w -= delta.x;
            }
            let (lo, hi): (f32, f32) = match kind {
                PanelKind::Player => (164.0, 320.0),
                PanelKind::Queue => (210.0, 440.0),
                _ => (min_sz.x, 400.0),
            };
            let max_clamped = hi.min(max_w).max(lo);
            cfg.size[0] = next_w.clamp(lo, max_clamped);
            return;
        }

        if matches!(dock, DockEdge::Top | DockEdge::Bottom) {
            let mut next_h = cfg.size[1];
            if edge.has_top() && dock == DockEdge::Bottom {
                next_h -= delta.y;
            } else if edge.has_bottom() && dock == DockEdge::Top {
                next_h += delta.y;
            }
            cfg.size[1] = next_h.clamp(min_sz.y, (bounds.height() * 0.48).max(min_sz.y));
            if edge.has_left() || edge.has_right() {
                let mul = if centered_horizontal { 2.0 } else { 1.0 };
                let mut next_w = cfg.custom_extent.unwrap_or(cfg.size[0]);
                if edge.has_left() {
                    next_w -= delta.x * mul;
                }
                if edge.has_right() {
                    next_w += delta.x * mul;
                }
                cfg.size[0] = next_w.clamp(min_sz.x, max_w);
                cfg.custom_extent = Some(cfg.size[0]);
            }
            return;
        }

        // DockEdge::Free: resize both size and pos_norm smoothly while anchored on opposite edge
        let old_rect = {
            let w = cfg.size[0].clamp(min_sz.x, max_w);
            let h = cfg.size[1].clamp(min_sz.y, max_h);
            let x = bounds.left() + cfg.pos_norm[0].clamp(0.0, 1.0) * (bounds.width() - w).max(0.0);
            let y = bounds.top() + cfg.pos_norm[1].clamp(0.0, 1.0) * (bounds.height() - h).max(0.0);
            Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h))
        };
        let mut min_p = old_rect.min;
        let mut max_p = old_rect.max;
        if edge.has_left() {
            let hi = (max_p.x - min_sz.x).max(bounds.left());
            min_p.x = (min_p.x + delta.x).clamp(bounds.left(), hi);
        }
        if edge.has_right() {
            let lo = (min_p.x + min_sz.x).min(bounds.right());
            max_p.x = (max_p.x + delta.x).clamp(lo, bounds.right());
        }
        if edge.has_top() {
            let hi = (max_p.y - min_sz.y).max(bounds.top());
            min_p.y = (min_p.y + delta.y).clamp(bounds.top(), hi);
        }
        if edge.has_bottom() {
            let lo = (min_p.y + min_sz.y).min(bounds.bottom());
            max_p.y = (max_p.y + delta.y).clamp(lo, bounds.bottom());
        }
        let new_rect = Rect::from_min_max(min_p, max_p);
        cfg.size = [
            new_rect.width().clamp(min_sz.x, max_w),
            new_rect.height().clamp(min_sz.y, max_h),
        ];
        let avail_w = (bounds.width() - new_rect.width()).max(1.0);
        let avail_h = (bounds.height() - new_rect.height()).max(1.0);
        cfg.pos_norm = [
            ((new_rect.left() - bounds.left()) / avail_w).clamp(0.0, 1.0),
            ((new_rect.top() - bounds.top()) / avail_h).clamp(0.0, 1.0),
        ];
    }

    pub fn save_profile(&mut self, name: String) {
        let clean = name.trim().to_string();
        if clean.is_empty() {
            return;
        }
        let prof = LayoutProfile {
            name: clean.clone(),
            background_mode: self.background_mode,
            panels: self.panels.clone(),
        };
        if let Some(existing) = self.profiles.iter_mut().find(|p| p.name == clean) {
            *existing = prof;
        } else {
            self.profiles.push(prof);
        }
        self.active_profile = clean;
    }

    pub fn load_profile(&mut self, name: &str) {
        if let Some(prof) = self.profiles.iter().find(|p| p.name == name).cloned() {
            self.background_mode = prof.background_mode;
            self.panels = prof.panels;
            self.active_profile = prof.name;
            self.ensure_all_panels();
        }
    }

    pub fn export_json(&self) -> anyhow::Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn import_json(raw: &str) -> anyhow::Result<Self> {
        let mut parsed: Self = serde_json::from_str(raw)?;
        parsed.ensure_all_panels();
        Ok(parsed)
    }

    /// Returns panel surface opacity byte, subtly boosted in `TransparentDesktop`
    /// where Windows renders unblurred transparency so text stays crisp over busy windows.
    pub fn effective_panel_alpha(&self, kind: PanelKind) -> u8 {
        let raw = self.panel(kind).opacity.clamp(0.15, 0.98);
        let eff = if self.background_mode == GlassBackgroundMode::TransparentDesktop {
            (raw + 0.14).clamp(0.28, 0.95)
        } else {
            raw
        };
        (eff * 255.0) as u8
    }

    pub fn glass_frame(&self, kind: PanelKind, bg_tint: [u8; 4], accent: Color32) -> egui::Frame {
        let cfg = self.panel(kind);
        let alpha = self.effective_panel_alpha(kind);
        let fill = Color32::from_rgba_unmultiplied(bg_tint[0], bg_tint[1], bg_tint[2], alpha);
        let stroke = if self.edit_mode {
            Stroke::new(
                1.5,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 220),
            )
        } else {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 26))
        };
        egui::Frame::new()
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(cfg.rounding.clamp(4.0, 32.0) as u8))
            .inner_margin(egui::Margin::symmetric(14, 10))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    Left,
    Right,
    Top,
    Bottom,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl ResizeEdge {
    pub fn has_left(self) -> bool {
        matches!(self, Self::Left | Self::TopLeft | Self::BottomLeft)
    }
    pub fn has_right(self) -> bool {
        matches!(self, Self::Right | Self::TopRight | Self::BottomRight)
    }
    pub fn has_top(self) -> bool {
        matches!(self, Self::Top | Self::TopLeft | Self::TopRight)
    }
    pub fn has_bottom(self) -> bool {
        matches!(self, Self::Bottom | Self::BottomLeft | Self::BottomRight)
    }
    pub fn cursor(self) -> egui::CursorIcon {
        match self {
            Self::Left | Self::Right => egui::CursorIcon::ResizeHorizontal,
            Self::Top | Self::Bottom => egui::CursorIcon::ResizeVertical,
            Self::TopLeft | Self::BottomRight => egui::CursorIcon::ResizeNwSe,
            Self::TopRight | Self::BottomLeft => egui::CursorIcon::ResizeNeSw,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ActivePanelDrag {
    pub kind: PanelKind,
    pub start_min: Pos2,
    pub press_origin: Pos2,
    pub current_rect: Rect,
    pub preview_dock: DockEdge,
}

#[derive(Debug, Clone)]
pub struct ActiveNavDrag {
    pub start_min: Pos2,
    pub press_origin: Pos2,
    pub current_rect: Rect,
    pub preview_edge: DockEdge,
}

/// Detects which window edge drop-zone the pointer is currently hovering inside `bounds`.
pub fn detect_drop_edge(pointer: Pos2, bounds: Rect, allow_free: bool) -> DockEdge {
    let margin_tb = 66.0;
    let margin_lr = 84.0;
    let d_top = (pointer.y - bounds.top()).max(0.0);
    let d_bot = (bounds.bottom() - pointer.y).max(0.0);
    let d_left = (pointer.x - bounds.left()).max(0.0);
    let d_right = (bounds.right() - pointer.x).max(0.0);

    let candidates = [
        (DockEdge::Top, d_top / margin_tb, d_top < margin_tb),
        (DockEdge::Bottom, d_bot / margin_tb, d_bot < margin_tb),
        (DockEdge::Left, d_left / margin_lr, d_left < margin_lr),
        (DockEdge::Right, d_right / margin_lr, d_right < margin_lr),
    ];

    if let Some((edge, _, _)) = candidates
        .iter()
        .filter(|(_, _, inside)| *inside)
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
    {
        return *edge;
    }

    if allow_free {
        DockEdge::Free
    } else {
        candidates
            .iter()
            .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(edge, _, _)| *edge)
            .unwrap_or(DockEdge::Left)
    }
}

/// Paints visual edge drop-zone previews inside `bounds` while dragging a panel or nav dock.
pub fn paint_drop_zones(
    painter: &egui::Painter,
    bounds: Rect,
    active_edge: DockEdge,
    accent: Color32,
    allow_free: bool,
) {
    let pad = 10.0;
    let zones = [
        (
            DockEdge::Top,
            Rect::from_min_size(
                Pos2::new(bounds.left() + pad, bounds.top() + pad),
                Vec2::new((bounds.width() - pad * 2.0).max(40.0), 46.0),
            ),
        ),
        (
            DockEdge::Bottom,
            Rect::from_min_size(
                Pos2::new(bounds.left() + pad, bounds.bottom() - 56.0),
                Vec2::new((bounds.width() - pad * 2.0).max(40.0), 46.0),
            ),
        ),
        (
            DockEdge::Left,
            Rect::from_min_size(
                Pos2::new(bounds.left() + pad, bounds.top() + 66.0),
                Vec2::new(62.0, (bounds.height() - 132.0).max(60.0)),
            ),
        ),
        (
            DockEdge::Right,
            Rect::from_min_size(
                Pos2::new(bounds.right() - 72.0, bounds.top() + 66.0),
                Vec2::new(62.0, (bounds.height() - 132.0).max(60.0)),
            ),
        ),
    ];

    for (edge, rect) in zones {
        let hot = active_edge == edge;
        let fill = if hot {
            Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 60)
        } else {
            Color32::from_rgba_unmultiplied(255, 255, 255, 16)
        };
        let stroke = if hot {
            Stroke::new(2.0, accent)
        } else {
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 45))
        };
        painter.rect_filled(rect, CornerRadius::same(14), fill);
        painter.rect_stroke(
            rect,
            CornerRadius::same(14),
            stroke,
            egui::StrokeKind::Inside,
        );
        let label = match edge {
            DockEdge::Top => crate::i18n::tr("layout.dock_top"),
            DockEdge::Bottom => crate::i18n::tr("layout.dock_bottom"),
            DockEdge::Left => crate::i18n::tr("layout.dock_left"),
            DockEdge::Right => crate::i18n::tr("layout.dock_right"),
            DockEdge::Free => crate::i18n::tr("layout.dock_free"),
        };
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            label,
            crate::fonts::font_semibold(11.5),
            if hot {
                Color32::WHITE
            } else {
                Color32::from_rgba_unmultiplied(255, 255, 255, 150)
            },
        );
    }

    if allow_free && active_edge == DockEdge::Free {
        let badge = Rect::from_center_size(bounds.center(), Vec2::new(140.0, 32.0));
        painter.rect_filled(
            badge,
            CornerRadius::same(16),
            Color32::from_rgba_unmultiplied(16, 17, 22, 180),
        );
        painter.rect_stroke(
            badge,
            CornerRadius::same(16),
            Stroke::new(
                1.0,
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 150),
            ),
            egui::StrokeKind::Inside,
        );
        painter.text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            crate::i18n::tr("layout.dock_free"),
            crate::fonts::font_semibold(11.5),
            Color32::WHITE,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_layout_with_lyrics_deserializes_and_strips_lyrics() {
        let legacy = r#"{
            "background_mode": "TransparentDesktop",
            "edit_mode": false,
            "panels": {
                "Player": { "visible": true, "dock": "Bottom", "pos_norm": [0.5, 0.94], "size": [760.0, 68.0], "opacity": 0.78, "rounding": 22.0 },
                "Lyrics": { "visible": true, "dock": "Right", "pos_norm": [0.76, 0.5], "size": [320.0, 400.0], "opacity": 0.74, "rounding": 18.0 }
            }
        }"#;
        let parsed = GlassLayoutState::import_json(legacy).expect("legacy json must deserialize");
        assert!(!parsed.panels.contains_key(&PanelKind::Lyrics));
        assert!(!PanelKind::all().contains(&PanelKind::Lyrics));
        assert_eq!(parsed.panel(PanelKind::Player).dock, DockEdge::Bottom);
    }

    #[test]
    fn drop_edge_detection_snaps_all_four_edges_and_free_center() {
        let bounds = Rect::from_min_size(Pos2::new(0.0, 40.0), Vec2::new(1360.0, 800.0));
        assert_eq!(
            detect_drop_edge(Pos2::new(680.0, 55.0), bounds, true),
            DockEdge::Top
        );
        assert_eq!(
            detect_drop_edge(Pos2::new(680.0, 825.0), bounds, true),
            DockEdge::Bottom
        );
        assert_eq!(
            detect_drop_edge(Pos2::new(20.0, 440.0), bounds, true),
            DockEdge::Left
        );
        assert_eq!(
            detect_drop_edge(Pos2::new(1340.0, 440.0), bounds, true),
            DockEdge::Right
        );
        assert_eq!(
            detect_drop_edge(Pos2::new(680.0, 440.0), bounds, true),
            DockEdge::Free
        );
        assert_ne!(
            detect_drop_edge(Pos2::new(500.0, 440.0), bounds, false),
            DockEdge::Free
        );
    }

    #[test]
    fn player_capsule_resizes_on_bottom_and_free_edges() {
        let bounds = Rect::from_min_size(Pos2::new(0.0, 40.0), Vec2::new(1360.0, 800.0));
        let mut st = GlassLayoutState::default();
        st.resize_from_edge(
            PanelKind::Player,
            ResizeEdge::Top,
            Vec2::new(0.0, -14.0),
            bounds,
            true,
        );
        assert!((st.panel(PanelKind::Player).size[1] - 76.0).abs() < 0.01);

        st.resize_from_edge(
            PanelKind::Player,
            ResizeEdge::Right,
            Vec2::new(-100.0, 0.0),
            bounds,
            true,
        );
        assert!(st.panel(PanelKind::Player).custom_extent.is_some());

        st.panel_mut(PanelKind::Player).dock = DockEdge::Free;
        let before_w = st.panel(PanelKind::Player).size[0];
        st.resize_from_edge(
            PanelKind::Player,
            ResizeEdge::Right,
            Vec2::new(50.0, 0.0),
            bounds,
            false,
        );
        assert!((st.panel(PanelKind::Player).size[0] - (before_w + 50.0)).abs() < 0.5);
    }

    #[test]
    fn legacy_layout_without_linked_capsule_defaults_to_enabled_bottom() {
        let legacy = r#"{
            "background_mode": "AcrylicGlass",
            "edit_mode": false,
            "panels": {}
        }"#;
        let parsed = GlassLayoutState::import_json(legacy).expect("legacy json must deserialize");
        assert!(parsed.linked_capsule.enabled);
        assert_eq!(parsed.linked_capsule.side, LinkedCapsuleSide::Bottom);
        assert_eq!(parsed.linked_capsule.offset, [0.0, 0.0]);
    }

    #[test]
    fn resolve_player_host_enforces_mutual_exclusion_and_safe_mode() {
        let mut panel = GlassLayoutState::default().panel(PanelKind::Player);
        let mut linked = LinkedCapsuleConfig::default();

        // Default: linked capsule wins
        assert_eq!(
            resolve_player_host(&panel, &linked, false, false),
            PlayerHost::LinkedCapsule
        );
        // Safe mode or embedded viewports force inside main window
        assert_eq!(
            resolve_player_host(&panel, &linked, true, false),
            PlayerHost::InsideMain
        );
        assert_eq!(
            resolve_player_host(&panel, &linked, false, true),
            PlayerHost::InsideMain
        );
        // Free detached widget takes precedence over linked capsule
        panel.detached = true;
        assert_eq!(
            resolve_player_host(&panel, &linked, false, false),
            PlayerHost::DetachedWidget
        );
        // When both disabled, falls back inside main window
        panel.detached = false;
        linked.enabled = false;
        assert_eq!(
            resolve_player_host(&panel, &linked, false, false),
            PlayerHost::InsideMain
        );
    }

    #[test]
    fn detect_linked_capsule_side_handles_all_four_edges_outside_and_inside() {
        let parent = [300, 150, 1000, 700]; // x=300..1300, y=150..850
        assert_eq!(
            detect_linked_capsule_side([800.0, 900.0], parent),
            LinkedCapsuleSide::Bottom
        );
        assert_eq!(
            detect_linked_capsule_side([800.0, 90.0], parent),
            LinkedCapsuleSide::Top
        );
        assert_eq!(
            detect_linked_capsule_side([220.0, 500.0], parent),
            LinkedCapsuleSide::Left
        );
        assert_eq!(
            detect_linked_capsule_side([1380.0, 500.0], parent),
            LinkedCapsuleSide::Right
        );
        // Inside near edges also picks nearest edge cleanly
        assert_eq!(
            detect_linked_capsule_side([320.0, 500.0], parent),
            LinkedCapsuleSide::Left
        );
        assert_eq!(
            detect_linked_capsule_side([1280.0, 500.0], parent),
            LinkedCapsuleSide::Right
        );
        assert_eq!(
            detect_linked_capsule_side([800.0, 170.0], parent),
            LinkedCapsuleSide::Top
        );
        assert_eq!(
            detect_linked_capsule_side([800.0, 830.0], parent),
            LinkedCapsuleSide::Bottom
        );
    }
}
