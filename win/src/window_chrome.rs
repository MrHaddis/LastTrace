//! Native window commands presented within the content header. The title area
//! and resize targets are separate from app actions and never paint a second bar.
use eframe::egui::{
    self, Color32, Context, CursorIcon, Id, Order, PointerButton, Pos2, Rect, ResizeDirection,
    Sense, Stroke, StrokeKind, Ui, Vec2, ViewportCommand,
};

const BUTTON: Vec2 = Vec2::new(34., 32.);
const CHROME_HEIGHT: f32 = 34.;

#[derive(Clone, Copy)]
enum Control {
    Minimize,
    Maximize,
    Close,
    Refresh,
}

fn is_maximized(ctx: &Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

fn caption(ui: &mut Ui, control: Control, maximized: bool, enabled: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        BUTTON,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter();
    let close = matches!(control, Control::Close);
    let hover = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    let label = match control {
        Control::Minimize => tr!("最小化窗口", "Minimize window"),
        Control::Maximize if maximized => tr!("还原窗口", "Restore window"),
        Control::Maximize => tr!("最大化窗口", "Maximize window"),
        Control::Close => tr!("关闭窗口", "Close window"),
        Control::Refresh => tr!("刷新（F5）", "Refresh (F5)"),
    };
    if hover || pressed {
        p.rect_filled(
            rect,
            7,
            if close {
                Color32::from_rgb(253, 233, 237)
            } else if pressed {
                Color32::from_rgb(198, 221, 249)
            } else {
                crate::BLUE_BG
            },
        );
        if pressed {
            p.rect_stroke(rect, 7, Stroke::new(1.2_f32, if close { crate::RED } else { crate::BLUE }),
                StrokeKind::Inside);
        }
    }
    let ink = if hover && close {
        crate::RED
    } else if enabled {
        crate::INK
    } else {
        crate::MUTED
    };
    let line = Stroke::new(1.25_f32, ink);
    let c = rect.center();
    match control {
        Control::Minimize => {
            p.hline((c.x - 5.)..=(c.x + 5.), c.y + 2., line);
        }
        Control::Maximize if maximized => {
            let front = Rect::from_center_size(c + Vec2::new(-1., 1.), Vec2::splat(8.));
            let back = front.translate(Vec2::new(2.5, -2.5));
            p.line(
                vec![
                    Pos2::new(back.left(), front.top()),
                    back.left_top(),
                    back.right_top(),
                    back.right_bottom(),
                    Pos2::new(front.right(), back.bottom()),
                ],
                line,
            );
            p.rect_stroke(front, 0, line, StrokeKind::Inside);
        }
        Control::Maximize => {
            p.rect_stroke(
                Rect::from_center_size(c, Vec2::splat(10.)),
                0,
                line,
                StrokeKind::Inside,
            );
        }
        Control::Refresh => {
            let points: Vec<_> = (0..=22)
                .map(|i| {
                    let theta = (30. + i as f32 * (285. / 22.)) * std::f32::consts::PI / 180.;
                    c + Vec2::new(theta.cos(), theta.sin()) * 5.5
                })
                .collect();
            let tip = *points.last().expect("refresh arc");
            p.line(points, line);
            p.line(
                vec![tip + Vec2::new(-3.6, 0.1), tip, tip + Vec2::new(0.1, -3.6)],
                line,
            );
        }
        Control::Close => {
            p.line_segment([c + Vec2::new(-4., -4.), c + Vec2::new(4., 4.)], line);
            p.line_segment([c + Vec2::new(-4., 4.), c + Vec2::new(4., -4.)], line);
        }
    }
    if response.has_focus() {
        p.rect_stroke(
            rect.shrink(2.),
            6,
            Stroke::new(1.2_f32, crate::BLUE),
            StrokeKind::Inside,
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response.on_hover_text_at_pointer(label).clicked()
}

/// Call in a right-to-left header. Only a request to close is returned, letting
/// the app's pending-operation and batch-stop safeguards retain ownership.
pub(crate) fn controls(ui: &mut Ui, enabled: bool) -> bool {
    let maximized = is_maximized(ui.ctx());
    let close = caption(ui, Control::Close, maximized, enabled);
    if caption(ui, Control::Maximize, maximized, enabled) {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    }
    if caption(ui, Control::Minimize, maximized, enabled) {
        ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(true));
    }
    close
}

pub(crate) fn refresh(ui: &mut Ui, enabled: bool) -> bool {
    caption(ui, Control::Refresh, false, enabled)
}

pub(crate) fn drag_area(ui: &Ui, id: &'static str, rect: Rect, enabled: bool) {
    let rect = rect.intersect(ui.clip_rect());
    if !enabled || !rect.is_positive() {
        return;
    }
    let response = ui.interact(rect, ui.id().with(id), Sense::click_and_drag());
    if response.double_clicked_by(PointerButton::Primary) {
        ui.ctx()
            .send_viewport_cmd(ViewportCommand::Maximized(!is_maximized(ui.ctx())));
    } else if response.drag_started_by(PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Called after laying out the toolbar's real buttons. Only the unallocated
/// space can become a drag target, limited to the one header row's height.
pub(crate) fn toolbar_drag_area(ui: &Ui, enabled: bool) {
    let blank = ui.available_rect_before_wrap();
    let (start, end) = (blank.left(), blank.right());
    let center_y = ui.min_rect().center().y;
    drag_area(
        ui,
        "window-toolbar-drag",
        Rect::from_min_max(
            Pos2::new(start, center_y - CHROME_HEIGHT * 0.5),
            Pos2::new(end, center_y + CHROME_HEIGHT * 0.5),
        ),
        enabled,
    );
}

fn grips(r: Rect) -> [(ResizeDirection, Rect, CursorIcon); 8] {
    use ResizeDirection::*;
    let edge = 5.;
    let corner = 12.;
    let rect = |x1, y1, x2, y2| Rect::from_min_max(Pos2::new(x1, y1), Pos2::new(x2, y2));
    let (l, t, a, b) = (r.left(), r.top(), r.right(), r.bottom());
    [
        (
            North,
            rect(l + corner, t, a - corner, t + edge),
            CursorIcon::ResizeVertical,
        ),
        (
            South,
            rect(l + corner, b - edge, a - corner, b),
            CursorIcon::ResizeVertical,
        ),
        (
            West,
            rect(l, t + corner, l + edge, b - corner),
            CursorIcon::ResizeHorizontal,
        ),
        (
            East,
            rect(a - edge, t + corner, a, b - corner),
            CursorIcon::ResizeHorizontal,
        ),
        (
            NorthWest,
            rect(l, t, l + corner, t + corner),
            CursorIcon::ResizeNwSe,
        ),
        (
            NorthEast,
            rect(a - corner, t, a, t + corner),
            CursorIcon::ResizeNeSw,
        ),
        (
            SouthWest,
            rect(l, b - corner, l + corner, b),
            CursorIcon::ResizeNeSw,
        ),
        (
            SouthEast,
            rect(a - corner, b - corner, a, b),
            CursorIcon::ResizeNwSe,
        ),
    ]
}

/// Register eight transparent grips only for an ordinary resizable window.
/// They never reserve layout space or cover the visible caption buttons.
pub(crate) fn resize_edges(ctx: &Context, enabled: bool) {
    if !enabled
        || ctx.input(|i| {
            i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
        })
    {
        return;
    }
    let viewport = ctx.viewport_rect();
    if viewport.width() < 24. || viewport.height() < 24. {
        return;
    }
    for (index, (direction, rect, cursor)) in grips(viewport).into_iter().enumerate() {
        egui::Area::new(Id::new(("lasttrace-window-grip", index)))
            .order(Order::Foreground)
            .movable(false)
            .constrain(false)
            .fixed_pos(rect.min)
            .default_size(rect.size())
            .show(ctx, |ui| {
                let (_, response) = ui.allocate_exact_size(rect.size(), Sense::drag());
                let response = response.on_hover_cursor(cursor);
                if response.drag_started_by(PointerButton::Primary) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grips_cover_all_edges_without_covering_the_content() {
        let window = Rect::from_min_size(Pos2::ZERO, Vec2::new(1060., 590.));
        let all = grips(window);
        assert_eq!(all.len(), 8);
        for (index, (dir, hit, _)) in all.iter().enumerate() {
            assert!(window.contains_rect(*hit));
            assert!(!hit.contains(window.center()));
            assert!(all[index + 1..].iter().all(|(other_dir, other, _)| {
                dir != other_dir && !hit.intersect(*other).is_positive()
            }));
        }
        assert_eq!(
            all.iter()
                .find(|(_, hit, _)| hit.contains(Pos2::new(1058., 588.)))
                .unwrap()
                .0,
            ResizeDirection::SouthEast
        );
    }
}
