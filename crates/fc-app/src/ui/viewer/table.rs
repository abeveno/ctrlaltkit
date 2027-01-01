//! Xem bảng tính: chỉ vẽ những ô đang thấy.

use std::sync::Arc;

use eframe::egui::{self, Align2, FontId, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use fc_capture::tr;
use fc_tools::table::{Cell, Sheet};

use crate::ui::ACCENT;

const ROW: f32 = 24.0;
const HEADER: f32 = 24.0;

pub struct TableView {
    sheets: Arc<Vec<Sheet>>,
    current: usize,
    /// Mép trái của từng cột, và mép phải của cột cuối.
    edges: Vec<f32>,
    /// Ô bắt đầu chọn và ô cuối, theo (dòng, cột).
    selection: Option<((usize, usize), (usize, usize))>,
}

fn column_name(mut index: usize) -> String {
    let mut name = Vec::new();
    loop {
        name.push(b'A' + (index % 26) as u8);
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    name.reverse();
    String::from_utf8(name).unwrap_or_default()
}

fn edges(sheet: &Sheet) -> Vec<f32> {
    let count = sheet.rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut longest = vec![4usize; count];
    for row in sheet.rows.iter().take(300) {
        for (cell, longest) in row.iter().zip(&mut longest) {
            *longest = (*longest).max(cell.text().lines().next().unwrap_or_default().chars().count());
        }
    }
    let mut edge = 0.0;
    std::iter::once(0.0)
        .chain(longest.iter().map(|l| {
            edge += (*l as f32 * 8.0 + 16.0).clamp(56.0, 360.0);
            edge
        }))
        .collect()
}

impl TableView {
    pub fn new(sheets: Arc<Vec<Sheet>>) -> TableView {
        let edges = sheets.first().map(edges).unwrap_or_default();
        TableView { sheets, current: 0, edges, selection: None }
    }

    pub fn summary(&self) -> String {
        let rows = self.sheets.get(self.current).map_or(0, |s| s.rows.len());
        format!("{rows} {} × {} {}", tr("rows", "dòng"), self.edges.len().saturating_sub(1), tr("columns", "cột"))
    }

    pub fn sample(&self) -> String {
        self.sheets.iter().flat_map(|s| s.rows.iter().take(2000)).flatten().filter_map(|c| if let Cell::Text(t) = c { Some(t.as_str()) } else { None }).collect()
    }

    /// Các ô đang chọn, ngăn bằng dấu tab để dán thẳng vào Excel; không chọn gì thì cả bảng.
    pub fn copied(&self) -> String {
        let Some(sheet) = self.sheets.get(self.current) else { return String::new() };
        let all = ((0, 0), (sheet.rows.len().saturating_sub(1), self.edges.len().saturating_sub(2)));
        let (a, b) = self.selection.unwrap_or(all);
        let (rows, columns) = (a.0.min(b.0)..=a.0.max(b.0), a.1.min(b.1)..=a.1.max(b.1));
        let line = |row: usize| columns.clone().map(|c| sheet.rows[row].get(c).map_or_else(String::new, |v| v.text().replace(['\t', '\n'], " "))).collect::<Vec<_>>().join("\t");
        rows.map(line).collect::<Vec<_>>().join("\r\n")
    }

    pub fn show(&mut self, ui: &mut egui::Ui, keys: bool) {
        if self.sheets.len() > 1 {
            egui::ScrollArea::horizontal().id_salt("sheets").show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (index, sheet) in self.sheets.iter().enumerate() {
                        if ui.selectable_label(index == self.current, &sheet.name).clicked() {
                            self.current = index;
                            self.edges = edges(sheet);
                            self.selection = None;
                        }
                    }
                });
            });
        }
        let Some(sheet) = self.sheets.get(self.current) else { return };
        if keys && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            ui.ctx().copy_text(self.copied());
        }
        let numbers = 16.0 + sheet.rows.len().max(99).to_string().len() as f32 * 8.0;
        let size = vec2(numbers + self.edges.last().copied().unwrap_or(0.0), HEADER + sheet.rows.len() as f32 * ROW);
        let mut area = egui::ScrollArea::both().id_salt(("table", self.current)).auto_shrink(false);
        if keys {
            let (x, y) = ui.input_mut(|i| {
                let mut down = |key| i.consume_key(Modifiers::NONE, key) as i32 as f32;
                let page = down(Key::PageDown) - down(Key::PageUp);
                (down(Key::ArrowRight) - down(Key::ArrowLeft), (down(Key::ArrowDown) - down(Key::ArrowUp)) * ROW + page * 400.0 + (down(Key::End) - down(Key::Home)) * 1e9)
            });
            if x != 0.0 || y != 0.0 {
                let id = ui.make_persistent_id(egui::Id::new(("table", self.current)));
                let mut state = egui::scroll_area::State::load(ui.ctx(), id).unwrap_or_default();
                state.offset = (state.offset + vec2(x * 80.0, y)).max(egui::Vec2::ZERO).min(size);
                area = area.scroll_offset(state.offset);
            }
        }
        let (edges, selection) = (&self.edges, &mut self.selection);
        area.show_viewport(ui, |ui, view| {
            let (whole, _) = ui.allocate_exact_size(size.max(view.size()), Sense::hover());
            let clip = ui.clip_rect();
            let visuals = ui.visuals().clone();
            let line = Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
            let painter = ui.painter().clone();
            let font = FontId::proportional(14.0);
            let (left, top) = (whole.left() + numbers, whole.top() + HEADER);
            let first = ((view.top()) / ROW) as usize;
            let last = ((view.bottom() / ROW) as usize + 1).min(sheet.rows.len());
            let column_at = |x: f32| edges.partition_point(|e| *e <= x).saturating_sub(1);
            let from = column_at(view.left());
            let to = (column_at(view.right()) + 1).min(edges.len().saturating_sub(1));

            let body = Rect::from_min_max(clip.min + vec2(numbers, HEADER), clip.max);
            let response = ui.interact(body, ui.id().with("cells"), Sense::click_and_drag());
            let cell_at = |p: Pos2| (((p.y - top) / ROW).max(0.0) as usize, column_at(p.x - left));
            if let Some(cell) = response.interact_pointer_pos().map(cell_at).filter(|(r, c)| *r < sheet.rows.len() && *c + 1 < edges.len()) {
                let start = selection.filter(|_| response.dragged() && !response.drag_started()).map_or(cell, |(start, _)| start);
                *selection = Some((start, cell));
            }
            let inside = painter.with_clip_rect(body);
            for row in first..last {
                let y = top + row as f32 * ROW;
                for column in from..to {
                    let place = Rect::from_min_max(pos2(left + edges[column], y), pos2(left + edges[column + 1], y + ROW));
                    let chosen = selection.is_some_and(|(a, b)| (a.0.min(b.0)..=a.0.max(b.0)).contains(&row) && (a.1.min(b.1)..=a.1.max(b.1)).contains(&column));
                    if chosen {
                        inside.rect_filled(place, 0.0, ACCENT.gamma_multiply(0.3));
                    }
                    inside.rect_stroke(place, 0.0, line, StrokeKind::Middle);
                    let Some(cell) = sheet.rows[row].get(column).filter(|c| !matches!(c, Cell::Empty)) else { continue };
                    let text: String = cell.text().lines().next().unwrap_or_default().chars().take(120).collect();
                    let (at, align) = match cell {
                        Cell::Text(_) => (place.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER),
                        _ => (place.right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER),
                    };
                    inside.with_clip_rect(place.intersect(body)).text(at, align, text, font.clone(), visuals.text_color());
                }
            }
            // Tên cột và số dòng luôn nằm ở mép.
            let fill = visuals.widgets.noninteractive.weak_bg_fill;
            let head = painter.with_clip_rect(Rect::from_min_max(pos2(clip.left() + numbers, clip.top()), pos2(clip.right(), clip.top() + HEADER)).intersect(clip));
            for column in from..to {
                let place = Rect::from_min_max(pos2(left + edges[column], clip.top()), pos2(left + edges[column + 1], clip.top() + HEADER));
                head.rect(place, 0.0, fill, line, StrokeKind::Middle);
                head.text(place.center(), Align2::CENTER_CENTER, column_name(column), font.clone(), visuals.weak_text_color());
            }
            let side = painter.with_clip_rect(Rect::from_min_max(pos2(clip.left(), clip.top() + HEADER), pos2(clip.left() + numbers, clip.bottom())).intersect(clip));
            for row in first..last {
                let place = Rect::from_min_size(pos2(clip.left(), top + row as f32 * ROW), vec2(numbers, ROW));
                side.rect(place, 0.0, fill, line, StrokeKind::Middle);
                side.text(place.center(), Align2::CENTER_CENTER, (row + 1).to_string(), font.clone(), visuals.weak_text_color());
            }
            painter.rect_filled(Rect::from_min_size(clip.min, vec2(numbers, HEADER)), 0.0, fill);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_names() {
        assert_eq!([0, 25, 26, 701, 702].map(column_name), ["A", "Z", "AA", "ZZ", "AAA"]);
    }

    #[test]
    fn copied_cells_paste_into_a_spreadsheet() {
        let cell = |t: &str| Cell::Text(t.into());
        let sheet = Sheet { name: "x".into(), rows: vec![vec![cell("a"), cell("b\tb")], vec![cell("c")]] };
        let mut view = TableView::new(Arc::new(vec![sheet]));
        assert_eq!(view.copied(), "a\tb b\r\nc\t");
        view.selection = Some(((1, 0), (0, 0)));
        assert_eq!(view.copied(), "a\r\nc");
    }
}
