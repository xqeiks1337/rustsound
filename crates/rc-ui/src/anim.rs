use egui::Color32;

pub use rc_ui_core::anim::{
    AnimKind, AnimSlot, EasingCurve, FramePacing, FrameScheduleInput, Transition,
    TransitionManager, compute_frame_pacing, exp_smooth, smooth_color,
};

pub fn float_rgb_to_c32(c: [f32; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (c[0].clamp(0.0, 1.0) * 255.0) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0) as u8,
        (c[3].clamp(0.0, 1.0) * 255.0) as u8,
    )
}
