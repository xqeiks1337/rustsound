use std::collections::HashMap;
use std::time::Instant;

/// Standard transition presets matching the Rustsound motion specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimKind {
    /// Main interface reveal after first frame is ready (280 ms).
    AppReveal,
    /// Page / route navigation crossfade & subtle slide (180 ms).
    PageSwitch,
    /// Settings view entrance (200 ms).
    SettingsOpen,
    /// Side drawers / DSP / Lyrics / Studio panels (220 ms).
    SidePanel,
    /// Context menus & popovers (120 ms).
    ContextMenu,
    /// Hover highlights on cards/buttons (100 ms).
    Hover,
    /// Album artwork crossfade (220 ms).
    CoverSwap,
    /// Entering Zen / Karaoke fullscreen (280 ms).
    ZenEnter,
    /// Exiting Zen / Karaoke fullscreen (240 ms).
    ZenExit,
    /// Mini-player toggle transition (200 ms).
    MiniPlayer,
}

impl AnimKind {
    #[inline]
    pub const fn duration_ms(self) -> u32 {
        match self {
            Self::AppReveal => 280,
            Self::PageSwitch => 180,
            Self::SettingsOpen => 200,
            Self::SidePanel => 220,
            Self::ContextMenu => 120,
            Self::Hover => 100,
            Self::CoverSwap => 220,
            Self::ZenEnter => 280,
            Self::ZenExit => 240,
            Self::MiniPlayer => 200,
        }
    }

    #[inline]
    pub fn duration_secs(self) -> f32 {
        self.duration_ms() as f32 / 1000.0
    }

    #[inline]
    pub fn curve(self) -> EasingCurve {
        match self {
            Self::AppReveal | Self::ZenEnter | Self::ZenExit | Self::SidePanel => {
                EasingCurve::EaseOutQuint
            }
            Self::PageSwitch | Self::SettingsOpen | Self::MiniPlayer | Self::CoverSwap => {
                EasingCurve::EaseOutCubic
            }
            Self::ContextMenu | Self::Hover => EasingCurve::EaseOutQuad,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EasingCurve {
    Linear,
    EaseOutQuad,
    EaseOutCubic,
    EaseInOutCubic,
    EaseOutQuint,
}

impl EasingCurve {
    #[inline]
    pub fn sample(self, t: f32) -> f32 {
        let x = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => x,
            Self::EaseOutQuad => 1.0 - (1.0 - x) * (1.0 - x),
            Self::EaseOutCubic => {
                let inv = 1.0 - x;
                1.0 - inv * inv * inv
            }
            Self::EaseInOutCubic => {
                if x < 0.5 {
                    4.0 * x * x * x
                } else {
                    1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
                }
            }
            Self::EaseOutQuint => {
                let inv = 1.0 - x;
                1.0 - inv * inv * inv * inv * inv
            }
        }
    }
}

/// Interruptible scalar transition driven by monotonic time with clamped frame delta.
/// Changing the target mid-flight seamlessly redirects from the current visual value.
#[derive(Debug, Clone)]
pub struct Transition {
    from: f32,
    current: f32,
    target: f32,
    elapsed_secs: f32,
    duration_secs: f32,
    curve: EasingCurve,
    active: bool,
}

impl Transition {
    pub fn settled(value: f32) -> Self {
        Self {
            from: value,
            current: value,
            target: value,
            elapsed_secs: 0.0,
            duration_secs: 0.0,
            curve: EasingCurve::EaseOutCubic,
            active: false,
        }
    }

    #[inline]
    pub fn value(&self) -> f32 {
        self.current
    }

    #[inline]
    pub fn target(&self) -> f32 {
        self.target
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Starts or smoothly redirects the transition toward `target`.
    /// When `enabled` is `false`, snaps immediately to `target`.
    pub fn set_target(&mut self, target: f32, kind: AnimKind, enabled: bool, speed: f32) {
        if !enabled {
            self.from = target;
            self.current = target;
            self.target = target;
            self.elapsed_secs = 0.0;
            self.duration_secs = 0.0;
            self.active = false;
            return;
        }
        if (self.target - target).abs() <= 1e-4 {
            return;
        }
        let dist = (target - self.current).abs();
        if dist <= 1e-4 {
            self.from = target;
            self.current = target;
            self.target = target;
            self.active = false;
            return;
        }
        let base_dur = (kind.duration_secs() / speed.clamp(0.25, 3.0)).max(0.03);
        // Scale duration proportionally when reversing mid-transition so it feels snappy.
        let scaled_dur = (base_dur * dist.clamp(0.35, 1.0)).max(0.04);
        self.from = self.current;
        self.target = target;
        self.elapsed_secs = 0.0;
        self.duration_secs = scaled_dur;
        self.curve = kind.curve();
        self.active = true;
    }

    /// Forces an explicit restart from `from` to `target` (e.g., page switch fade-in).
    pub fn restart(&mut self, from: f32, target: f32, kind: AnimKind, enabled: bool, speed: f32) {
        if !enabled {
            self.from = target;
            self.current = target;
            self.target = target;
            self.elapsed_secs = 0.0;
            self.duration_secs = 0.0;
            self.active = false;
            return;
        }
        self.from = from;
        self.current = from;
        self.target = target;
        self.elapsed_secs = 0.0;
        self.duration_secs = (kind.duration_secs() / speed.clamp(0.25, 3.0)).max(0.03);
        self.curve = kind.curve();
        self.active = (target - from).abs() > 1e-4;
    }

    /// Advances the transition by `dt_secs` (clamped internally to avoid hitch teleporting).
    pub fn tick(&mut self, dt_secs: f32) -> f32 {
        if !self.active {
            return self.current;
        }
        // Clamp per-frame delta to 40 ms so a single frame hitch doesn't skip the entire animation.
        let dt = dt_secs.clamp(0.0, 0.04);
        self.elapsed_secs += dt;
        if self.duration_secs <= 1e-4 || self.elapsed_secs >= self.duration_secs {
            self.current = self.target;
            self.from = self.target;
            self.active = false;
        } else {
            let t = self.curve.sample(self.elapsed_secs / self.duration_secs);
            self.current = self.from + (self.target - self.from) * t;
        }
        self.current
    }
}

/// Identifies a managed transition slot inside [`TransitionManager`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnimSlot {
    AppReveal,
    PageSwitch,
    SettingsPanel,
    DspDrawer,
    LyricsDrawer,
    StudioDrawer,
    ZenOverlay,
    MiniPlayer,
    CoverCrossfade,
    ContextMenu(u64),
    Hover(u64),
}

/// Central transition controller shared by egui and GPUI frontends.
/// Driven by monotonic `Instant`, supports pausing/disabling animations cleanly, and reports
/// `has_active()` to the frame scheduler so frames are requested immediately during motion.
#[derive(Debug)]
pub struct TransitionManager {
    pub enabled: bool,
    pub speed: f32,
    last_tick: Option<Instant>,
    last_dt_secs: f32,
    slots: HashMap<AnimSlot, Transition>,
}

impl Default for TransitionManager {
    fn default() -> Self {
        Self::new(true)
    }
}

impl TransitionManager {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            speed: 1.0,
            last_tick: None,
            last_dt_secs: 0.016,
            slots: HashMap::new(),
        }
    }

    /// Advances all active transitions using monotonic wall-clock time.
    /// Must be called once at the start of each frame.
    pub fn begin_frame(&mut self) -> f32 {
        let now = Instant::now();
        let raw_dt = self
            .last_tick
            .map(|prev| (now - prev).as_secs_f32())
            .unwrap_or(0.016);
        self.last_tick = Some(now);
        // Cap delta so resuming from idle/sleep never jumps an entire animation in 1 frame.
        let dt = raw_dt.clamp(0.0005, 0.04);
        self.last_dt_secs = dt;
        for tr in self.slots.values_mut() {
            if !self.enabled {
                let target = tr.target();
                tr.set_target(target, AnimKind::Hover, false, 1.0);
            } else {
                tr.tick(dt);
            }
        }
        // Keep hover/context-menu map bounded by pruning settled transient slots.
        if self.slots.len() > 256 {
            self.slots.retain(|slot, tr| {
                tr.is_active()
                    || !matches!(slot, AnimSlot::Hover(_) | AnimSlot::ContextMenu(_))
            });
        }
        dt
    }

    #[inline]
    pub fn dt_secs(&self) -> f32 {
        self.last_dt_secs
    }

    /// Drives a slot smoothly toward `target` (e.g., 0.0 or 1.0) and returns its current value.
    pub fn animate(&mut self, slot: AnimSlot, target: f32, kind: AnimKind) -> f32 {
        let enabled = self.enabled;
        let speed = self.speed;
        let entry = self
            .slots
            .entry(slot)
            .or_insert_with(|| Transition::settled(target));
        entry.set_target(target, kind, enabled, speed);
        entry.value()
    }

    /// Explicitly restarts a transition from `from` to `target` (e.g., on page navigation or app reveal).
    pub fn trigger(&mut self, slot: AnimSlot, from: f32, target: f32, kind: AnimKind) -> f32 {
        let enabled = self.enabled;
        let speed = self.speed;
        let entry = self
            .slots
            .entry(slot)
            .or_insert_with(|| Transition::settled(from));
        entry.restart(from, target, kind, enabled, speed);
        entry.value()
    }

    #[inline]
    pub fn value(&self, slot: AnimSlot, default: f32) -> f32 {
        self.slots.get(&slot).map(|t| t.value()).unwrap_or(default)
    }

    #[inline]
    pub fn is_slot_active(&self, slot: AnimSlot) -> bool {
        self.slots.get(&slot).is_some_and(Transition::is_active)
    }

    /// Returns `true` if any managed transition is still moving and needs immediate next frames.
    pub fn has_active(&self) -> bool {
        self.enabled && self.slots.values().any(Transition::is_active)
    }
}

/// Monitor-refresh-rate independent exponential smoothing for continuous signals (VU meter, accent).
#[inline]
pub fn exp_smooth(current: f32, target: f32, speed: f32, dt: f32) -> f32 {
    let t = 1.0 - (-speed * dt.clamp(0.0, 0.05)).exp();
    current + (target - current) * t
}

/// Smooth RGBA `[0..1]` color interpolation over time.
pub fn smooth_color(current: [f32; 4], target: [u8; 4], speed: f32, dt: f32) -> [f32; 4] {
    [
        exp_smooth(current[0], target[0] as f32 / 255.0, speed, dt),
        exp_smooth(current[1], target[1] as f32 / 255.0, speed, dt),
        exp_smooth(current[2], target[2] as f32 / 255.0, speed, dt),
        exp_smooth(current[3], target[3] as f32 / 255.0, speed, dt),
    ]
}

/// Frame scheduling decision computed cleanly from UI state, animations, focus, power & FPS cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePacing {
    /// Request the next frame immediately (0 ms delay; VSync / swapchain paces to display refresh).
    Immediate,
    /// Schedule the next frame after `ms` milliseconds.
    AfterMs(u64),
}

#[derive(Debug, Clone, Copy)]
pub struct FrameScheduleInput {
    pub monitor_hz: u32,
    pub fps_limit: Option<u32>,
    pub animations_active: bool,
    pub recent_interaction: bool,
    pub playing_audio: bool,
    pub visualizer_visible: bool,
    pub focused: bool,
    pub hidden_or_minimized: bool,
    pub widgets_active: bool,
    pub battery_or_game_mode: bool,
    pub ultra_lite: bool,
    pub lite: bool,
    pub has_pending_work: bool,
}

/// Computes optimal frame delay separating visual transitions from background polling.
pub fn compute_frame_pacing(input: FrameScheduleInput) -> FramePacing {
    if input.hidden_or_minimized {
        if input.widgets_active && input.playing_audio {
            return FramePacing::AfterMs(50);
        }
        return FramePacing::AfterMs(if input.playing_audio { 200 } else { 2000 });
    }

    if input.has_pending_work {
        return FramePacing::Immediate;
    }

    // Active animations or direct user interaction: respect FPS limit if set, otherwise immediate/VSync.
    let target_hz = match input.fps_limit {
        Some(cap) if cap > 0 => cap.clamp(15, 240),
        _ => {
            if input.battery_or_game_mode || input.ultra_lite {
                30
            } else if input.lite {
                60
            } else {
                input.monitor_hz.clamp(60, 240)
            }
        }
    };

    if input.animations_active || (input.focused && input.recent_interaction) {
        if input.fps_limit.is_none() && !input.battery_or_game_mode && !input.ultra_lite && !input.lite {
            return FramePacing::Immediate;
        }
        let frame_ms = (1000.0 / target_hz as f32).floor().max(4.0) as u64;
        return FramePacing::AfterMs(frame_ms);
    }

    if input.focused && input.visualizer_visible {
        // Passive audio visualizers run smoothly at <= 30 FPS without spinning 144-240 Hz monitors.
        let hz = target_hz.min(if input.ultra_lite { 20 } else { 30 });
        let ms = (1000.0 / hz as f32).round().max(16.0) as u64;
        return FramePacing::AfterMs(ms);
    }

    if input.playing_audio {
        if input.focused {
            // Smooth scrubber/time updates without spinning high-refresh swapchains.
            let hz = target_hz.min(if input.ultra_lite { 15 } else { 20 });
            let ms = (1000.0 / hz as f32).round().max(16.0) as u64;
            return FramePacing::AfterMs(ms);
        }
        return FramePacing::AfterMs(200);
    }

    // Idle & paused: input/async events wake the UI immediately (0 ms latency), so heartbeat can stay gentle.
    if input.focused {
        FramePacing::AfterMs(500)
    } else {
        FramePacing::AfterMs(1500)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interruptible_transition_continues_from_current_position() {
        let mut tr = Transition::settled(0.0);
        tr.set_target(1.0, AnimKind::ZenEnter, true, 1.0);
        assert!(tr.is_active());
        // Advance partway through ZenEnter (280 ms)
        for _ in 0..5 {
            tr.tick(0.02);
        }
        let mid = tr.value();
        assert!(mid > 0.2 && mid < 0.99, "expected mid-flight value, got {mid}");

        // Interrupt by reversing back to 0.0 -> must NOT jump to 1.0 first!
        tr.set_target(0.0, AnimKind::ZenExit, true, 1.0);
        assert!((tr.value() - mid).abs() < 1e-4);
        tr.tick(0.02);
        assert!(tr.value() < mid, "reversed transition must move smoothly toward 0.0");

        // Finish transition
        for _ in 0..30 {
            tr.tick(0.02);
        }
        assert!(!tr.is_active());
        assert!((tr.value() - 0.0).abs() < 1e-4);
    }

    #[test]
    fn disabled_animations_snap_immediately() {
        let mut mgr = TransitionManager::new(false);
        let v = mgr.trigger(AnimSlot::AppReveal, 0.0, 1.0, AnimKind::AppReveal);
        assert_eq!(v, 1.0);
        assert!(!mgr.has_active());
    }

    #[test]
    fn frame_pacing_requests_immediate_during_active_animation() {
        let p = compute_frame_pacing(FrameScheduleInput {
            monitor_hz: 144,
            fps_limit: None,
            animations_active: true,
            recent_interaction: false,
            playing_audio: false,
            visualizer_visible: false,
            focused: true,
            hidden_or_minimized: false,
            widgets_active: false,
            battery_or_game_mode: false,
            ultra_lite: false,
            lite: false,
            has_pending_work: false,
        });
        assert_eq!(p, FramePacing::Immediate);
    }

    #[test]
    fn frame_pacing_respects_user_fps_limit() {
        let p = compute_frame_pacing(FrameScheduleInput {
            monitor_hz: 144,
            fps_limit: Some(60),
            animations_active: true,
            recent_interaction: true,
            playing_audio: true,
            visualizer_visible: true,
            focused: true,
            hidden_or_minimized: false,
            widgets_active: false,
            battery_or_game_mode: false,
            ultra_lite: false,
            lite: false,
            has_pending_work: false,
        });
        assert_eq!(p, FramePacing::AfterMs(16));
    }

    #[test]
    fn passive_playback_and_idle_avoid_high_refresh_spin() {
        let base = FrameScheduleInput {
            monitor_hz: 165,
            fps_limit: None,
            animations_active: false,
            recent_interaction: false,
            playing_audio: true,
            visualizer_visible: true,
            focused: true,
            hidden_or_minimized: false,
            widgets_active: false,
            battery_or_game_mode: false,
            ultra_lite: false,
            lite: false,
            has_pending_work: false,
        };
        assert_eq!(compute_frame_pacing(base), FramePacing::AfterMs(33));
        assert_eq!(
            compute_frame_pacing(FrameScheduleInput { visualizer_visible: false, ..base }),
            FramePacing::AfterMs(50)
        );
        assert_eq!(
            compute_frame_pacing(FrameScheduleInput { focused: false, ..base }),
            FramePacing::AfterMs(200)
        );
        assert_eq!(
            compute_frame_pacing(FrameScheduleInput {
                playing_audio: false,
                visualizer_visible: false,
                ..base
            }),
            FramePacing::AfterMs(500)
        );
    }

    #[test]
    fn stress_100_zen_toggle_cycles_remain_bounded_and_finite() {
        let mut mgr = TransitionManager::new(true);
        let t0 = Instant::now();
        for cycle in 0..100 {
            let target = if cycle % 2 == 0 { 1.0 } else { 0.0 };
            let kind = if cycle % 2 == 0 {
                AnimKind::ZenEnter
            } else {
                AnimKind::ZenExit
            };
            let v = mgr.animate(AnimSlot::ZenOverlay, target, kind);
            assert!(v.is_finite() && (0.0..=1.0).contains(&v));
            // Simulate partial ticks (mid-flight interruption) on odd cycles, full settle on even
            let ticks = if cycle % 3 == 0 { 4 } else { 15 };
            for _ in 0..ticks {
                if let Some(tr) = mgr.slots.get_mut(&AnimSlot::ZenOverlay) {
                    let cur = tr.tick(0.016);
                    assert!(cur.is_finite() && (0.0..=1.0).contains(&cur));
                }
            }
        }
        // Final settle to 0.0
        mgr.animate(AnimSlot::ZenOverlay, 0.0, AnimKind::ZenExit);
        for _ in 0..30 {
            if let Some(tr) = mgr.slots.get_mut(&AnimSlot::ZenOverlay) {
                tr.tick(0.016);
            }
        }
        assert!(!mgr.is_slot_active(AnimSlot::ZenOverlay));
        assert!((mgr.value(AnimSlot::ZenOverlay, -1.0) - 0.0).abs() < 1e-4);
        assert!(mgr.slots.len() <= 2);
        println!(
            "[BENCH_ZEN_100] elapsed_us={} slots={}",
            t0.elapsed().as_micros(),
            mgr.slots.len()
        );
    }
}
