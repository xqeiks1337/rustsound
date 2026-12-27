use crate::fonts::{font_bold, font_regular, txt_bold, txt_reg};
use crate::i18n::loc;
use crate::kit::{segmented_bar, toggle_row};
use crate::state::{AuthPhase, DataHub};
use crate::theme::{SC_BG_DARK, SC_SURFACE_DARK, SC_TEXT_SECONDARY_DARK};
use egui::{
    Align2, Color32, ColorImage, Context, CornerRadius, CursorIcon, Frame, Margin, Pos2, Rect,
    Response, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, TextureOptions, Ui, Vec2,
    ViewportCommand,
};
use rc_net::{DesyncStrategy, NetMode};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProviderBrand {
    Facebook,
    Google,
    Apple,
}

fn provider_icon_texture(ctx: &Context, brand: ProviderBrand) -> TextureHandle {
    let key = match brand {
        ProviderBrand::Facebook => "sc_auth_icon_fb_v1",
        ProviderBrand::Google => "sc_auth_icon_google_v1",
        ProviderBrand::Apple => "sc_auth_icon_apple_v1",
    };
    let id = egui::Id::unique(key);
    if let Some(tex) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return tex;
    }

    const SZ: usize = 64;
    const SS: usize = 4;
    let mut raw = vec![0u8; SZ * SZ * 4];

    for py in 0..SZ {
        for px in 0..SZ {
            let mut acc_r = 0.0f32;
            let mut acc_g = 0.0f32;
            let mut acc_b = 0.0f32;
            let mut acc_a = 0.0f32;
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = px as f32 + (sx as f32 + 0.5) / SS as f32;
                    let y = py as f32 + (sy as f32 + 0.5) / SS as f32;
                    let [r, g, b, a] = match brand {
                        ProviderBrand::Facebook => sample_facebook(x, y),
                        ProviderBrand::Google => sample_google(x, y),
                        ProviderBrand::Apple => sample_apple(x, y),
                    };
                    acc_r += r * a;
                    acc_g += g * a;
                    acc_b += b * a;
                    acc_a += a;
                }
            }
            let n = (SS * SS) as f32;
            let a = (acc_a / n).clamp(0.0, 1.0);
            let idx = (py * SZ + px) * 4;
            if a > 0.001 {
                raw[idx] = ((acc_r / acc_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                raw[idx + 1] = ((acc_g / acc_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                raw[idx + 2] = ((acc_b / acc_a).clamp(0.0, 1.0) * 255.0).round() as u8;
                raw[idx + 3] = (a * 255.0).round() as u8;
            }
        }
    }

    let img = ColorImage::from_rgba_unmultiplied([SZ, SZ], &raw);
    let tex = ctx.load_texture(key, img, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    tex
}

fn sample_facebook(x: f32, y: f32) -> [f32; 4] {
    let dx = x - 32.0;
    let dy = y - 32.0;
    if dx * dx + dy * dy > 30.0 * 30.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    // Lowercase 'f' inside #1877F2 circle
    let stem = (28.8..=36.0).contains(&x) && y >= 22.0;
    let bar_right = 43.8 - (y - 31.2).max(0.0) * 0.22;
    let crossbar = (22.4..=bar_right).contains(&x) && (31.2..=38.0).contains(&y);
    let arc_dx = x - 40.6;
    let arc_dy = y - 22.0;
    let arc_r2 = arc_dx * arc_dx + arc_dy * arc_dy;
    let top_curve = y <= 22.2
        && x <= 44.5
        && (4.6 * 4.6..=11.8 * 11.8).contains(&arc_r2);
    let top_flat = (40.2..=44.5).contains(&x) && (10.2..=17.4).contains(&y);
    if stem || crossbar || top_curve || top_flat {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        [24.0 / 255.0, 119.0 / 255.0, 242.0 / 255.0, 1.0]
    }
}

fn sample_google(x: f32, y: f32) -> [f32; 4] {
    let dx = x - 32.0;
    let dy = y - 32.0;
    let r = (dx * dx + dy * dy).sqrt();
    if r > 27.6 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    // Horizontal blue bar of G
    if dx >= 0.0 && (-5.1..=5.4).contains(&dy) {
        return [66.0 / 255.0, 133.0 / 255.0, 244.0 / 255.0, 1.0];
    }
    if r < 16.0 {
        return [0.0, 0.0, 0.0, 0.0];
    }
    let deg = dy.atan2(dx).to_degrees();
    // Upper-right opening of 'G'
    if (-44.0..0.0).contains(&deg) {
        return [0.0, 0.0, 0.0, 0.0];
    }
    if (-145.0..-44.0).contains(&deg) {
        // Red
        [234.0 / 255.0, 67.0 / 255.0, 53.0 / 255.0, 1.0]
    } else if !(-145.0..=145.0).contains(&deg) {
        // Yellow
        [251.0 / 255.0, 188.0 / 255.0, 5.0 / 255.0, 1.0]
    } else if (40.0..=145.0).contains(&deg) {
        // Green
        [52.0 / 255.0, 168.0 / 255.0, 83.0 / 255.0, 1.0]
    } else {
        // Blue
        [66.0 / 255.0, 133.0 / 255.0, 244.0 / 255.0, 1.0]
    }
}

fn sample_apple(x: f32, y: f32) -> [f32; 4] {
    // Normalized coords: u in [-1,1], v in [-1,1]
    let u = (x - 32.0) / 23.0;
    let v = (y - 36.0) / 23.0;

    // Top leaf (intersection of two circles tilted up-right)
    let c1 = (u - 0.02).powi(2) + (v + 0.90).powi(2) <= 0.44 * 0.44;
    let c2 = (u - 0.38).powi(2) + (v + 1.24).powi(2) <= 0.44 * 0.44;
    if c1 && c2 && v < -0.58 {
        return [1.0, 1.0, 1.0, 1.0];
    }

    // Smooth dual-lobe apple body
    let d_left = (((u + 0.30) / 0.56).powi(2) + ((v - 0.02) / 0.78).powi(2)).sqrt() - 1.0;
    let d_right = (((u - 0.30) / 0.56).powi(2) + ((v - 0.02) / 0.78).powi(2)).sqrt() - 1.0;
    let k = 0.28f32;
    let h = (0.5 + 0.5 * (d_right - d_left) / k).clamp(0.0, 1.0);
    let mut body = d_right * (1.0 - h) + d_left * h - k * h * (1.0 - h);

    // Subtle top cleft and bottom dimple + natural taper toward bottom
    let taper = 0.14 * v.max(0.0);
    let bottom_dimple = (-((u / 0.26).powi(2))).exp() * 0.14 * ((v - 0.45).max(0.0) / 0.55);
    let top_cleft = (-((u / 0.24).powi(2))).exp() * 0.15 * ((-v - 0.35).max(0.0) / 0.55);
    body += taper + bottom_dimple + top_cleft;

    // Right-side bite cutout
    let bite = (u - 0.92).powi(2) + (v + 0.08).powi(2) < 0.46 * 0.46;
    if body <= 0.0 && !bite {
        [1.0, 1.0, 1.0, 1.0]
    } else {
        [0.0, 0.0, 0.0, 0.0]
    }
}

fn social_provider_pill(
    ui: &mut Ui,
    id_salt: &str,
    brand: ProviderBrand,
    label: &str,
    width: f32,
) -> Response {
    let size = Vec2::new(width, 46.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if resp.is_pointer_button_down_on() {
        Color32::from_rgb(38, 38, 42)
    } else if resp.hovered() {
        Color32::from_rgb(28, 28, 32)
    } else {
        Color32::from_rgb(17, 17, 17)
    };
    let stroke_col = if resp.hovered() {
        Color32::from_rgb(104, 104, 110)
    } else {
        Color32::from_rgb(66, 66, 68)
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(23), fill);
    p.rect_stroke(
        rect,
        CornerRadius::same(23),
        Stroke::new(1.0, stroke_col),
        StrokeKind::Inside,
    );

    let font = font_bold(14.5);
    let galley = p.layout_no_wrap(label.to_string(), font, Color32::WHITE);
    let icon_sz = 20.0;
    let gap = 10.0;
    let total_w = icon_sz + gap + galley.size().x;
    let start_x = rect.center().x - total_w * 0.5;
    let icon_rect = Rect::from_min_size(
        Pos2::new(start_x, rect.center().y - icon_sz * 0.5),
        Vec2::splat(icon_sz),
    );
    let tex = provider_icon_texture(ui.ctx(), brand);
    p.image(
        tex.id(),
        icon_rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
    p.galley(
        Pos2::new(
            start_x + icon_sz + gap,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        Color32::WHITE,
    );
    let _ = id_salt;
    resp
}

fn continue_pill_button(ui: &mut Ui, label: &str, width: f32, active: bool) -> Response {
    let size = Vec2::new(width, 46.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let fill = if resp.is_pointer_button_down_on() {
        Color32::from_rgb(205, 205, 210)
    } else if resp.hovered() {
        Color32::from_rgb(225, 225, 230)
    } else if active {
        Color32::from_rgb(212, 212, 216)
    } else {
        Color32::from_rgb(152, 152, 154)
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(23), fill);
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font_bold(15.5),
        Color32::from_rgb(17, 17, 17),
    );
    resp
}

fn subtle_action_pill(
    ui: &mut Ui,
    label: &str,
    size: Vec2,
    fill: Color32,
    hover: Color32,
    fg: Color32,
    border: Color32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    let bg = if resp.hovered() { hover } else { fill };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(10), bg);
    p.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    p.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font_bold(12.5),
        fg,
    );
    resp
}

/// Экран входа 1-в-1 к официальному окну SoundCloud + автоподхват с браузера, вход по куки и настройка обхода.
pub fn render_mandatory_auth_screen(ui: &mut Ui, hub: &mut DataHub) {
    let avail = ui.available_size();
    let card_inner_w = (avail.x - 84.0).clamp(280.0, 386.0);
    let muted = Color32::from_rgb(164, 166, 174);
    let link_blue = Color32::from_rgb(86, 158, 255);
    let waiting = matches!(hub.auth, AuthPhase::SigningIn | AuthPhase::CheckingSaved);

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                let top_pad = ((avail.y - 620.0) * 0.42).max(16.0);
                ui.add_space(top_pad);

                let frame_resp = Frame::new()
                    .fill(Color32::from_rgb(17, 17, 17))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(38, 38, 42)))
                    .corner_radius(CornerRadius::same(16))
                    .inner_margin(Margin {
                        left: 32,
                        right: 32,
                        top: 28,
                        bottom: 24,
                    })
                    .show(ui, |ui| {
                        ui.set_width(card_inner_w);
                        ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;

                            // Title (reserve space on right for the circular X close button)
                            ui.allocate_ui(Vec2::new((card_inner_w - 30.0).max(180.0), 32.0), |ui| {
                                ui.label(txt_bold(
                                    "Create an account or sign in",
                                    23.5,
                                    Color32::WHITE,
                                ));
                            });

                            ui.add_space(22.0);

                            if waiting {
                                render_waiting_body(ui, hub, card_inner_w, muted);
                                if hub.show_login_net_panel {
                                    ui.add_space(12.0);
                                    render_compact_net_drawer(ui, hub);
                                }
                                return;
                            }

                            // 3 official provider pill buttons open the real chosen/default browser
                            let launch_browser_flow = |hub: &mut DataHub| {
                                if rc_core::sc_auth::has_supported_login_browser() {
                                    hub.start_browser_auto_login(None);
                                } else {
                                    hub.show_cookie_input = true;
                                    hub.auth = AuthPhase::Required {
                                        error: Some(
                                            loc(
                                                "Automatic capture requires Chrome, Edge, Brave, Yandex, Firefox, or Zen. Install one of them or paste your oauth_token below.",
                                                "Для автоматического подхвата входа нужен Chrome, Edge, Brave, Яндекс Браузер, Firefox или Zen. Установи любой из них или вставь oauth_token ниже.",
                                            )
                                            .to_string(),
                                        ),
                                    };
                                }
                            };

                            if social_provider_pill(
                                ui,
                                "sc_fb",
                                ProviderBrand::Facebook,
                                "Continue with Facebook",
                                card_inner_w,
                            )
                            .clicked()
                            {
                                launch_browser_flow(hub);
                            }
                            ui.add_space(11.0);

                            if social_provider_pill(
                                ui,
                                "sc_google",
                                ProviderBrand::Google,
                                "Continue with Google",
                                card_inner_w,
                            )
                            .clicked()
                            {
                                launch_browser_flow(hub);
                            }
                            ui.add_space(11.0);

                            if social_provider_pill(
                                ui,
                                "sc_apple",
                                ProviderBrand::Apple,
                                "Continue with Apple",
                                card_inner_w,
                            )
                            .clicked()
                            {
                                launch_browser_flow(hub);
                            }

                            // "——— Or ———" divider
                            ui.add_space(18.0);
                            let (div_rect, _) = ui.allocate_exact_size(
                                Vec2::new(card_inner_w, 18.0),
                                Sense::hover(),
                            );
                            let p = ui.painter();
                            let cy = div_rect.center().y;
                            let cx = div_rect.center().x;
                            let line_stroke = Stroke::new(1.0, Color32::from_rgb(54, 54, 58));
                            p.line_segment(
                                [Pos2::new(div_rect.left() + 6.0, cy), Pos2::new(cx - 22.0, cy)],
                                line_stroke,
                            );
                            p.line_segment(
                                [Pos2::new(cx + 22.0, cy), Pos2::new(div_rect.right() - 6.0, cy)],
                                line_stroke,
                            );
                            p.text(
                                Pos2::new(cx, cy),
                                Align2::CENTER_CENTER,
                                "Or",
                                font_regular(13.5),
                                Color32::from_rgb(154, 154, 160),
                            );
                            ui.add_space(16.0);

                            // Email / profile URL input box (#303030)
                            let mut submit_main = false;
                            Frame::new()
                                .fill(Color32::from_rgb(48, 48, 50))
                                .corner_radius(CornerRadius::same(4))
                                .inner_margin(Margin::symmetric(14, 12))
                                .show(ui, |ui| {
                                    ui.set_width(card_inner_w - 28.0);
                                    let resp = ui.add(
                                        TextEdit::singleline(&mut hub.auth_email_input)
                                            .frame(Frame::NONE)
                                            .desired_width(card_inner_w - 28.0)
                                            .font(font_regular(13.5))
                                            .text_color(Color32::WHITE)
                                            .hint_text(
                                                egui::RichText::new(
                                                    loc("Email, username or profile URL", "Почта, имя пользователя или ссылка на профиль"),
                                                )
                                                .color(Color32::from_rgb(138, 138, 144)),
                                            ),
                                    );
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        submit_main = true;
                                    }
                                });

                            ui.add_space(14.0);

                            // Gray "Continue" pill button
                            let has_input = !hub.auth_email_input.trim().is_empty();
                            if continue_pill_button(ui, "Continue", card_inner_w, has_input)
                                .clicked()
                                || submit_main
                            {
                                hub.submit_email_or_cookie();
                            }

                            ui.add_space(18.0);

                            // Legal notice matching SoundCloud screenshot
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::new(3.0, 2.0);
                                ui.label(txt_reg(
                                    "By clicking on any of the “Continue” buttons above, you agree to SoundCloud’s",
                                    12.5,
                                    muted,
                                ));
                                let tos = ui.add(
                                    egui::Label::new(txt_reg("Terms of Use", 12.5, link_blue))
                                        .sense(Sense::click()),
                                );
                                if tos.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                }
                                if tos.clicked() {
                                    let _ = rc_core::sc_auth::open_in_default_browser(
                                        "https://soundcloud.com/terms-of-use",
                                    );
                                }
                                ui.label(txt_reg("and acknowledge our", 12.5, muted));
                                let priv_r = ui.add(
                                    egui::Label::new(txt_reg("Privacy Policy.", 12.5, link_blue))
                                        .sense(Sense::click()),
                                );
                                if priv_r.hovered() {
                                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                                }
                                if priv_r.clicked() {
                                    let _ = rc_core::sc_auth::open_in_default_browser(
                                        "https://soundcloud.com/pages/privacy",
                                    );
                                }
                            });

                            ui.add_space(14.0);

                            let help_r = ui.add(
                                egui::Label::new(txt_bold(
                                    loc("No VPN / site blocked? Need help?", "Без VPN не грузит? Как войти и зарегаться?"),
                                    13.0,
                                    link_blue,
                                ))
                                .sense(Sense::click()),
                            );
                            if help_r.hovered() {
                                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                            }
                            if help_r.clicked() {
                                hub.show_auth_diagnostics = !hub.show_auth_diagnostics;
                            }
                            if hub.show_auth_diagnostics {
                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(Color32::from_rgb(24, 24, 28))
                                    .stroke(Stroke::new(1.0, Color32::from_rgb(48, 48, 54)))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.set_width(card_inner_w - 24.0);
                                        ui.spacing_mut().item_spacing.y = 6.0;
                                        ui.label(txt_reg(
                                            loc(
                                                "1) Click «Fix connection» to auto-probe DoH + CloudFront + TLS desync.\n2) Click «Create account (via bypass)» to register inside the proxied browser window.\n3) If Google sign-in gets stuck after redirecting, paste oauth_token via «Sign in with cookie» or toggle Google/Apple routing in Bypass / Proxy.",
                                                "1) Нажми «Починить соединение» — подберём рабочий DoH + CloudFront + TLS-обход.\n2) Нажми «Создать аккаунт (через обход)» — регистрация откроется в браузере через встроенный мост.\n3) Если вход через Google завис после редиректа, вставь oauth_token по кнопке «Войти по куки» либо включи маршрутизацию Google/Apple в «Настройка обхода».",
                                            ),
                                            11.5,
                                            muted,
                                        ));
                                        ui.horizontal_wrapped(|ui| {
                                            if subtle_action_pill(
                                                ui,
                                                loc("Fix connection", "Починить соединение"),
                                                Vec2::new(160.0, 30.0),
                                                Color32::from_rgb(44, 44, 52),
                                                Color32::from_rgb(58, 58, 68),
                                                Color32::WHITE,
                                                Color32::from_rgb(72, 72, 82),
                                            )
                                            .clicked()
                                            {
                                                hub.refresh_routes_bg();
                                                hub.run_diagnostics();
                                            }
                                            if subtle_action_pill(
                                                ui,
                                                loc("Create account (bypass)", "Создать аккаунт (обход)"),
                                                Vec2::new(172.0, 30.0),
                                                Color32::from_rgb(218, 232, 255),
                                                Color32::WHITE,
                                                Color32::from_rgb(16, 20, 30),
                                                Color32::TRANSPARENT,
                                            )
                                            .clicked()
                                            {
                                                launch_browser_flow(hub);
                                            }
                                        });
                                    });
                            }

                            // Inline error banner if last login/pickup failed
                            if let AuthPhase::Required { error: Some(ref error) } = hub.auth {
                                ui.add_space(12.0);
                                Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(240, 82, 92, 24))
                                    .stroke(Stroke::new(
                                        1.0,
                                        Color32::from_rgba_unmultiplied(245, 110, 120, 90),
                                    ))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(card_inner_w - 20.0);
                                        ui.label(txt_reg(
                                            error,
                                            12.0,
                                            Color32::from_rgb(252, 165, 168),
                                        ));
                                    });
                            }

                            // Subtle separator for Rustsound power controls: Auto-pickup, Cookie login, Bypass settings
                            ui.add_space(16.0);
                            let (sep_r, _) = ui.allocate_exact_size(
                                Vec2::new(card_inner_w, 1.0),
                                Sense::hover(),
                            );
                            ui.painter().line_segment(
                                [sep_r.left_center(), sep_r.right_center()],
                                Stroke::new(1.0, Color32::from_rgb(38, 38, 42)),
                            );
                            ui.add_space(12.0);

                            // Optional browser selector when multiple Chromium/Gecko browsers are installed
                            if hub.available_login_browsers.len() > 1 {
                                let current_label = hub
                                    .available_login_browsers
                                    .iter()
                                    .find(|b| hub.selected_login_browser.as_deref() == Some(b.id.as_str()))
                                    .or_else(|| hub.available_login_browsers.first())
                                    .map(|b| {
                                        if b.is_default {
                                            format!("{} ({})", b.display_name, loc("default", "по умолчанию"))
                                        } else {
                                            b.display_name.clone()
                                        }
                                    })
                                    .unwrap_or_else(|| loc("Default browser", "Браузер по умолчанию").to_string());
                                let mut picked: Option<Option<String>> = None;
                                ui.horizontal(|ui| {
                                    ui.label(txt_reg(
                                        loc("Login browser:", "Браузер входа:"),
                                        11.5,
                                        muted,
                                    ));
                                    egui::ComboBox::from_id_salt("sc_login_browser_picker")
                                        .width((card_inner_w - 110.0).max(150.0))
                                        .selected_text(current_label)
                                        .show_ui(ui, |ui| {
                                            for b in &hub.available_login_browsers {
                                                let lbl = if b.is_default {
                                                    format!(
                                                        "{} ({})",
                                                        b.display_name,
                                                        loc("default", "по умолчанию")
                                                    )
                                                } else {
                                                    b.display_name.clone()
                                                };
                                                let selected = hub.selected_login_browser.as_deref()
                                                    == Some(b.id.as_str())
                                                    || (hub.selected_login_browser.is_none()
                                                        && b.is_default);
                                                if ui.selectable_label(selected, lbl).clicked() {
                                                    picked = Some(Some(b.id.clone()));
                                                }
                                            }
                                        });
                                });
                                if let Some(choice) = picked {
                                    hub.select_login_browser(choice);
                                }
                                ui.add_space(10.0);
                            }

                            // Cookie login + Bypass / Proxy toggle row
                            let half_w = (card_inner_w - 8.0) * 0.5;
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if subtle_action_pill(
                                    ui,
                                    loc("Sign in with cookie", "Войти по куки"),
                                    Vec2::new(half_w, 34.0),
                                    if hub.show_cookie_input {
                                        Color32::from_rgb(38, 38, 44)
                                    } else {
                                        Color32::from_rgb(24, 24, 28)
                                    },
                                    Color32::from_rgb(38, 38, 44),
                                    Color32::from_rgb(225, 227, 234),
                                    Color32::from_rgb(56, 56, 62),
                                )
                                .clicked()
                                {
                                    hub.show_cookie_input = !hub.show_cookie_input;
                                }

                                if subtle_action_pill(
                                    ui,
                                    loc("Bypass / Proxy", "Настройка обхода"),
                                    Vec2::new(half_w, 34.0),
                                    if hub.show_login_net_panel {
                                        Color32::from_rgb(38, 38, 44)
                                    } else {
                                        Color32::from_rgb(24, 24, 28)
                                    },
                                    Color32::from_rgb(38, 38, 44),
                                    Color32::from_rgb(225, 227, 234),
                                    Color32::from_rgb(56, 56, 62),
                                )
                                .clicked()
                                {
                                    hub.show_login_net_panel = !hub.show_login_net_panel;
                                }
                            });

                            // Expandable Cookie / oauth_token login panel
                            if hub.show_cookie_input {
                                ui.add_space(10.0);
                                Frame::new()
                                    .fill(Color32::from_rgb(24, 24, 28))
                                    .stroke(Stroke::new(1.0, Color32::from_rgb(48, 48, 54)))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(12))
                                    .show(ui, |ui| {
                                        ui.set_width(card_inner_w - 24.0);
                                        ui.spacing_mut().item_spacing.y = 8.0;
                                        ui.label(txt_reg(
                                            loc(
                                                "Paste SoundCloud oauth_token or Cookie string:",
                                                "Вставь cookie oauth_token или строку Cookie от SoundCloud:",
                                            ),
                                            11.5,
                                            muted,
                                        ));
                                        let mut enter = false;
                                        Frame::new()
                                            .fill(Color32::from_rgb(42, 42, 46))
                                            .corner_radius(CornerRadius::same(6))
                                            .inner_margin(Margin::symmetric(10, 8))
                                            .show(ui, |ui| {
                                                let resp = ui.add(
                                                    TextEdit::singleline(&mut hub.token_input)
                                                        .password(true)
                                                        .frame(Frame::NONE)
                                                        .desired_width(card_inner_w - 44.0)
                                                        .hint_text("oauth_token=..."),
                                                );
                                                if resp.lost_focus()
                                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                                {
                                                    enter = true;
                                                }
                                            });
                                        let has_token = !hub.token_input.trim().is_empty();
                                        let clicked = ui
                                            .add_enabled_ui(has_token, |ui| {
                                                subtle_action_pill(
                                                    ui,
                                                    loc("Connect with cookie", "Войти по куки"),
                                                    Vec2::new(card_inner_w - 24.0, 34.0),
                                                    Color32::from_rgb(218, 232, 255),
                                                    Color32::WHITE,
                                                    Color32::from_rgb(16, 20, 30),
                                                    Color32::TRANSPARENT,
                                                )
                                                .clicked()
                                            })
                                            .inner;
                                        if has_token && (clicked || enter) {
                                            hub.submit_manual_token();
                                        }
                                    });
                            }

                            // Expandable Bypass / Proxy settings drawer
                            if hub.show_login_net_panel {
                                ui.add_space(10.0);
                                render_compact_net_drawer(ui, hub);
                            }

                            if subtle_action_pill(
            ui,
            loc("Paste cookie", "Войти по куки"),
            Vec2::new(112.0, 34.0),
            Color32::from_rgb(24, 24, 28),
            Color32::from_rgb(38, 38, 44),
            muted,
            Color32::from_rgb(56, 56, 62),
        )
        .clicked()
        {
            hub.cancel_signin();
            hub.show_cookie_input = true;
        }
        if hub.api.has_token() {
                                ui.add_space(8.0);
                                if subtle_action_pill(
                                    ui,
                                    loc("Retry saved session", "Проверить сохранённую сессию"),
                                    Vec2::new(card_inner_w, 32.0),
                                    Color32::from_rgb(24, 24, 28),
                                    Color32::from_rgb(38, 38, 44),
                                    muted,
                                    Color32::from_rgb(48, 48, 54),
                                )
                                .clicked()
                                {
                                    hub.retry_session_check_now();
                                }
                            }
                        });
                    });

                // Top-right circular X close button overlaid cleanly inside the card corner (1-to-1 with photo)
                let card_rect = frame_resp.response.rect;
                let close_center = Pos2::new(card_rect.right() - 26.0, card_rect.top() + 26.0);
                let close_rect = Rect::from_center_size(close_center, Vec2::splat(30.0));
                let close_resp =
                    ui.interact(close_rect, ui.make_persistent_id("sc_auth_close_x"), Sense::click());
                if close_resp.hovered() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                let cp = ui.painter();
                cp.circle_filled(
                    close_center,
                    15.0,
                    if close_resp.hovered() {
                        Color32::from_rgb(62, 62, 66)
                    } else {
                        Color32::from_rgb(42, 42, 46)
                    },
                );
                let arm = 5.5;
                let x_stroke = Stroke::new(1.8, Color32::WHITE);
                cp.line_segment(
                    [
                        Pos2::new(close_center.x - arm, close_center.y - arm),
                        Pos2::new(close_center.x + arm, close_center.y + arm),
                    ],
                    x_stroke,
                );
                cp.line_segment(
                    [
                        Pos2::new(close_center.x + arm, close_center.y - arm),
                        Pos2::new(close_center.x - arm, close_center.y + arm),
                    ],
                    x_stroke,
                );
                if close_resp.clicked() {
                    if waiting && matches!(hub.auth, AuthPhase::SigningIn) {
                        hub.cancel_signin();
                    } else {
                        ui.ctx().send_viewport_cmd(ViewportCommand::Close);
                    }
                }

                ui.add_space(20.0);
            });
        });
}

fn render_waiting_body(ui: &mut Ui, hub: &mut DataHub, card_inner_w: f32, muted: Color32) {
    let mut retry_reason: Option<String> = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        ui.spinner();
        let message: String = if matches!(hub.auth, AuthPhase::CheckingSaved) {
            loc("Checking saved session…", "Проверяем сохранённую сессию…").to_string()
        } else if let Some(ref stage) = hub.browser_login_stage {
            match stage {
                rc_core::LoginStage::ScanningBrowsers => loc(
                    "Scanning Firefox profiles for SoundCloud account…",
                    "Ищем аккаунт SoundCloud в Firefox / Zen…",
                )
                .to_string(),
                rc_core::LoginStage::ImportingFromBrowser(browser) => format!(
                    "{} ({browser})…",
                    loc(
                        "Connecting account from browser",
                        "Подхватываем аккаунт из браузера",
                    )
                ),
                rc_core::LoginStage::LaunchingBrowser(browser) => format!(
                    "{} ({browser})…",
                    loc(
                        "Opening browser with built-in bypass",
                        "Открываем браузер со встроенным обходом",
                    )
                ),
                rc_core::LoginStage::WaitingForSignIn(browser) => format!(
                    "{} ({browser}). {}",
                    loc(
                        "Sign in in the browser window Rustsound opened",
                        "Войди в окне браузера, которое открыл Rustsound",
                    ),
                    loc(
                        "Account and likes cookies are picked up automatically.",
                        "Аккаунт и cookies для лайков подхватятся сами.",
                    )
                ),
                rc_core::LoginStage::SavingSession => loc(
                    "Saving captured session securely…",
                    "Сохраняем полученную сессию в защищённое хранилище…",
                )
                .to_string(),
                rc_core::LoginStage::VerifyingSession => loc(
                    "Confirming SoundCloud session (/me)…",
                    "Подтверждаем сессию SoundCloud (/me)…",
                )
                .to_string(),
                rc_core::LoginStage::VerificationRetrying {
                    reason,
                    retry_in_secs,
                } => {
                    retry_reason = Some(reason.clone());
                    format!(
                        "{} ({retry_in_secs}s)…",
                        loc(
                            "Session captured, retrying /me verification in",
                            "Сессия получена, повтор проверки /me через",
                        )
                    )
                }
            }
        } else if hub.browser_signin_opened && matches!(hub.auth, AuthPhase::SigningIn) {
            loc(
                "Finish signing in in your browser.",
                "Заверши вход в браузере.",
            )
            .to_string()
        } else {
            loc(
                "Verifying session (/me)…",
                "Проверяем сессию SoundCloud (/me)…",
            )
            .to_string()
        };
        ui.label(txt_reg(message, 13.5, Color32::from_rgb(225, 227, 234)));
    });

    if let Some(reason) = retry_reason {
        ui.add_space(8.0);
        ui.label(txt_reg(reason, 11.5, Color32::from_rgb(245, 180, 65)));
    }

    ui.add_space(16.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
        if matches!(hub.auth, AuthPhase::SigningIn)
            && subtle_action_pill(
                ui,
                loc("Cancel", "Отмена"),
                Vec2::new(100.0, 34.0),
                Color32::from_rgb(36, 36, 42),
                Color32::from_rgb(52, 52, 60),
                Color32::WHITE,
                Color32::from_rgb(66, 66, 72),
            )
            .clicked()
        {
            hub.cancel_signin();
        }
        if subtle_action_pill(
            ui,
            loc("Bypass / Proxy", "Настройка обхода"),
            Vec2::new((card_inner_w - 116.0).clamp(110.0, 160.0), 34.0),
            Color32::from_rgb(24, 24, 28),
            Color32::from_rgb(38, 38, 44),
            muted,
            Color32::from_rgb(56, 56, 62),
        )
        .clicked()
        {
            hub.show_login_net_panel = !hub.show_login_net_panel;
        }
        if subtle_action_pill(
            ui,
            loc("Paste cookie", "Войти по куки"),
            Vec2::new(112.0, 34.0),
            Color32::from_rgb(24, 24, 28),
            Color32::from_rgb(38, 38, 44),
            muted,
            Color32::from_rgb(56, 56, 62),
        )
        .clicked()
        {
            hub.cancel_signin();
            hub.show_cookie_input = true;
        }
        if hub.api.has_token()
            && subtle_action_pill(
                ui,
                loc("Retry check", "Повторить"),
                Vec2::new(104.0, 34.0),
                Color32::from_rgb(24, 24, 28),
                Color32::from_rgb(38, 38, 44),
                muted,
                Color32::from_rgb(56, 56, 62),
            )
            .clicked()
        {
            hub.retry_session_check_now();
        }
    });
}

fn render_compact_net_drawer(ui: &mut Ui, hub: &mut DataHub) {
    let saved_cfg = hub.api.net().config();
    hub.net_draft.ensure_initialized(&saved_cfg);
    let mut should_apply = false;
    let mut should_test = false;

    Frame::new()
        .fill(Color32::from_rgb(24, 24, 28))
        .stroke(Stroke::new(1.0, Color32::from_rgb(48, 48, 54)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            if hub.net_config_saving {
                ui.disable();
            }
            ui.label(txt_reg(
                loc(
                    "Bypass and proxy settings apply to both the app and browser sign-in.",
                    "Настройки обхода и прокси применяются и к клиенту, и к окну входа браузера.",
                ),
                11.5,
                Color32::from_rgb(174, 178, 191),
            ));
            ui.add_space(6.0);
            let mut mode_pick = hub.net_draft.mode;
            if segmented_bar(
                ui,
                &mut mode_pick,
                &[
                    (NetMode::AutoAntiBlock, loc("Auto bypass", "Авто обход")),
                    (NetMode::UpstreamProxy, loc("Proxy", "Прокси")),
                    (NetMode::Direct, loc("Direct", "Прямой")),
                ],
                SC_BG_DARK,
                SC_SURFACE_DARK,
                SC_TEXT_SECONDARY_DARK,
                Color32::WHITE,
                7.0,
            ) && hub.net_draft.set_mode(mode_pick, &saved_cfg)
            {
                should_apply = true;
            }
            ui.add_space(8.0);
            if hub.net_draft.mode == NetMode::AutoAntiBlock {
                if toggle_row(
                    ui,
                    "auth_doh",
                    "DNS-over-HTTPS",
                    &mut hub.net_draft.use_doh,
                    Color32::WHITE,
                    Color32::WHITE,
                ) {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
                let mut sni = hub.net_draft.desync != DesyncStrategy::Disabled;
                if toggle_row(
                    ui,
                    "auth_sni",
                    "TLS SNI Desync",
                    &mut sni,
                    Color32::WHITE,
                    Color32::WHITE,
                ) {
                    hub.net_draft.desync = if sni {
                        DesyncStrategy::Auto
                    } else {
                        DesyncStrategy::Disabled
                    };
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
                if toggle_row(
                    ui,
                    "auth_oauth_pac",
                    loc(
                        "Route Google / Apple login pages via PAC",
                        "Проксировать страницы входа Google / Apple",
                    ),
                    &mut hub.net_draft.auth_proxy_oauth_providers,
                    Color32::WHITE,
                    Color32::WHITE,
                ) {
                    hub.net_draft.mark_dirty();
                    should_apply = true;
                }
            }
            if matches!(
                hub.net_draft.mode,
                NetMode::UpstreamProxy | NetMode::AutoAntiBlock
            ) {
                ui.add_space(4.0);
                ui.label(txt_reg(
                    if hub.net_draft.mode == NetMode::UpstreamProxy {
                        loc("Proxy URL (required)", "Адрес прокси (обязательно)")
                    } else {
                        loc("Fallback proxy (optional)", "Резервный прокси (опционально)")
                    },
                    11.0,
                    SC_TEXT_SECONDARY_DARK,
                ));
                ui.add_space(4.0);
                Frame::new()
                    .fill(SC_SURFACE_DARK)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        let resp = ui.add(
                            TextEdit::singleline(&mut hub.net_draft.upstream_proxy)
                                .char_limit(4096)
                                .frame(Frame::NONE)
                                .hint_text("socks5://127.0.0.1:1080")
                                .desired_width(320.0),
                        );
                        if resp.changed() {
                            hub.net_draft.mark_dirty();
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            should_apply = true;
                        }
                    });
                ui.add_space(6.0);
                let can_apply = hub.net_draft.can_apply(&saved_cfg, hub.net_config_saving);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui
                        .add_enabled(
                            can_apply,
                            egui::Button::new(loc("Apply proxy", "Применить")),
                        )
                        .clicked()
                    {
                        should_apply = true;
                    }
                    if ui
                        .add_enabled(
                            !hub.net_draft.probe_testing && !hub.net_config_saving,
                            egui::Button::new(if hub.net_draft.probe_testing {
                                loc("Testing…", "Проверка…")
                            } else {
                                loc("Test connection", "Проверить соединение")
                            }),
                        )
                        .clicked()
                    {
                        should_test = true;
                    }
                });
            }
            if let Some(ref probe_res) = hub.net_draft.probe_result {
                ui.add_space(4.0);
                match probe_res {
                    Ok(ok_msg) => {
                        ui.label(txt_reg(ok_msg, 11.0, Color32::from_rgb(52, 211, 153)));
                    }
                    Err(err_msg) => {
                        ui.label(txt_reg(err_msg, 11.0, Color32::from_rgb(245, 180, 65)));
                    }
                }
            }
            let inline_err = hub
                .net_draft
                .last_validation_error
                .as_deref()
                .or(hub.net_config_error.as_deref());
            if let Some(err) = inline_err {
                ui.add_space(4.0);
                ui.label(txt_reg(err, 11.0, Color32::from_rgb(244, 133, 141)));
            }
        });

    if should_test {
        hub.test_net_draft_connectivity();
    }
    if should_apply {
        hub.apply_net_draft(
            Some(loc(
                "Connection settings saved",
                "Настройки подключения сохранены",
            )),
            true,
        );
    }
}
