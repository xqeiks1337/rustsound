pub mod auth;
pub mod overlays;
pub mod pages;
pub mod settings;
pub mod shell;

use crate::theme::GpuiPalette;
use gpui::{AnyElement, ElementId, Image, Rgba, SharedString, div, img, prelude::*, px};
use std::sync::Arc;

pub fn format_time_secs(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m}:{s:02}")
}

pub fn format_time_ms(ms: u64) -> String {
    format_time_secs(ms as f64 / 1000.0)
}

pub fn format_compact_num(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

pub fn artwork_box(
    art: Option<Arc<Image>>,
    size_px: f32,
    rounding: f32,
    pal: &GpuiPalette,
) -> AnyElement {
    let base = div()
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
        .rounded(px(rounding))
        .overflow_hidden()
        .bg(pal.surface)
        .border_1()
        .border_color(pal.border);
    if let Some(image) = art {
        base.child(
            img(image)
                .w(px(size_px))
                .h(px(size_px))
                .rounded(px(rounding)),
        )
        .into_any_element()
    } else {
        base.flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(pal.text_secondary)
            .child("♪")
            .into_any_element()
    }
}

pub fn text_box_display(
    id: impl Into<ElementId>,
    value: &str,
    placeholder: &str,
    focused: bool,
    secret: bool,
    pal: &GpuiPalette,
) -> gpui::Stateful<gpui::Div> {
    let shown: SharedString = if value.is_empty() {
        placeholder.to_string().into()
    } else if secret {
        "•".repeat(value.chars().count().min(32)).into()
    } else {
        value.to_string().into()
    };
    let text_col = if value.is_empty() {
        pal.text_secondary
    } else {
        pal.text_primary
    };
    let border_col = if focused { pal.sc_orange } else { pal.border };
    div()
        .id(id)
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(pal.btn_rounding))
        .bg(pal.surface)
        .border_1()
        .border_color(border_col)
        .flex()
        .items_center()
        .overflow_hidden()
        .cursor_text()
        .text_sm()
        .text_color(text_col)
        .child(if focused {
            format!("{shown}|")
        } else {
            shown.to_string()
        })
}

pub fn action_pill(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    bg: Rgba,
    fg: Rgba,
    pal: &GpuiPalette,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(pal.btn_rounding))
        .bg(bg)
        .border_1()
        .border_color(pal.border)
        .text_xs()
        .text_color(fg)
        .cursor_pointer()
        .flex()
        .items_center()
        .justify_center()
        .child(label.into())
}

pub fn section_card(pal: &GpuiPalette) -> gpui::Div {
    div()
        .w_full()
        .p(px(16.0))
        .rounded(px(pal.card_rounding))
        .bg(pal.card)
        .border_1()
        .border_color(pal.border)
        .flex()
        .flex_col()
        .gap(px(10.0))
}
