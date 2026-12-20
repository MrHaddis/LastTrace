use eframe::egui::{Color32, Context, Pos2, Rect, Response, Stroke, Ui, Vec2};

const SWEEP_SECONDS: f64 = 0.38;

#[derive(Clone, Copy, Default)]
struct HoverSweep {
    hovered: bool,
    started: Option<f64>,
}

impl HoverSweep {
    fn advance(&mut self, hovered: bool, now: f64, animate: bool) -> Option<f32> {
        let entered = hovered && !self.hovered;
        self.hovered = hovered;
        if !hovered || !animate {
            self.started = None;
            return None;
        }
        if entered {
            self.started = Some(now);
        }
        let elapsed = now - self.started?;
        if !(0. ..SWEEP_SECONDS).contains(&elapsed) {
            self.started = None;
            return None;
        }
        Some((elapsed / SWEEP_SECONDS) as f32)
    }
}

fn motion_allowed(ctx: &Context) -> bool {
    ctx.style().animation_time > 0.0 && crate::platform::allows_motion()
}

pub fn button(ui: &mut Ui, enabled: bool, button: eframe::egui::Button<'_>) -> Response {
    let response = ui.add_enabled(enabled, button);
    decorate(ui, &response);
    response
}

pub fn decorate(ui: &Ui, response: &Response) {
    if response.enabled() {
        let pressed = response.is_pointer_button_down_on();
        let intensity = if motion_allowed(ui.ctx()) {
            ui.ctx()
                .animate_bool_with_time(response.id.with("mac-button-press"), pressed, 0.125)
        } else if pressed {
            1.0
        } else {
            0.0
        };
        if intensity > 0.0 {
            let rect = response.rect.shrink(1.0);
            ui.painter().with_clip_rect(response.rect).rect_filled(
                rect,
                6,
                Color32::from_rgba_unmultiplied(68, 149, 251, (24.0 * intensity) as u8),
            );
        }
    }
    paint(ui, response, response.rect);
}

fn rim_point(rect: Rect, radius: f32, fraction: f32) -> Pos2 {
    let h = (rect.width() - 2. * radius).max(0.);
    let v = (rect.height() - 2. * radius).max(0.);
    let arc = std::f32::consts::FRAC_PI_2 * radius;
    let perimeter = 2. * (h + v) + 4. * arc;
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let mut d = fraction.rem_euclid(1.) * perimeter;
    let corner = |x, y, offset: f32, distance: f32| {
        let angle = offset * std::f32::consts::FRAC_PI_2 + distance / radius;
        Pos2::new(x, y) + Vec2::new(angle.cos(), angle.sin()) * radius
    };
    if d <= h {
        return Pos2::new(l + radius + d, t);
    }
    d -= h;
    if d <= arc {
        return corner(r - radius, t + radius, -1., d);
    }
    d -= arc;
    if d <= v {
        return Pos2::new(r, t + radius + d);
    }
    d -= v;
    if d <= arc {
        return corner(r - radius, b - radius, 0., d);
    }
    d -= arc;
    if d <= h {
        return Pos2::new(r - radius - d, b);
    }
    d -= h;
    if d <= arc {
        return corner(l + radius, b - radius, 1., d);
    }
    d -= arc;
    if d <= v {
        return Pos2::new(l, b - radius - d);
    }
    d -= v;
    corner(l + radius, t + radius, 2., d)
}

/// One pointer-entry sweep, clipped to the button. No persistent frame timer,
/// click handler, changed hit box, scaled pixels, or activity outside this button.
pub(crate) fn paint(ui: &Ui, response: &Response, rect: Rect) {
    let hovered = response.hovered() && response.enabled();
    let now = ui.input(|i| i.time);
    let animate = motion_allowed(ui.ctx());
    let id = response.id.with("hover-rim-light");
    let progress = ui.ctx().data_mut(|data| {
        let state = data.get_temp_mut_or_default::<HoverSweep>(id);
        state.advance(hovered, now, animate)
    });
    let Some(t) = progress else {
        return;
    };
    let rim = rect.shrink(2.);
    if !rim.is_positive() {
        return;
    }
    let radius = 7.0_f32.min(rim.height() * 0.5).min(rim.width() * 0.5);
    let eased = 1. - (1. - t) * (1. - t);
    let head = 0.05 + 0.81 * eased;
    let envelope = (t / 0.14).min(1.) * ((1. - t) / 0.33).min(1.);
    let p = ui.painter().with_clip_rect(rect);
    const SEGMENTS: usize = 30;
    for i in 0..SEGMENTS {
        let s = i as f32 / SEGMENTS as f32;
        let next = (i + 1) as f32 / SEGMENTS as f32;
        let a = rim_point(rim, radius, head + 0.19 * (s - 0.83));
        let b = rim_point(rim, radius, head + 0.19 * (next - 0.83));
        let strength = (std::f32::consts::PI * (s + next) * 0.5).sin().powf(1.8) * envelope;
        let alpha = (strength * 115.).round() as u8;
        let diffuse = if s < 0.54 {
            (159, 138, 255)
        } else {
            (138, 204, 255)
        };
        p.line_segment(
            [a, b],
            Stroke::new(
                3.6_f32,
                Color32::from_rgba_unmultiplied(diffuse.0, diffuse.1, diffuse.2, alpha / 2),
            ),
        );
        p.line_segment(
            [a, b],
            Stroke::new(
                1.25_f32,
                Color32::from_rgba_unmultiplied(229, 245, 255, alpha),
            ),
        );
    }
    ui.ctx().request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sweeps_once_on_entry_and_never_loops() {
        let mut s = HoverSweep::default();
        assert_eq!(s.advance(false, 1., true), None);
        assert_eq!(s.advance(true, 2., true), Some(0.));
        assert!(s.advance(true, 2.2, true).is_some());
        assert_eq!(s.advance(true, 2.5, true), None);
        assert_eq!(s.advance(true, 3., true), None);
        assert_eq!(s.advance(false, 4., true), None);
        assert_eq!(s.advance(true, 5., true), Some(0.));
    }

    #[test]
    fn leaving_or_disabling_motion_cancels_the_sweep() {
        let mut s = HoverSweep::default();
        assert!(s.advance(true, 1., true).is_some());
        assert_eq!(s.advance(false, 1.05, true), None);
        assert!(s.advance(true, 1.1, true).is_some());
        assert_eq!(s.advance(true, 1.15, false), None);
        assert_eq!(s.advance(true, 1.2, true), None);
    }

    #[test]
    fn rounded_light_path_stays_inside_the_hit_box() {
        let r = Rect::from_min_size(Pos2::new(40., 30.), Vec2::new(96., 36.));
        for i in 0..400 {
            let p = rim_point(r.shrink(2.), 7., i as f32 / 400.);
            assert!(r.contains(p));
        }
    }
}
