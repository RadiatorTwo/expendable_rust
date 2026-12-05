//! The launcher's look, after Expendable's main menu: dark green gunmetal with rivets, a dark
//! green screen with a fine grid and a blue glow at its rim, electric blue wide lettering that
//! turns white when chosen, green bars. The display face is Orbitron (SIL OFL 1.1,
//! `assets/OFL.txt`). No picture of the game is used.

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Response, Sense,
    Shadow, Stroke, StrokeKind, TextStyle, Ui, Vec2, pos2, vec2,
};

pub const METAL_DEEP: Color32 = Color32::from_rgb(9, 14, 13);
pub const METAL: Color32 = Color32::from_rgb(27, 37, 35);
pub const STEEL: Color32 = Color32::from_rgb(74, 92, 89);
pub const STEEL_LIGHT: Color32 = Color32::from_rgb(128, 148, 144);
pub const SCREEN: Color32 = Color32::from_rgba_premultiplied(7, 30, 26, 240);
pub const BLUE: Color32 = Color32::from_rgb(34, 98, 255);
pub const BLUE_GLOW: Color32 = Color32::from_rgb(70, 150, 255);
pub const GREEN: Color32 = Color32::from_rgb(34, 186, 64);
pub const TEXT: Color32 = Color32::from_rgb(198, 214, 208);
pub const TEXT_DIM: Color32 = Color32::from_rgb(120, 146, 138);

/// The display face (titles, tabs, buttons).
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

pub fn install(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert("orbitron".into(), FontData::from_static(include_bytes!("../assets/Orbitron.ttf")).into());
    fonts.families.insert(FontFamily::Name("display".into()), vec!["orbitron".into()]);
    ctx.set_fonts(fonts);

    let mut style = (*ctx.global_style()).clone();
    style.text_styles = [
        (TextStyle::Heading, display(22.0)),
        (TextStyle::Body, FontId::proportional(15.0)),
        (TextStyle::Button, FontId::proportional(15.0)),
        (TextStyle::Small, FontId::proportional(12.0)),
        (TextStyle::Monospace, FontId::monospace(13.0)),
    ]
    .into();
    style.spacing.item_spacing = vec2(10.0, 12.0);
    style.spacing.button_padding = vec2(12.0, 6.0);
    style.spacing.interact_size = vec2(40.0, 30.0);
    style.spacing.icon_width = 20.0;
    style.spacing.icon_width_inner = 11.0;
    style.spacing.combo_width = 230.0;
    style.spacing.slider_width = 320.0;

    let v = &mut style.visuals;
    *v = egui::Visuals::dark();
    v.override_text_color = Some(TEXT);
    v.panel_fill = METAL_DEEP;
    v.window_fill = METAL;
    v.window_stroke = Stroke::new(1.5, STEEL);
    v.window_corner_radius = CornerRadius::same(8);
    v.menu_corner_radius = CornerRadius::same(8);
    v.popup_shadow = Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(170) };
    v.extreme_bg_color = Color32::from_rgb(6, 22, 19);
    v.selection.bg_fill = Color32::from_rgb(22, 70, 190);
    v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    v.hyperlink_color = BLUE_GLOW;
    v.slider_trailing_fill = true;
    let w = &mut v.widgets;
    let radius = CornerRadius::same(6);
    w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(48, 64, 61));
    w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    w.inactive.bg_fill = Color32::from_rgb(20, 34, 31);
    w.inactive.weak_bg_fill = Color32::from_rgb(20, 34, 31);
    w.inactive.bg_stroke = Stroke::new(1.5, STEEL);
    w.inactive.fg_stroke = Stroke::new(1.5, TEXT);
    w.inactive.corner_radius = radius;
    w.hovered.bg_fill = Color32::from_rgb(24, 46, 60);
    w.hovered.weak_bg_fill = Color32::from_rgb(24, 46, 60);
    w.hovered.bg_stroke = Stroke::new(2.0, BLUE_GLOW);
    w.hovered.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.hovered.corner_radius = radius;
    w.hovered.expansion = 0.0;
    w.active.bg_fill = Color32::from_rgb(22, 60, 120);
    w.active.weak_bg_fill = Color32::from_rgb(22, 60, 120);
    w.active.bg_stroke = Stroke::new(2.0, BLUE_GLOW);
    w.active.fg_stroke = Stroke::new(1.5, Color32::WHITE);
    w.active.corner_radius = radius;
    w.active.expansion = 0.0;
    w.open = w.hovered;
    ctx.set_global_style(style);
}

/// A vertical gradient from `top` to `bottom`.
pub fn gradient(painter: &Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    painter.add(mesh);
}

/// A screw head: a dark ring, a lit upper edge, a slot.
fn rivet(painter: &Painter, at: Pos2) {
    painter.circle_filled(at, 4.5, Color32::from_rgb(16, 22, 21));
    painter.circle_filled(at, 3.5, Color32::from_rgb(62, 76, 73));
    painter.circle_stroke(at + vec2(-0.6, -0.6), 3.0, Stroke::new(0.8, Color32::from_rgba_unmultiplied(170, 190, 185, 70)));
    painter.line_segment([at + vec2(-2.4, 1.2), at + vec2(2.4, -1.2)], Stroke::new(1.0, Color32::from_rgb(20, 28, 26)));
}

/// The window's background: dark green gunmetal, plates with seams and screws, a faint light
/// from above as on the menu's metal.
pub fn background(painter: &Painter, rect: Rect) {
    gradient(painter, rect, Color32::from_rgb(34, 46, 43), METAL_DEEP);
    // light from the top middle
    let glow = Rect::from_center_size(pos2(rect.center().x, rect.top()), vec2(rect.width() * 0.9, rect.height() * 0.5));
    for i in 0..8 {
        let r = glow.shrink2(vec2(i as f32 * glow.width() / 18.0, i as f32 * glow.height() / 18.0));
        painter.rect_filled(r, CornerRadius::same(255), Color32::from_rgba_unmultiplied(90, 130, 120, 3));
    }
    // plate seams: a dark groove with a lit lower lip
    let seam = |a: Pos2, b: Pos2| {
        painter.line_segment([a, b], Stroke::new(2.0, Color32::from_rgba_unmultiplied(0, 0, 0, 110)));
        painter.line_segment([a + vec2(1.0, 1.5), b + vec2(1.0, 1.5)], Stroke::new(1.0, Color32::from_rgba_unmultiplied(150, 175, 168, 22)));
    };
    let third = rect.width() / 3.0;
    seam(pos2(rect.left() + third, rect.top()), pos2(rect.left() + third - 40.0, rect.top() + 60.0));
    seam(pos2(rect.right() - third, rect.top()), pos2(rect.right() - third + 40.0, rect.top() + 60.0));
    seam(pos2(rect.left() + third - 40.0, rect.top() + 60.0), pos2(rect.right() - third + 40.0, rect.top() + 60.0));
    for p in [
        pos2(rect.left() + 10.0, rect.top() + 10.0),
        pos2(rect.right() - 10.0, rect.top() + 10.0),
        pos2(rect.left() + 10.0, rect.bottom() - 10.0),
        pos2(rect.right() - 10.0, rect.bottom() - 10.0),
    ] {
        rivet(painter, p);
    }
}

/// A soft glow around a rounded rectangle: rims growing outward, fading.
pub fn glow(painter: &Painter, rect: Rect, radius: u8, color: Color32, strength: f32) {
    for i in 1..=6 {
        let a = (strength * 46.0 / i as f32) as u8;
        let r = rect.expand(i as f32 * 1.6);
        painter.rect_stroke(r, CornerRadius::same(radius.saturating_add(i * 2)), Stroke::new(1.6, color.gamma_multiply_u8(a)), StrokeKind::Outside);
    }
}

/// The settings' panel, as the menu's round screen: a steel frame with screws, dark green glass
/// with a fine grid, a blue glow inside its rim.
pub fn panel(painter: &Painter, rect: Rect) {
    // the steel frame
    let frame = rect.expand(7.0);
    painter.rect_filled(frame, CornerRadius::same(16), Color32::from_rgb(40, 52, 50));
    gradient(painter, frame.shrink(2.0), Color32::from_rgba_unmultiplied(160, 180, 175, 26), Color32::from_rgba_unmultiplied(0, 0, 0, 60));
    painter.rect_stroke(frame, CornerRadius::same(16), Stroke::new(1.5, Color32::from_rgb(14, 20, 19)), StrokeKind::Outside);
    for p in [frame.left_top() + vec2(9.0, 9.0), frame.right_top() + vec2(-9.0, 9.0), frame.left_bottom() + vec2(9.0, -9.0), frame.right_bottom() + vec2(-9.0, -9.0)] {
        rivet(painter, p);
    }
    // the glass and its grid
    painter.rect_filled(rect, CornerRadius::same(12), SCREEN);
    let grid = Stroke::new(1.0, Color32::from_rgba_unmultiplied(60, 160, 120, 16));
    let inner = rect.shrink(6.0);
    let mut x = inner.left() + 18.0;
    while x < inner.right() {
        painter.line_segment([pos2(x, inner.top()), pos2(x, inner.bottom())], grid);
        x += 18.0;
    }
    let mut y = inner.top() + 18.0;
    while y < inner.bottom() {
        painter.line_segment([pos2(inner.left(), y), pos2(inner.right(), y)], grid);
        y += 18.0;
    }
    // the blue glow at the rim, brightest at the bottom as the menu's
    for i in 0..10 {
        let a = 30 - i * 3;
        let r = rect.shrink(i as f32 * 2.0);
        painter.rect_stroke(r, CornerRadius::same(12u8.saturating_sub(i as u8)), Stroke::new(2.0, Color32::from_rgba_unmultiplied(40, 110, 255, a as u8)), StrokeKind::Inside);
    }
    let bottom = Rect::from_min_max(pos2(rect.left() + 14.0, rect.bottom() - 18.0), pos2(rect.right() - 14.0, rect.bottom() - 2.0));
    gradient(painter, bottom, Color32::from_rgba_unmultiplied(0, 0, 0, 0), Color32::from_rgba_unmultiplied(40, 100, 255, 40));
    painter.rect_stroke(rect, CornerRadius::same(12), Stroke::new(2.0, Color32::from_rgb(30, 78, 200)), StrokeKind::Inside);
}

/// A button in the menu's style: a steel plate, the label in electric blue (white when
/// hovered or `lit`: the chosen tab, the main action), a blue glow then.
pub fn pill(ui: &mut Ui, text: &str, size: Vec2, lit: bool) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let p = ui.painter();
    let hover = response.hovered();
    let down = response.is_pointer_button_down_on();
    let r = 8;
    if hover || lit {
        glow(p, rect, r, BLUE_GLOW, if hover && lit { 1.3 } else { 0.9 });
    }
    let (top, bottom) = match (down, lit, hover) {
        (true, ..) => (Color32::from_rgb(20, 30, 30), Color32::from_rgb(44, 58, 56)),
        (_, true, _) => (Color32::from_rgb(40, 70, 96), Color32::from_rgb(14, 26, 40)),
        (_, _, true) => (Color32::from_rgb(64, 80, 78), Color32::from_rgb(24, 34, 33)),
        _ => (Color32::from_rgb(54, 68, 66), Color32::from_rgb(18, 26, 25)),
    };
    let body = rect.shrink(1.0);
    p.rect_filled(body, CornerRadius::same(r), bottom);
    let shine = Rect::from_min_max(body.left_top() + vec2(2.0, 2.0), pos2(body.right() - 2.0, body.center().y));
    gradient(p, shine, top, Color32::from_rgba_unmultiplied(top.r(), top.g(), top.b(), 0));
    let rim = if hover || lit { BLUE_GLOW } else { STEEL };
    p.rect_stroke(rect, CornerRadius::same(r), Stroke::new(1.5, rim), StrokeKind::Inside);
    p.rect_stroke(rect.shrink(3.0), CornerRadius::same(r - 3), Stroke::new(1.0, Color32::from_rgba_unmultiplied(190, 210, 205, 24)), StrokeKind::Inside);
    let color = if hover || lit { Color32::WHITE } else { BLUE_GLOW };
    let font = display(size.y * 0.38);
    // the lettering's dark shadow, as the menu's
    p.text(rect.center() + vec2(1.5, 1.5), egui::Align2::CENTER_CENTER, spaced(text), font.clone(), Color32::from_black_alpha(200));
    p.text(rect.center(), egui::Align2::CENTER_CENTER, spaced(text), font, color);
    response
}

/// A smaller button for actions inside a tab, as wide as its text.
pub fn button(ui: &mut Ui, text: &str) -> Response {
    let width = ui.painter().layout_no_wrap(spaced(text), display(12.0), TEXT).size().x + 44.0;
    pill(ui, text, vec2(width, 32.0), false)
}

/// Upper case with thin spaces between letters, as the menu's lettering.
pub fn spaced(text: &str) -> String {
    let mut s = String::new();
    for (i, c) in text.to_uppercase().chars().enumerate() {
        if i > 0 {
            s.push('\u{2009}');
        }
        s.push(c);
    }
    s
}

/// A section title: the display face in electric blue, a green bar under it as the briefing's
/// meters.
pub fn section(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    let galley = ui.painter().layout_no_wrap(spaced(text), display(13.0), BLUE_GLOW);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), galley.size().y + 9.0), Sense::hover());
    ui.painter().galley(rect.left_top() + vec2(1.0, 1.0), galley.clone(), Color32::from_black_alpha(200));
    ui.painter().galley(rect.left_top(), galley, BLUE_GLOW);
    let bar = Rect::from_min_size(pos2(rect.left(), rect.bottom() - 3.0), vec2(rect.width(), 2.0));
    let mut mesh = Mesh::default();
    let (a, b) = (Color32::from_rgba_unmultiplied(GREEN.r(), GREEN.g(), GREEN.b(), 200), Color32::from_rgba_unmultiplied(GREEN.r(), GREEN.g(), GREEN.b(), 0));
    mesh.colored_vertex(bar.left_top(), a);
    mesh.colored_vertex(bar.right_top(), b);
    mesh.colored_vertex(bar.left_bottom(), a);
    mesh.colored_vertex(bar.right_bottom(), b);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(1, 2, 3);
    ui.painter().add(mesh);
}
