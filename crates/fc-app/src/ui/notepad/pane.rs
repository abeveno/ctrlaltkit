//! Khung soạn thảo: vẽ chữ trên lưới ô đều nhau và nhận chuột.

use std::ops::Range;
use std::time::Duration;

use eframe::egui::{self, Align2, Color32, FontFamily, FontId, PointerButton, Pos2, Rect, Stroke, pos2, vec2};
use fc_text::{Caret, Change, Document, Finder, Painter, Row, Rows, cells};

use super::Look;
use super::theme::Theme;
use crate::ui::fonts::fixed_bold;
use crate::ui::viewer::scroll::{BAR, Scroller};

/// Bề rộng cột dấu trang và cột gấp dòng.
const MARKS: f32 = 16.0;
const FOLDS: f32 = 14.0;
const MAP: f32 = 96.0;
/// Thời gian tô màu cho mỗi khung hình.
const BUDGET: Duration = Duration::from_millis(6);

#[derive(Clone, PartialEq)]
enum Drag {
    Text,
    Words(Range<usize>),
    Lines(usize),
    /// Chọn theo cột, từ hàng và ô này.
    Block((usize, usize)),
}

pub struct Pane {
    pub rows: Rows,
    pub scroller: Scroller,
    /// Ô đầu tiên được thấy khi không tự xuống dòng.
    left: usize,
    widest: usize,
    drag: Option<Drag>,
    /// Số hàng và số ô thấy được ở lần vẽ trước.
    visible: (usize, usize),
    /// Hai góc của vùng chọn theo cột, để kéo dài bằng phím.
    block: Option<((usize, usize), (usize, usize))>,
    /// Chữ bộ gõ đang soạn, chưa vào văn bản.
    pub composing: String,
    /// Chỗ hiện gợi ý: góc dưới của con trỏ.
    pub caret_at: Option<Pos2>,
}

pub struct Scenery<'a> {
    pub look: &'a Look,
    pub theme: &'a Theme,
    pub painter: &'a mut Painter,
    pub finder: Option<&'a Finder>,
    pub active: bool,
}

#[derive(Default)]
pub struct Shown {
    /// Vừa được bấm vào.
    pub touched: bool,
    pub menu: Option<Pos2>,
    pub zoom: f32,
    /// Ctrl + bấm vào địa chỉ web.
    pub link: Option<String>,
    /// Chữ đang hiện cần thêm font.
    pub texts: Vec<String>,
}

impl Pane {
    pub fn new(document: &Document, look: &Look) -> Pane {
        Pane { rows: Rows::new(document, 0, look.tab), scroller: Scroller::default(), left: 0, widest: 0, drag: None, visible: (30, 80), block: None, composing: String::new(), caret_at: None }
    }

    pub fn follow(&mut self, document: &Document, changes: &[Change]) {
        self.rows.follow(document, changes);
        if !changes.is_empty() {
            self.block = None;
        }
    }

    pub fn page(&self) -> isize {
        self.visible.0.saturating_sub(2).max(1) as isize
    }

    /// Đưa con trỏ chính vào khung nhìn.
    pub fn reveal(&mut self, document: &Document) {
        self.rows.reveal(document.line_of(document.caret().head));
        let (row, cell) = self.rows.place(document, document.caret().head);
        let (top, visible) = (self.scroller.top as usize, self.visible.0.max(3));
        if row < top || row + 2 > top + visible {
            let far = row + visible < top || row > top + visible * 2;
            self.scroller.top = if far { row.saturating_sub(visible / 3) } else if row < top { row } else { row + 2 - visible } as f64;
        }
        if cell < self.left {
            self.left = cell.saturating_sub(8);
        } else if cell + 2 > self.left + self.visible.1 {
            self.left = cell + 10 - self.visible.1.min(cell + 10);
        }
    }

    /// Kéo dài vùng chọn theo cột bằng phím mũi tên.
    pub fn stretch_block(&mut self, document: &mut Document, down: isize, across: isize) {
        let caret = document.caret();
        let (from, to) = self.block.unwrap_or_else(|| (self.rows.place(document, caret.anchor), self.rows.place(document, caret.head)));
        let to = (to.0.saturating_add_signed(down).min(self.rows.total() - 1), to.1.saturating_add_signed(across));
        self.take_block(document, from, to);
    }

    fn take_block(&mut self, document: &mut Document, from: (usize, usize), to: (usize, usize)) {
        let carets = self.rows.block(document, from, to);
        document.set_carets(carets);
        self.block = Some((from, to));
    }

    pub fn show(&mut self, ui: &mut egui::Ui, area: Rect, document: &mut Document, scenery: Scenery) -> Shown {
        let Scenery { look, theme, painter, finder, active } = scenery;
        let mut shown = Shown::default();
        let font = FontId::new(look.size, FontFamily::Monospace);
        let scale = ui.ctx().pixels_per_point();
        let (wide, high) = ui.fonts(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let cell = vec2((wide * scale).round().max(1.0) / scale, (high * scale * 1.12).ceil().max(1.0) / scale);
        let digits = document.lines().to_string().len().max(3);
        let gutter = if look.numbers { digits as f32 * cell.x + 8.0 } else { 0.0 } + MARKS + FOLDS;
        let map = if look.map && area.width() > 420.0 { MAP } else { 0.0 };
        let bottom = if look.wrap { 0.0 } else { BAR };
        let inner = Rect::from_min_max(pos2(area.left() + gutter, area.top()), pos2((area.right() - BAR - map).max(area.left() + gutter + cell.x * 4.0), area.bottom() - bottom));
        let columns = ((inner.width() / cell.x) as usize).max(4);
        self.rows.set_shape(document, if look.wrap { columns - 1 } else { 0 }, look.tab);
        if look.wrap {
            self.left = 0;
        }

        let response = ui.interact(Rect::from_min_max(area.min, pos2(inner.right(), inner.bottom())), ui.id().with("text"), egui::Sense::click_and_drag());
        let over = ui.input(|i| i.pointer.latest_pos()).filter(|_| response.contains_pointer() || response.dragged());
        if over.is_some_and(|p| p.x >= inner.left()) {
            let link = ui.input(|i| i.modifiers.command) && over.is_some_and(|p| link_at(document, self.at(document, inner, cell, p)).is_some());
            ui.ctx().set_cursor_icon(if link { egui::CursorIcon::PointingHand } else { egui::CursorIcon::Text });
        }
        if response.contains_pointer() {
            shown.zoom = ui.input(|i| i.zoom_delta());
            let aside = ui.input(|i| i.smooth_scroll_delta.x);
            if aside != 0.0 && !look.wrap {
                self.left = self.left.saturating_add_signed((-aside / cell.x) as isize).min(self.widest);
            }
        }
        let scroll_area = Rect::from_min_max(area.min, pos2(area.right(), area.bottom() - bottom));
        let visible = self.scroller.show(ui, scroll_area, self.rows.total() as u64, cell.y, false);
        self.visible = ((inner.height() / cell.y) as usize, columns);
        self.pointer(ui, &response, inner, cell, document, &mut shown);

        let top = self.scroller.top as usize;
        let rows: Vec<Row> = (top..(top + visible + 1).min(self.rows.total())).map(|r| self.rows.row(document, r)).collect();
        if let (Some(first), Some(last)) = (rows.first(), rows.last()) {
            if !painter.paint(document, first.line..last.line + 1, BUDGET) {
                ui.ctx().request_repaint();
            }
        }
        let ground = ui.painter_at(area);
        ground.rect_filled(area, 0.0, theme.ground);
        let canvas = ui.painter_at(inner);
        let caret = document.caret();
        let (caret_row, _) = self.rows.place(document, caret.head);
        let bold = FontId::new(font.size, fixed_bold());
        let same = same_word(document);
        let brackets = if active && caret.is_empty() { document.matching_bracket(caret.head) } else { None };
        for (index, row) in rows.iter().enumerate() {
            let y = inner.top() + index as f32 * cell.y;
            let here = top + index == caret_row;
            if here && active {
                ground.rect_filled(Rect::from_min_max(pos2(area.left(), y), pos2(inner.right(), y + cell.y)), 0.0, theme.line);
            }
            self.margin(&ground, document, row, pos2(area.left(), y), cell, gutter, here, look, theme, &font);
            let text = document.slice(row.chars.clone()).into_owned();
            if !text.is_ascii() {
                shown.texts.push(text.clone());
            }
            let places = columns_of(&text, look.tab);
            self.widest = self.widest.max(places.last().copied().unwrap_or(0));
            let x = |column: usize| inner.left() + (column as f32 - self.left as f32) * cell.x;
            let band = |from: usize, to: usize, color: Color32| {
                let (from, to) = (from.max(self.left), to.min(self.left + columns + 1));
                if from < to {
                    canvas.rect_filled(Rect::from_min_max(pos2(x(from), y), pos2(x(to), y + cell.y)), 1.0, color);
                }
            };
            let line_end = document.line_end(row.line);
            if let Some(finder) = finder {
                for found in finder.all(&text).take(500) {
                    let chars = |byte: usize| text[..byte].chars().count();
                    band(places[chars(found.start)], places[chars(found.end)], theme.found);
                }
            } else if let Some((word, whole)) = &same {
                for (byte, _) in text.match_indices(word.as_str()).take(500) {
                    let edge = |c: Option<char>| !c.is_some_and(|c| c.is_alphanumeric() || c == '_');
                    if !whole || edge(text[..byte].chars().next_back()) && edge(text[byte + word.len()..].chars().next()) {
                        let start = text[..byte].chars().count();
                        band(places[start], places[start + word.chars().count()], theme.same);
                    }
                }
            }
            for caret in document.carets().iter().filter(|c| !c.is_empty()) {
                let range = caret.range();
                if range.start <= row.chars.end && range.end > row.chars.start || range.start < row.chars.end {
                    let from = range.start.max(row.chars.start).min(row.chars.end) - row.chars.start;
                    let to = range.end.clamp(row.chars.start, row.chars.end) - row.chars.start;
                    // Chọn cả dấu xuống dòng thì tô thêm nửa ô.
                    let past = range.end > line_end && row.chars.end == line_end && range.start <= line_end;
                    if from < to || past {
                        band(places[from], places[to] + usize::from(past), theme.selection);
                    }
                }
            }
            for at in brackets.iter().flat_map(|(a, b)| [Some(*a), *b]).flatten().filter(|at| row.chars.contains(at)) {
                let column = places[at - row.chars.start];
                let color = if brackets.is_some_and(|(_, other)| other.is_some()) { theme.faint } else { theme.color(fc_text::Class::Wrong) };
                canvas.rect_stroke(Rect::from_min_size(pos2(x(column), y), cell), 1.0, Stroke::new(1.0, color), egui::StrokeKind::Inside);
            }
            self.letters(&canvas, document, row, &text, &places, pos2(x(0), y), cell, columns, look, theme, painter, &font, &bold);
        }
        self.carets(ui, &canvas, document, inner, cell, active, theme, &font);
        if look.guide > 0 && !look.wrap {
            let x = inner.left() + (look.guide as f32 - self.left as f32) * cell.x;
            canvas.vline(x, inner.y_range(), Stroke::new(1.0, theme.faint.gamma_multiply(0.35)));
        }
        if !look.wrap {
            self.sideways(ui, Rect::from_min_max(pos2(inner.left(), area.bottom() - BAR), pos2(inner.right(), area.bottom())), columns);
        }
        if map > 0.0 {
            self.map(ui, Rect::from_min_max(pos2(inner.right(), area.top()), pos2(inner.right() + map, inner.bottom())), document, painter, look, theme, visible);
        }
        shown
    }

    /// Vị trí trong văn bản dưới con trỏ chuột.
    fn at(&self, document: &Document, inner: Rect, cell: egui::Vec2, pointer: Pos2) -> usize {
        let (row, column) = self.spot(inner, cell, pointer);
        if row >= self.rows.total() { document.len() } else { self.rows.at(document, row, column) }
    }

    fn spot(&self, inner: Rect, cell: egui::Vec2, pointer: Pos2) -> (usize, usize) {
        let row = ((pointer.y - inner.top()) / cell.y).floor() as isize;
        let column = ((pointer.x - inner.left()) / cell.x).round().max(0.0) as usize;
        ((self.scroller.top as usize).saturating_add_signed(row), self.left + column)
    }

    fn pointer(&mut self, ui: &egui::Ui, response: &egui::Response, inner: Rect, cell: egui::Vec2, document: &mut Document, shown: &mut Shown) {
        let (held, pointer, pressed) = ui.input(|i| (i.modifiers, i.pointer.latest_pos(), i.pointer.primary_pressed()));
        let Some(pointer) = pointer else { return };
        let pressed = pressed && response.contains_pointer();
        let place = self.at(document, inner, cell, pointer);
        let line = document.line_of(place);
        let whole = |document: &Document, a: usize, b: usize| {
            let (start, end) = (document.line_start(a.min(b)), document.line_start(a.max(b) + 1));
            if b < a { Caret { anchor: end, head: start, column: None } } else { Caret { anchor: start, head: end, column: None } }
        };
        if pressed || response.secondary_clicked() {
            shown.touched = true;
        }
        if response.triple_clicked() && pointer.x >= inner.left() {
            document.set_carets(vec![whole(document, line, line)]);
            self.drag = Some(Drag::Lines(line));
        } else if response.double_clicked() && pointer.x >= inner.left() {
            let word = document.word_at(place);
            document.set_carets(vec![Caret { anchor: word.start, head: word.end, column: None }]);
            self.drag = Some(Drag::Words(word));
        } else if pressed {
            self.block = None;
            let edge = inner.left() - pointer.x;
            if edge > 0.0 && edge <= FOLDS {
                self.rows.toggle_fold(document, line);
            } else if edge > 0.0 && pointer.x < response.rect.left() + MARKS {
                document.toggle_mark(line);
            } else if edge > 0.0 {
                document.set_carets(vec![whole(document, line, line)]);
                self.drag = Some(Drag::Lines(line));
            } else if held.command {
                if let Some(link) = link_at(document, place) {
                    shown.link = Some(link);
                    return;
                }
                let carets = [document.carets().to_vec(), vec![Caret::at(place)]].concat();
                document.set_carets(carets);
            } else if held.alt {
                let spot = self.spot(inner, cell, pointer);
                self.take_block(document, spot, spot);
                self.drag = Some(Drag::Block(spot));
            } else {
                document.set_carets(vec![document.caret().moved(place, held.shift)]);
                self.drag = Some(Drag::Text);
            }
        } else if response.dragged_by(PointerButton::Primary) {
            // Kéo ra ngoài mép thì cuộn theo.
            let beyond = if pointer.y < inner.top() { -1.0 } else if pointer.y > inner.bottom() { 1.0 } else { 0.0 };
            if beyond != 0.0 {
                self.scroller.top = (self.scroller.top + beyond).max(0.0);
                ui.ctx().request_repaint_after(Duration::from_millis(30));
            }
            if pointer.x > inner.right() && self.left < self.widest {
                self.left += 1;
            } else if pointer.x < inner.left() {
                self.left = self.left.saturating_sub(1);
            }
            match self.drag.clone() {
                Some(Drag::Text) => document.set_carets(vec![Caret { anchor: document.caret().anchor, ..Caret::at(place) }]),
                Some(Drag::Words(first)) => {
                    let word = document.word_at(place);
                    document.set_carets(vec![if place < first.start { Caret { anchor: first.end, head: word.start.min(place), column: None } } else { Caret { anchor: first.start, head: word.end.max(first.end), column: None } }]);
                }
                Some(Drag::Lines(first)) => document.set_carets(vec![whole(document, first, line)]),
                Some(Drag::Block(from)) => {
                    let to = self.spot(inner, cell, pointer);
                    self.take_block(document, from, to);
                }
                None => {}
            }
        }
        if response.drag_stopped() {
            self.drag = None;
        }
        if response.secondary_clicked() {
            // Bấm phải ngoài vùng chọn thì đặt con trỏ tới đó trước.
            if !document.carets().iter().any(|c| c.range().contains(&place)) {
                document.set_carets(vec![Caret::at(place)]);
            }
            shown.menu = Some(pointer);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn margin(&self, painter: &egui::Painter, document: &Document, row: &Row, at: Pos2, cell: egui::Vec2, gutter: f32, here: bool, look: &Look, theme: &Theme, font: &FontId) {
        if row.part > 0 {
            return;
        }
        let middle = at.y + cell.y / 2.0;
        if document.marks().contains(&row.line) {
            painter.circle_filled(pos2(at.x + MARKS / 2.0, middle), 4.5, crate::ui::ACCENT);
        }
        if look.numbers {
            let right = at.x + gutter - FOLDS - 4.0;
            painter.text(pos2(right, at.y), Align2::RIGHT_TOP, row.line + 1, font.clone(), if here { theme.text } else { theme.faint });
        }
        let closed = self.rows.is_folded(row.line);
        if closed || self.rows.can_fold(document, row.line) {
            let center = pos2(at.x + gutter - FOLDS / 2.0, middle);
            let color = if closed { theme.text } else { theme.faint };
            let points = if closed { [vec2(-2.0, -4.0), vec2(2.5, 0.0), vec2(-2.0, 4.0)] } else { [vec2(-4.0, -2.0), vec2(0.0, 2.5), vec2(4.0, -2.0)] };
            painter.add(egui::Shape::line(points.iter().map(|p| center + *p).collect(), Stroke::new(1.3, color)));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn letters(&self, painter: &egui::Painter, document: &Document, row: &Row, text: &str, places: &[usize], at: Pos2, cell: egui::Vec2, columns: usize, look: &Look, theme: &Theme, colors: &Painter, font: &FontId, bold: &FontId) {
        let pieces = colors.line(row.line);
        let skipped = if pieces.is_empty() || row.part == 0 { 0 } else { document.slice(document.line_start(row.line)..row.chars.start).len() };
        let mut piece = 0;
        let mut run = (String::new(), 0, theme.text, false);
        let put = |run: &mut (String, usize, Color32, bool)| {
            let text = std::mem::take(&mut run.0);
            if !text.is_empty() {
                painter.text(pos2(at.x + run.1 as f32 * cell.x, at.y), Align2::LEFT_TOP, text, if run.3 { bold.clone() } else { font.clone() }, run.2);
            }
        };
        let mut next = usize::MAX;
        for (index, (byte, c)) in text.char_indices().enumerate() {
            let column = places[index];
            if column > self.left + columns {
                break;
            }
            if places[index + 1] <= self.left && !(places[index + 1] == column && !run.0.is_empty()) {
                continue;
            }
            let byte = byte + skipped;
            while pieces.get(piece).is_some_and(|p| p.range.end <= byte) {
                piece += 1;
            }
            let class = pieces.get(piece).filter(|p| p.range.contains(&byte)).map_or(fc_text::Class::Plain, |p| p.class);
            let (color, heavy) = (theme.color(class), Theme::heavy(class));
            if c == ' ' || c == '\t' {
                put(&mut run);
                if look.marks {
                    painter.text(pos2(at.x + column as f32 * cell.x, at.y), Align2::LEFT_TOP, if c == ' ' { "·" } else { "→" }, font.clone(), theme.faint.gamma_multiply(0.6));
                }
                continue;
            }
            // Dấu thanh tách rời thì ghép vào chữ đứng trước.
            if places[index + 1] == column && !run.0.is_empty() {
                run.0.push(c);
                continue;
            }
            // Ngoài bảng ASCII, bề rộng chữ có thể lệch nên vẽ riêng từng ô.
            let alone = !c.is_ascii();
            if alone || next != column || run.2 != color || run.3 != heavy {
                put(&mut run);
                run = (String::new(), column, color, heavy);
            }
            if c.is_control() {
                painter.rect_filled(Rect::from_min_size(pos2(at.x + column as f32 * cell.x, at.y + 2.0), vec2(cell.x - 1.0, cell.y - 4.0)), 2.0, theme.faint.gamma_multiply(0.5));
                continue;
            }
            run.0.push(c);
            next = if alone { usize::MAX } else { column + 1 };
        }
        put(&mut run);
        let end = places.last().copied().unwrap_or(0);
        let last = row.chars.end == document.line_end(row.line);
        if last && self.rows.is_folded(row.line) {
            let from = pos2(at.x + (end + 1) as f32 * cell.x, at.y + 2.0);
            painter.rect_filled(Rect::from_min_size(from, vec2(cell.x * 3.0, cell.y - 4.0)), 3.0, theme.faint.gamma_multiply(0.35));
            painter.text(from + vec2(cell.x * 1.5, (cell.y - 4.0) / 2.0), Align2::CENTER_CENTER, "···", font.clone(), theme.text);
        } else if last && look.marks && row.line + 1 < document.lines() {
            painter.text(pos2(at.x + end as f32 * cell.x, at.y), Align2::LEFT_TOP, "¶", font.clone(), theme.faint.gamma_multiply(0.6));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn carets(&mut self, ui: &egui::Ui, painter: &egui::Painter, document: &Document, inner: Rect, cell: egui::Vec2, active: bool, theme: &Theme, font: &FontId) {
        let top = self.scroller.top as usize;
        let main = document.caret();
        let spot = |rows: &Rows, left: usize, at: usize| {
            let (row, column) = rows.place(document, at);
            pos2(inner.left() + (column as f32 - left as f32) * cell.x, inner.top() + (row as f32 - top as f32) * cell.y)
        };
        let at = spot(&self.rows, self.left, main.head);
        self.caret_at = inner.expand(2.0).contains(at).then(|| at + vec2(0.0, cell.y));
        if active {
            // Bộ gõ cần biết chỗ để hiện danh sách chữ.
            ui.ctx().output_mut(|o| o.ime = Some(egui::output::IMEOutput { rect: inner, cursor_rect: Rect::from_min_size(at, cell) }));
        }
        // Nháy theo lúc gõ gần nhất thì con trỏ không tắt giữa lúc đang đi.
        let (now, last) = ui.input(|i| (i.time, if i.events.is_empty() && !i.pointer.any_down() { None } else { Some(i.time) }));
        let id = ui.id().with("blink");
        let since = last.unwrap_or_else(|| ui.ctx().data(|d| d.get_temp(id)).unwrap_or(0.0));
        ui.ctx().data_mut(|d| d.insert_temp(id, since));
        let phase = (now - since) % 1.06;
        if active {
            ui.ctx().request_repaint_after(Duration::from_secs_f64((if phase < 0.53 { 0.53 - phase } else { 1.06 - phase }).max(0.02)));
        }
        if !self.composing.is_empty() && active {
            let galley = painter.layout_no_wrap(self.composing.clone(), font.clone(), theme.text);
            let rect = Rect::from_min_size(at, vec2(galley.size().x, cell.y));
            painter.rect_filled(rect, 0.0, theme.selection);
            painter.galley(at, galley, theme.text);
            painter.hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(1.0, theme.text));
            return;
        }
        if active && phase >= 0.53 {
            return;
        }
        let color = if active { theme.text } else { theme.faint };
        for caret in document.carets().iter().take(5000) {
            let at = spot(&self.rows, self.left, caret.head);
            if inner.expand(1.0).contains(at) {
                painter.rect_filled(Rect::from_min_size(at, vec2(if caret.head == main.head { 2.0 } else { 1.5 }, cell.y)), 0.0, color);
            }
        }
    }

    fn sideways(&mut self, ui: &egui::Ui, track: Rect, columns: usize) {
        let whole = self.widest + 10;
        if whole <= columns {
            self.left = 0;
            return;
        }
        let most = whole - columns;
        let response = ui.interact(track, ui.id().with("sideways"), egui::Sense::click_and_drag());
        let length = (columns as f32 / whole as f32 * track.width()).clamp(24.0, track.width());
        let room = (track.width() - length).max(1.0);
        if let Some(at) = response.interact_pointer_pos() {
            self.left = (((at.x - track.left() - length / 2.0) / room).clamp(0.0, 1.0) * most as f32) as usize;
        }
        self.left = self.left.min(most.max(self.left.min(self.widest)));
        let x = track.left() + (self.left as f32 / most as f32).min(1.0) * room;
        let visuals = ui.style().interact(&response);
        ui.painter().rect_filled(Rect::from_min_size(pos2(x, track.top() + 2.0), vec2(length, BAR - 4.0)), 4.0, visuals.fg_stroke.color.gamma_multiply(0.45));
    }

    /// Bản đồ thu nhỏ: mỗi hàng hai điểm ảnh.
    #[allow(clippy::too_many_arguments)]
    fn map(&mut self, ui: &egui::Ui, area: Rect, document: &Document, colors: &mut Painter, look: &Look, theme: &Theme, visible: usize) {
        const HIGH: f32 = 2.0;
        let (total, room) = (self.rows.total(), (area.height() / HIGH) as usize);
        let most = total.saturating_sub(visible);
        let top = self.scroller.top as usize;
        let first = if total <= room || most == 0 { 0 } else { (top.min(most) as f64 / most as f64 * (total - room) as f64) as usize };
        let painter = ui.painter_at(area);
        painter.vline(area.left(), area.y_range(), Stroke::new(1.0, theme.faint.gamma_multiply(0.25)));
        let rows: Vec<Row> = (first..(first + room).min(total)).map(|r| self.rows.row(document, r)).collect();
        if let (Some(start), Some(end)) = (rows.first(), rows.last()) {
            if !colors.paint(document, start.line..end.line + 1, BUDGET) {
                ui.ctx().request_repaint();
            }
        }
        for (index, row) in rows.iter().enumerate() {
            let text = document.slice(row.chars.start..row.chars.end.min(row.chars.start + 120)).into_owned();
            let places = columns_of(&text, look.tab);
            let y = area.top() + index as f32 * HIGH;
            let mut start: Option<(usize, Color32)> = None;
            let bar = |from: usize, to: usize, color: Color32| {
                let x = |column: usize| (area.left() + 4.0 + column as f32 * 0.9).min(area.right());
                painter.rect_filled(Rect::from_min_max(pos2(x(from), y), pos2(x(to), y + HIGH - 0.5)), 0.0, color.gamma_multiply(0.7));
            };
            let pieces = if row.part == 0 { colors.line(row.line) } else { &[] };
            let mut piece = 0;
            for (at, (byte, c)) in text.char_indices().enumerate() {
                while pieces.get(piece).is_some_and(|p| p.range.end <= byte) {
                    piece += 1;
                }
                let color = (!c.is_whitespace()).then(|| theme.color(pieces.get(piece).map_or(fc_text::Class::Plain, |p| p.class)));
                if start.map(|(_, c)| c) != color {
                    if let Some((from, color)) = start {
                        bar(from, places[at], color);
                    }
                    start = color.map(|c| (places[at], c));
                }
            }
            if let Some((from, color)) = start {
                bar(from, places.last().copied().unwrap_or(0), color);
            }
        }
        let window = Rect::from_min_size(pos2(area.left(), area.top() + top.saturating_sub(first) as f32 * HIGH), vec2(area.width(), visible as f32 * HIGH));
        painter.rect_filled(window, 0.0, theme.faint.gamma_multiply(0.2));
        let response = ui.interact(area, ui.id().with("map"), egui::Sense::click_and_drag());
        if let Some(at) = response.interact_pointer_pos() {
            let row = first + ((at.y - area.top()).max(0.0) / HIGH) as usize;
            self.scroller.top = row.saturating_sub(visible / 2) as f64;
        }
    }
}

/// Cột bắt đầu của từng ký tự, và cột ngay sau ký tự cuối.
fn columns_of(text: &str, tab: usize) -> Vec<usize> {
    let mut places = Vec::with_capacity(text.len() + 1);
    let mut column = 0;
    for c in text.chars() {
        places.push(column);
        column += cells(c, column, tab);
    }
    places.push(column);
    places
}

/// Từ đang chọn hay đang đứng, để tô các chỗ giống nó. `true`: chỉ tính trọn từ.
fn same_word(document: &Document) -> Option<(String, bool)> {
    let caret = document.caret();
    if document.carets().len() > 1 {
        return None;
    }
    let chosen = !caret.is_empty();
    let range = if chosen { caret.range() } else { document.word_at(caret.head) };
    if range.len() > 200 {
        return None;
    }
    let word = document.slice(range).into_owned();
    let usable = if chosen { !word.contains('\n') && !word.trim().is_empty() } else { word.chars().count() > 1 && word.chars().all(|c| c.is_alphanumeric() || c == '_') };
    usable.then_some((word, !chosen))
}

/// Địa chỉ web ở chỗ này.
pub fn link_at(document: &Document, place: usize) -> Option<String> {
    let line = document.line_of(place);
    let start = document.line_start(line);
    let from = start.max(place.saturating_sub(2000));
    let text: Vec<char> = document.slice(from..document.line_end(line).min(place + 2000)).chars().collect();
    let here = place - from;
    let stops = |c: &char| c.is_whitespace() || "\"'<>()[]{}|`".contains(*c);
    if text.get(here).is_none_or(stops) {
        return None;
    }
    let begin = text[..here].iter().rposition(stops).map_or(0, |at| at + 1);
    let end = text[here..].iter().position(stops).map_or(text.len(), |at| at + here);
    let word: String = text[begin..end].iter().collect();
    Some(word.trim_end_matches(['.', ',', ';', ':']).to_owned()).filter(|w| w.starts_with("https://") || w.starts_with("http://"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_in_text() {
        let d = Document::from_text("xem (https://a.vn/b?c=1).\nfile:///x");
        assert_eq!(link_at(&d, 8).unwrap(), "https://a.vn/b?c=1");
        assert!(link_at(&d, 1).is_none() && link_at(&d, 30).is_none() && link_at(&d, d.len()).is_none());
    }

    #[test]
    fn words_like_the_one_under_the_caret() {
        let mut d = Document::from_text("abc abcd x");
        assert_eq!(same_word(&d), Some(("abc".into(), true)));
        d.set_carets(vec![Caret::at(10)]);
        assert_eq!(same_word(&d), None);
        d.set_carets(vec![Caret { anchor: 1, head: 3, column: None }]);
        assert_eq!(same_word(&d), Some(("bc".into(), false)));
    }
}
