use crate::button_light;
use eframe::egui::{self, Color32, FontId, RichText, Sense, Stroke, Vec2};

const INK: Color32 = Color32::from_rgb(25, 44, 72);
const MUTED: Color32 = Color32::from_rgb(70, 88, 119);
const WHITE: Color32 = Color32::WHITE;
const LINE: Color32 = Color32::from_rgb(214, 227, 245);
const TABLE_HEAD: Color32 = Color32::from_rgb(235, 243, 254);
const ACTION_LOW: Color32 = Color32::from_rgb(32, 103, 203);
const ACTION_HIGH: Color32 = Color32::from_rgb(23, 75, 163);

fn mixed_color(start: Color32, end: Color32, amount: f32) -> Color32 {
    let blend = |a: u8, b: u8| ((a as f32) * (1. - amount) + (b as f32) * amount).round() as u8;
    Color32::from_rgb(
        blend(start.r(), end.r()),
        blend(start.g(), end.g()),
        blend(start.b(), end.b()),
    )
}

fn paint_gradient(
    painter: &egui::Painter,
    rect: egui::Rect,
    radius: f32,
    start: Color32,
    end: Color32,
    direction: Vec2,
) {
    if !rect.is_positive() || !rect.is_finite() {
        return;
    }
    let radius = radius.min(rect.height() * 0.5).min(rect.width() * 0.5);
    let mut mesh = egui::Mesh::default();
    let color = |point: egui::Pos2| {
        let t = direction.x * (point.x - rect.left()) / rect.width()
            + direction.y * (point.y - rect.top()) / rect.height();
        mixed_color(start, end, t.clamp(0., 1.))
    };
    if radius < 0.5 {
        for point in [
            rect.left_top(),
            rect.right_top(),
            rect.right_bottom(),
            rect.left_bottom(),
        ] {
            mesh.colored_vertex(point, color(point));
        }
        for (a, b, c) in [(0, 1, 2), (0, 2, 3)] {
            mesh.add_triangle(a, b, c);
        }
    } else {
        mesh.colored_vertex(rect.center(), color(rect.center()));
        let corners = [
            rect.right_top() + Vec2::new(-radius, radius),
            rect.right_bottom() + Vec2::new(-radius, -radius),
            rect.left_bottom() + Vec2::new(radius, -radius),
            rect.left_top() + Vec2::new(radius, radius),
        ];
        let steps = 8;
        for (index, center) in corners.into_iter().enumerate() {
            for step in 0..=steps {
                let angle =
                    (index as f32 - 1. + step as f32 / steps as f32) * std::f32::consts::FRAC_PI_2;
                let point = center + Vec2::new(angle.cos(), angle.sin()) * radius;
                mesh.colored_vertex(point, color(point));
            }
        }
        let perimeter = (4 * (steps + 1)) as u32;
        for i in 1..=perimeter {
            mesh.add_triangle(0, i, if i == perimeter { 1 } else { i + 1 });
        }
    }
    painter.add(egui::Shape::mesh(mesh));
}

pub fn action_button(
    ui: &mut egui::Ui,
    text: &str,
    enabled: bool,
    primary: bool,
) -> egui::Response {
    if enabled && primary {
        let galley = ui
            .painter()
            .layout_no_wrap(text.to_owned(), FontId::proportional(14.), WHITE);
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new((galley.size().x + 28.).max(94.), 36.),
            Sense::click(),
        );
        let start = if response.hovered() {
            ACTION_LOW
        } else {
            ACTION_HIGH
        };
        let end = if response.hovered() {
            Color32::from_rgb(51, 118, 218)
        } else {
            ACTION_LOW
        };
        paint_gradient(ui.painter(), rect, 9., start, end, Vec2::new(0.82, 0.18));
        button_light::decorate(ui, &response);
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(1.),
                8,
                Stroke::new(1_f32, WHITE),
                egui::StrokeKind::Inside,
            );
        }
        ui.painter()
            .galley(rect.center() - galley.size() * 0.5, galley, WHITE);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
        return response;
    }
    let label = RichText::new(text)
        .size(14.)
        .strong()
        .color(if enabled { INK } else { MUTED });
    ui.add_enabled(
        enabled,
        egui::Button::new((egui::Atom::grow(), label, egui::Atom::grow()))
            .fill(if enabled { WHITE } else { TABLE_HEAD })
            .stroke(Stroke::new(1_f32, LINE))
            .corner_radius(9)
            .min_size(Vec2::new(94., 36.)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_buttons_match_windows_height_and_disabling() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for (label, enabled, primary) in [
                    ("Uninstall…", true, true),
                    ("Copy path", true, false),
                    ("Uninstall…", false, true),
                ] {
                    let r = action_button(ui, label, enabled, primary);
                    assert!((r.rect.height() - 36.0).abs() < 0.3);
                    assert!(r.rect.width() >= 94.0);
                    assert_eq!(r.enabled(), enabled);
                }
            });
        });
    }
}
