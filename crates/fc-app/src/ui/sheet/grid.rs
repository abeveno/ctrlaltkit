//! Lưới ô: chỉ đọc và vẽ những ô đang thấy, nên bảng hàng triệu dòng vẫn cuộn nhẹ.

use std::collections::HashMap;
use std::ops::RangeInclusive;

use eframe::egui::{self, Align2, Color32, CursorIcon, FontFamily, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use fc_csv::{Document, Finder, Meaning, Shape, letters};

use crate::ui::viewer::scroll::{BAR, Scroller};
use crate::ui::{ACCENT, fonts};

const ROW: f32 = 24.0;
const LETTERS: f32 = 20.0;
const NARROWEST: f32 = 28.0;

/// Vị trí trên lưới: dòng 0 là dòng tên cột khi bảng có tên cột.
pub type Place = (usize, usize);

pub struct Grid {
    /// Các dòng thoả bộ lọc; `None` là tất cả.
    pub visible: Option<Vec<usize>>,
    pub anchor: Place,
    pub cursor: Place,
    /// Số cột luôn đứng yên ở mép trái.
    pub frozen: usize,
    widths: HashMap<u32, f32>,
    shapes: HashMap<u32, Shape>,
    scroller: Scroller,
    left: f32,
    reveal: bool,
    resizing: Option<(usize, f32, f32)>,
    /// Đang kéo để chọn: cả cột, cả dòng hay từng ô.
    dragging: Option<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Cells,
    Columns,
    Rows,
}

#[derive(Default)]
pub struct Shown {
    /// Chỗ của ô đang đứng, để đặt ô nhập lên trên.
    pub cell: Option<Rect>,
    pub edit: bool,
    pub clicked: bool,
    /// Bấm nút lọc của cột này; nút nằm ở đây.
    pub filter: Option<(usize, Pos2)>,
    pub texts: Vec<String>,
    /// Phần nhận menu chuột phải.
    pub response: Option<egui::Response>,
}

fn width_of(text: &str) -> f32 {
    text.lines().next().unwrap_or_default().chars().take(80).map(|c| if c as u32 >= 0x1100 && !('\u{1e00}'..='\u{2fff}').contains(&c) { 15.0 } else { 7.8 }).sum()
}

impl Grid {
    pub fn new(document: &Document) -> Grid {
        let mut grid = Grid {
            visible: None,
            anchor: (0, 0),
            cursor: (0, 0),
            frozen: 0,
            widths: HashMap::new(),
            shapes: HashMap::new(),
            scroller: Scroller::default(),
            left: 0.0,
            reveal: false,
            resizing: None,
            dragging: None,
        };
        grid.measure(document, 0..document.columns());
        grid
    }

    /// Đặt độ rộng theo nội dung.
    pub fn measure(&mut self, document: &Document, columns: impl Iterator<Item = usize> + Clone) {
        let step = (document.rows() / 200).max(1);
        let rows: Vec<_> = (0..document.rows().min(100)).chain((100..document.rows()).step_by(step)).map(|r| document.row(r)).collect();
        for column in columns {
            let Some(id) = document.column_id(column) else { continue };
            let widest = rows.iter().enumerate().map(|(index, row)| width_of(&row[column]) + if index == 0 && document.header { 20.0 } else { 0.0 }).fold(0.0, f32::max);
            self.widths.insert(id, (widest + 16.0).clamp(56.0, 340.0));
        }
    }

    pub fn forget_shapes(&mut self) {
        self.shapes.clear();
    }

    fn width(&self, document: &Document, column: usize) -> f32 {
        document.column_id(column).and_then(|id| self.widths.get(&id)).copied().unwrap_or(110.0)
    }

    pub fn count(&self, document: &Document) -> usize {
        self.visible.as_ref().map_or(document.rows(), |v| v.len() + document.first_row())
    }

    /// Dòng của bảng ở vị trí này.
    pub fn row(&self, document: &Document, place: usize) -> usize {
        match &self.visible {
            Some(rows) if place >= document.first_row() => rows.get(place - document.first_row()).copied().unwrap_or(usize::MAX),
            _ => place,
        }
    }

    /// Vị trí trên lưới của dòng này, nếu bộ lọc không giấu nó.
    pub fn place_of(&self, document: &Document, row: usize) -> Option<usize> {
        match &self.visible {
            Some(rows) if row >= document.first_row() => rows.binary_search(&row).ok().map(|p| p + document.first_row()),
            _ => Some(row),
        }
    }

    pub fn selected(&self) -> (RangeInclusive<usize>, RangeInclusive<usize>) {
        let (a, b) = (self.anchor, self.cursor);
        (a.0.min(b.0)..=a.0.max(b.0), a.1.min(b.1)..=a.1.max(b.1))
    }

    /// Các dòng của bảng đang được chọn, xếp tăng dần.
    pub fn rows(&self, document: &Document) -> Vec<usize> {
        self.selected().0.map(|p| self.row(document, p)).filter(|r| *r < document.rows()).collect()
    }

    pub fn columns(&self, document: &Document) -> Vec<usize> {
        self.selected().1.filter(|c| *c < document.columns()).collect()
    }

    pub fn is_single(&self) -> bool {
        self.anchor == self.cursor
    }

    pub fn go(&mut self, place: Place, extend: bool) {
        self.cursor = place;
        if !extend {
            self.anchor = place;
        }
        self.reveal = true;
    }

    /// Kéo con trỏ về trong bảng sau khi bảng đổi kích thước.
    pub fn clamp(&mut self, document: &Document) {
        let last = (self.count(document).saturating_sub(1), document.columns().saturating_sub(1));
        for place in [&mut self.anchor, &mut self.cursor] {
            *place = (place.0.min(last.0), place.1.min(last.1));
        }
        self.frozen = self.frozen.min(document.columns().saturating_sub(1));
    }

    pub fn page(&self, height: f32) -> usize {
        ((height / ROW) as usize).saturating_sub(3).max(1)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, document: &Document, highlight: Option<&Finder>, filtered: &[u32]) -> Shown {
        let mut shown = Shown::default();
        let whole = ui.available_rect_before_wrap();
        ui.allocate_rect(whole, Sense::hover());
        let (rows, columns) = (self.count(document), document.columns());
        let pinned = document.first_row();
        let numbers = 18.0 + document.rows().max(99).to_string().len() as f32 * 8.0;
        let head = LETTERS + if pinned > 0 { ROW + 2.0 } else { 0.0 };
        let edges: Vec<f32> = std::iter::once(0.0)
            .chain((0..columns).scan(0.0, |edge, c| {
                *edge += self.width(document, c);
                Some(*edge)
            }))
            .collect();
        let still = edges[self.frozen.min(columns)];
        let body = Rect::from_min_max(whole.min + vec2(numbers, head), whole.max - vec2(BAR, BAR));
        let most_left = (edges[columns] + 40.0 - body.width()).max(0.0);

        // Cuộn ngang bằng con lăn nghiêng, Shift + lăn, hoặc thanh cuộn ở đáy.
        if ui.rect_contains_pointer(whole) {
            self.left -= ui.input(|i| i.smooth_scroll_delta.x);
        }
        let track = Rect::from_min_max(pos2(body.left(), body.bottom()), pos2(body.right(), whole.bottom()));
        if most_left > 0.0 {
            let bar = ui.interact(track, ui.id().with("across"), Sense::click_and_drag());
            let length = (body.width() / (edges[columns] + 40.0) * track.width()).clamp(24.0, track.width());
            let room = (track.width() - length).max(1.0);
            if let Some(at) = bar.interact_pointer_pos() {
                self.left = ((at.x - track.left() - length / 2.0) / room).clamp(0.0, 1.0) * most_left;
            }
            let x = track.left() + (self.left.clamp(0.0, most_left) / most_left) * room;
            let color = ui.style().interact(&bar).fg_stroke.color.gamma_multiply(0.45);
            ui.painter().rect_filled(Rect::from_min_max(pos2(x, track.top() + 2.0), pos2(x + length, track.bottom() - 2.0)), 4.0, color);
        }
        let fits = (body.height() / ROW) as usize;
        if std::mem::take(&mut self.reveal) {
            if self.cursor.0 >= pinned {
                let row = (self.cursor.0 - pinned) as f64;
                if row < self.scroller.top {
                    self.scroller.top = row;
                } else if row > self.scroller.top + fits as f64 - 1.0 {
                    self.scroller.top = row - fits as f64 + 1.0;
                }
            }
            let column = self.cursor.1;
            if column >= self.frozen && column < columns {
                let room = body.width() - still;
                self.left = self.left.max(edges[column + 1] - still - room).min(edges[column] - still);
            }
        }
        self.left = self.left.clamp(0.0, most_left);
        let area = Rect::from_min_max(body.min, pos2(whole.right(), body.bottom()));
        let visible = self.scroller.show(ui, area, (rows - pinned) as u64, ROW, false);
        let top = self.scroller.top as usize;

        let frozen = self.frozen;
        let left = self.left;
        // Mép trái của một cột trên màn hình; cột đứng yên không theo cuộn ngang.
        let x_of = |column: usize| body.left() + edges[column] - if column < frozen { 0.0 } else { left };
        let column_at = |x: f32| {
            let x = x - body.left();
            let x = if x < still { x } else { x + left };
            edges.partition_point(|e| *e <= x).saturating_sub(1).min(columns.saturating_sub(1))
        };
        let row_at = |y: f32| if pinned > 0 && y < body.top() { 0 } else { (((y - body.top()) / ROW).floor().max(0.0) as usize + top + pinned).min(rows.saturating_sub(1)) };
        let first = edges.partition_point(|e| *e <= left + still).saturating_sub(1).max(frozen);
        let last = (edges.partition_point(|e| *e < left + body.width()) + 1).min(columns);
        let columns_shown: Vec<usize> = (first..last).chain(0..frozen.min(columns)).collect();

        let visuals = ui.visuals().clone();
        let line = Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color);
        let fill = visuals.widgets.noninteractive.weak_bg_fill;
        let font = FontId::proportional(14.0);
        let strong = FontId::new(14.0, fonts::bold());
        let (chosen_rows, chosen_columns) = self.selected();
        let painter = ui.painter().with_clip_rect(whole);

        // Kéo thả, bấm: xét trước khi vẽ để ô vừa bấm sáng lên ngay.
        let cells = Rect::from_min_max(pos2(body.left(), body.top() - if pinned > 0 { ROW + 2.0 } else { 0.0 }), body.max);
        let response = ui.interact(cells, ui.id().with("cells"), Sense::click_and_drag());
        let names = Rect::from_min_max(pos2(body.left(), whole.top()), pos2(body.right(), whole.top() + LETTERS));
        let name_response = ui.interact(names, ui.id().with("names"), Sense::click_and_drag());
        let side = Rect::from_min_max(pos2(whole.left(), cells.top()), pos2(body.left(), body.bottom()));
        let side_response = ui.interact(side, ui.id().with("numbers"), Sense::click_and_drag());
        let corner = ui.interact(Rect::from_min_max(whole.min, pos2(body.left(), whole.top() + LETTERS)), ui.id().with("corner"), Sense::click());
        let extend = ui.input(|i| i.modifiers.shift);
        let (right, started) = ui.input(|i| (i.pointer.secondary_pressed(), i.pointer.any_pressed()));
        if rows > 0 && columns > 0 {
            // Mép phải của cột: kéo để đổi độ rộng.
            let near = |p: Pos2| columns_shown.iter().copied().find(|c| (x_of(*c + 1) - p.x).abs() < 5.0 && (*c < frozen || p.x >= body.left() + still));
            if let Some(hover) = name_response.hover_pos().filter(|_| self.dragging.is_none()) {
                if near(hover).is_some() || self.resizing.is_some() {
                    ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
            }
            if let Some(at) = name_response.interact_pointer_pos() {
                if name_response.double_clicked() {
                    if let Some(column) = near(at) {
                        self.measure(document, std::iter::once(column));
                    }
                } else if started && !right {
                    if let Some(column) = near(at) {
                        self.resizing = Some((column, at.x, self.width(document, column)));
                    }
                }
                if let Some((column, from, width)) = self.resizing {
                    if let Some(id) = document.column_id(column) {
                        self.widths.insert(id, (width + at.x - from).max(NARROWEST));
                    }
                }
            }
            for (response, part) in [(&response, Part::Cells), (&name_response, Part::Columns), (&side_response, Part::Rows)] {
                let Some(at) = response.interact_pointer_pos().filter(|_| self.resizing.is_none()) else { continue };
                let place = (row_at(at.y), column_at(at.x));
                let (rows_all, columns_all) = (rows - 1, columns - 1);
                if started {
                    shown.clicked = true;
                    let inside = match part {
                        Part::Cells => chosen_rows.contains(&place.0) && chosen_columns.contains(&place.1),
                        Part::Columns => chosen_columns.contains(&place.1) && *chosen_rows.start() == 0 && *chosen_rows.end() == rows_all,
                        Part::Rows => chosen_rows.contains(&place.0) && *chosen_columns.start() == 0 && *chosen_columns.end() == columns_all,
                    };
                    // Bấm phải vào vùng đang chọn thì giữ nguyên vùng đó.
                    if right && inside {
                        continue;
                    }
                    self.dragging = (!right).then_some(part);
                    match part {
                        Part::Cells => {
                            self.cursor = place;
                            if !extend || right {
                                self.anchor = place;
                            }
                        }
                        Part::Columns => {
                            self.cursor = (rows_all, place.1);
                            self.anchor = (0, if extend && !right { self.anchor.1 } else { place.1 });
                        }
                        Part::Rows => {
                            self.cursor = (place.0, columns_all);
                            self.anchor = (if extend && !right { self.anchor.0 } else { place.0 }, 0);
                        }
                    }
                } else if self.dragging == Some(part) {
                    let moved = match part {
                        Part::Cells => place,
                        Part::Columns => (rows_all, place.1),
                        Part::Rows => (place.0, columns_all),
                    };
                    if moved != self.cursor {
                        self.cursor = moved;
                    }
                    // Kéo ra ngoài mép thì bảng cuộn theo.
                    if part != Part::Columns {
                        let by = if at.y > body.bottom() { 1.0 } else if at.y < body.top() - ROW { -1.0 } else { 0.0 };
                        self.scroller.top = (self.scroller.top + by).max(0.0);
                    }
                    if part != Part::Rows {
                        self.left += if at.x > body.right() { 20.0 } else if at.x < body.left() { -20.0 } else { 0.0 };
                    }
                    ui.ctx().request_repaint();
                }
            }
            if corner.clicked() {
                (self.anchor, self.cursor) = ((0, 0), (rows - 1, columns - 1));
                shown.clicked = true;
            }
        }
        if !ui.input(|i| i.pointer.any_down()) {
            (self.resizing, self.dragging) = (None, None);
        }
        shown.edit = response.double_clicked();
        let (chosen_rows, chosen_columns) = self.selected();

        for column in &columns_shown {
            if let Some(id) = document.column_id(*column) {
                self.shapes.entry(id).or_insert_with(|| document.shape(*column));
            }
        }
        let numeric = |column: usize| document.column_id(column).and_then(|id| self.shapes.get(&id)).is_some_and(|s| s.meaning == Meaning::Number);
        // Cột đứng yên vẽ sau cùng, đè lên các cột đang cuộn phía dưới.
        let clip_of = |column: usize, band: Rect| if column < frozen { band } else { band.with_min_x(band.left() + still) };
        let places: Vec<usize> = (0..pinned).chain((pinned + top)..(pinned + top + visible).min(rows)).collect();
        let contents: Vec<_> = places.iter().map(|p| document.row(self.row(document, *p))).collect();
        for (place, cells) in places.iter().zip(&contents) {
            let header = *place < pinned;
            let y = if header { whole.top() + LETTERS } else { body.top() + (*place - pinned - top) as f32 * ROW };
            let band = Rect::from_min_max(pos2(body.left(), y), pos2(body.right(), (y + ROW).min(body.bottom())));
            if band.height() <= 0.0 {
                continue;
            }
            for column in &columns_shown {
                let cell = Rect::from_min_max(pos2(x_of(*column), y), pos2(x_of(*column + 1), y + ROW));
                let clip = clip_of(*column, band).intersect(whole);
                let inside = painter.with_clip_rect(clip);
                if *column < frozen || header {
                    inside.rect_filled(cell, 0.0, if header { fill } else { visuals.extreme_bg_color });
                }
                let text = &cells[*column];
                if highlight.is_some_and(|f| !text.is_empty() && f.matches(text)) {
                    inside.rect_filled(cell, 0.0, Color32::from_rgb(0xff, 0xc8, 0x3d).gamma_multiply(0.28));
                }
                if chosen_rows.contains(place) && chosen_columns.contains(column) && !self.is_single() {
                    inside.rect_filled(cell, 0.0, ACCENT.gamma_multiply(0.28));
                }
                inside.rect_stroke(cell, 0.0, line, StrokeKind::Middle);
                let narrow = if header { cell.with_max_x(cell.right() - 20.0) } else { cell };
                if !text.is_empty() {
                    let mut short: String = text.chars().take(160).collect();
                    if short.contains(['\n', '\r']) {
                        short = short.replace("\r\n", " ⏎ ").replace(['\n', '\r'], " ⏎ ");
                    }
                    let (at, align) = if numeric(*column) && !header { (cell.right_center() - vec2(6.0, 0.0), Align2::RIGHT_CENTER) } else { (cell.left_center() + vec2(6.0, 0.0), Align2::LEFT_CENTER) };
                    inside.with_clip_rect(narrow.shrink2(vec2(2.0, 0.0)).intersect(clip)).text(at, align, &short, if header { strong.clone() } else { font.clone() }, visuals.text_color());
                    shown.texts.push(short);
                }
                if header {
                    let button = Rect::from_min_max(pos2(cell.right() - 20.0, cell.top()), cell.max);
                    let touch = button.intersect(clip);
                    let on = document.column_id(*column).is_some_and(|id| filtered.contains(&id));
                    let hovered = touch.is_positive() && ui.rect_contains_pointer(touch);
                    if hovered && ui.input(|i| i.pointer.primary_clicked()) {
                        shown.filter = Some((*column, button.left_bottom()));
                    }
                    let color = if on { ACCENT } else if hovered { visuals.strong_text_color() } else { visuals.weak_text_color() };
                    inside.text(button.center(), Align2::CENTER_CENTER, if on { "▼" } else { "⏷" }, FontId::new(11.0, FontFamily::Proportional), color);
                }
                if *place == self.cursor.0 && *column == self.cursor.1 {
                    inside.rect_stroke(cell, 0.0, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
                    shown.cell = Some(cell.intersect(clip)).filter(Rect::is_positive);
                }
            }
            // Số dòng như trong bảng gốc, kể cả khi đang lọc.
            let number = Rect::from_min_max(pos2(whole.left(), y), pos2(body.left(), y + ROW));
            let side = painter.with_clip_rect(number.intersect(Rect::from_min_max(whole.min, body.max)));
            let on = chosen_rows.contains(place);
            side.rect(number, 0.0, if on { ACCENT.gamma_multiply(0.3) } else { fill }, line, StrokeKind::Middle);
            side.text(number.center(), Align2::CENTER_CENTER, (self.row(document, *place) + 1).to_string(), FontId::proportional(12.0), visuals.weak_text_color());
        }
        if pinned > 0 {
            let y = body.top() - 1.0;
            painter.hline(whole.left()..=body.right(), y, Stroke::new(2.0, visuals.widgets.noninteractive.fg_stroke.color.gamma_multiply(0.4)));
        }
        for column in &columns_shown {
            let place = Rect::from_min_max(pos2(x_of(*column), whole.top()), pos2(x_of(*column + 1), whole.top() + LETTERS));
            let inside = painter.with_clip_rect(clip_of(*column, names));
            inside.rect(place, 0.0, fill, line, StrokeKind::Middle);
            if chosen_columns.contains(column) {
                inside.rect_filled(place, 0.0, ACCENT.gamma_multiply(0.3));
            }
            inside.text(place.center(), Align2::CENTER_CENTER, letters(*column), FontId::proportional(12.0), visuals.weak_text_color());
        }
        if frozen > 0 {
            painter.vline(body.left() + still, whole.top()..=body.bottom(), Stroke::new(2.0, visuals.widgets.noninteractive.fg_stroke.color.gamma_multiply(0.4)));
        }
        painter.rect(Rect::from_min_max(whole.min, pos2(body.left(), whole.top() + LETTERS)), 0.0, fill, line, StrokeKind::Middle);
        shown.response = Some(response | name_response | side_response);
        shown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filtered_rows_keep_their_place() {
        let document = Document::from_bytes(b"ten,so\na,1\nb,2\nc,3\nd,4\n".to_vec(), None, None);
        let mut grid = Grid::new(&document);
        assert_eq!((grid.count(&document), grid.row(&document, 3), grid.place_of(&document, 3)), (5, 3, Some(3)));
        grid.visible = Some(vec![2, 4]);
        assert_eq!((grid.count(&document), grid.row(&document, 0), grid.row(&document, 2)), (3, 0, 4));
        assert_eq!((grid.place_of(&document, 4), grid.place_of(&document, 3)), (Some(2), None));
        grid.anchor = (9, 9);
        grid.clamp(&document);
        assert_eq!(grid.anchor, (2, 1));
        assert_eq!(grid.rows(&document), [0, 2, 4]);
        assert_eq!(grid.columns(&document), [0, 1]);
    }
}
