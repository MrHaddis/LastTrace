use eframe::egui::{self, Align, Pos2, Rect, Vec2};

pub const ROW_HEIGHT: f32 = 50.0;
pub const HEADER_HEIGHT: f32 = 34.0;
pub const RIGHT_INSET: f32 = 14.0;

#[derive(Clone, Copy)]
pub struct Columns {
    start: [f32; 8],
}

#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Cell {
    Check,
    Name,
    Kind,
    Status,
    Size,
    Date,
    More,
}

impl Columns {
    pub fn new(left: f32, width: f32) -> Self {
        let width = width.max(0.0);
        let fixed = [34.0, 77.0, 108.0, 103.0, 111.0, 34.0];
        let sum: f32 = fixed.iter().sum();
        let scale = (width * 0.62 / sum).min(1.0);
        let [check, kind, status, size, date, more] = fixed.map(|w| w * scale);
        let name = (width - check - kind - status - size - date - more).max(0.0);
        let widths = [check, name, kind, status, size, date, more];
        let mut start = [left; 8];
        for (i, w) in widths.into_iter().enumerate() {
            start[i + 1] = start[i] + w;
        }
        Self { start }
    }

    pub fn cell(self, row: Rect, cell: Cell) -> Rect {
        let i = cell as usize;
        Rect::from_min_max(
            Pos2::new(self.start[i], row.top()),
            Pos2::new(self.start[i + 1], row.bottom()),
        )
    }

    pub fn width(self) -> f32 {
        self.start[7] - self.start[0]
    }
}

// Put text inside its column without letting text change the width of any cell.
pub fn place_label(
    ui: &mut egui::Ui,
    rect: Rect,
    widget: egui::Label,
    align: Align,
) -> egui::Response {
    let widget = widget.truncate().halign(align);
    if align != Align::Min {
        return ui.place(rect, widget);
    }
    let clip = ui.clip_rect().intersect(rect);
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    child.set_clip_rect(clip);
    child.add(widget)
}

pub fn label(ui: &mut egui::Ui, rect: Rect, text: egui::RichText, align: Align) -> egui::Response {
    place_label(ui, rect, egui::Label::new(text), align)
}

pub fn region(rect: Rect, x: f32, y: f32) -> Rect {
    rect.shrink2(Vec2::new(
        x.min(rect.width() / 2.0),
        y.min(rect.height() / 2.0),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_widget_begins_at_left_edge_of_its_cell() {
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let r = Rect::from_min_size(ui.next_widget_position(), Vec2::new(400.0, 24.0));
                for name in ["Short", "A different length of application name"] {
                    let response = label(ui, r, egui::RichText::new(name), Align::Min);
                    assert!((response.rect.left() - r.left()).abs() < 1.0);
                }
            });
        });
    }

    #[test]
    fn every_header_aligns_with_every_row_at_supported_widths() {
        let cells = [
            Cell::Check,
            Cell::Name,
            Cell::Kind,
            Cell::Status,
            Cell::Size,
            Cell::Date,
            Cell::More,
        ];
        for width in [620.0, 735.0, 960.0, 1200.0] {
            let cols = Columns::new(195.0, width);
            let header =
                Rect::from_min_size(Pos2::new(195.0, 50.0), Vec2::new(width, HEADER_HEIGHT));
            for y in [92.0, 142.0, 282.0, 502.0] {
                let row = Rect::from_min_size(Pos2::new(195.0, y), Vec2::new(width, ROW_HEIGHT));
                for cell in cells {
                    let a = cols.cell(header, cell);
                    let b = cols.cell(row, cell);
                    assert_eq!(a.x_range(), b.x_range());
                    assert!(b.width() > 0.0);
                }
                assert!((cols.cell(row, Cell::More).right() - row.right()).abs() < 0.02);
                assert!(cols.cell(row, Cell::Name).width() >= width * 0.37);
            }
        }
    }
}
