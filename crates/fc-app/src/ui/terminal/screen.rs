//! Màn hình dòng lệnh: nhận chữ của máy chủ, vẽ, chọn chữ, và đổi phím chuột thành mã gửi đi.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{Config, Osc52, Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb};
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, PointerButton, Rect, Stroke, pos2, vec2};

use super::colors::Scheme;
use super::keys;
use crate::ui::fonts::fixed_bold;
use crate::ui::viewer::scroll::BAR;

#[derive(Clone, Default)]
struct Talk(Rc<RefCell<Vec<Event>>>);

impl EventListener for Talk {
    fn send_event(&self, event: Event) {
        self.0.borrow_mut().push(event);
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Size {
    columns: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }

    fn screen_lines(&self) -> usize {
        self.lines
    }

    fn columns(&self) -> usize {
        self.columns
    }
}

/// Điều cửa sổ cần làm sau khi màn hình nhận phím, chuột hay chữ.
pub enum Out {
    Send(Vec<u8>),
    Resize(usize, usize),
    Copied(String),
    Paste,
    Title(Option<String>),
    Bell,
    Open(String),
    Menu(egui::Pos2),
}

#[derive(Clone, Copy)]
pub struct Manners {
    pub copy_on_select: bool,
    pub right_click_pastes: bool,
}

pub struct Screen {
    term: Term<Talk>,
    talk: Talk,
    parser: Processor,
    size: Size,
    cell: egui::Vec2,
    wheel: f32,
    /// Nút chuột đang giữ mà chương trình trên máy chủ được báo.
    held: Option<u8>,
    last: Option<(usize, usize)>,
}

const PADDING: f32 = 4.0;

fn rgb(color: Rgb) -> Color32 {
    Color32::from_rgb(color.r, color.g, color.b)
}

impl Screen {
    pub fn new(history: usize) -> Screen {
        // Máy chủ không được đọc hay ghi clipboard của máy này.
        let config = Config { scrolling_history: history, osc52: Osc52::Disabled, ..Config::default() };
        let (talk, size) = (Talk::default(), Size { columns: 100, lines: 30 });
        Screen { term: Term::new(config, &size, talk.clone()), talk, parser: Processor::new(), size, cell: vec2(8.0, 16.0), wheel: 0.0, held: None, last: None }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.size.columns, self.size.lines)
    }

    /// Chữ máy chủ vừa gửi về.
    pub fn feed(&mut self, data: &[u8], scheme: &Scheme) -> Vec<Out> {
        self.parser.advance(&mut self.term, data);
        self.collect(scheme)
    }

    fn collect(&mut self, scheme: &Scheme) -> Vec<Out> {
        let events: Vec<Event> = self.talk.0.borrow_mut().drain(..).collect();
        let window = WindowSize { num_lines: self.size.lines as u16, num_cols: self.size.columns as u16, cell_width: self.cell.x as u16, cell_height: self.cell.y as u16 };
        events.into_iter().filter_map(|event| match event {
            Event::PtyWrite(text) => Some(Out::Send(text.into_bytes())),
            Event::Title(title) => Some(Out::Title(Some(title))),
            Event::ResetTitle => Some(Out::Title(None)),
            Event::Bell => Some(Out::Bell),
            Event::TextAreaSizeRequest(format) => Some(Out::Send(format(window).into_bytes())),
            Event::ColorRequest(index, format) => {
                let [r, g, b, _] = scheme.at(index).to_array();
                Some(Out::Send(format(Rgb { r, g, b }).into_bytes()))
            }
            _ => None,
        }).collect()
    }

    /// Chương trình trên máy chủ xin gom nhiều lần vẽ làm một rồi bỏ dở: tới hạn thì cứ vẽ.
    pub fn settle(&mut self, context: &egui::Context) {
        if let Some(until) = self.parser.sync_timeout().sync_timeout() {
            if until <= Instant::now() {
                self.parser.stop_sync(&mut self.term);
            } else {
                context.request_repaint_after(until - Instant::now());
            }
        }
    }

    pub fn note(&mut self, text: &str, scheme: &Scheme) {
        // Trả màu và vị trí về bình thường trước, kẻo lời nhắn lẫn vào màn hình của chương trình vừa bị ngắt.
        let text: String = text.chars().filter(|c| !c.is_control() || *c == '\n').collect();
        self.feed(format!("\x1b[?1049l\x1b[0m\x1b[?25h\r\n\x1b[36m{}\x1b[0m\r\n", text.replace('\n', "\r\n")).as_bytes(), scheme);
    }

    pub fn selected(&self) -> Option<String> {
        self.term.selection_to_string().filter(|t| !t.is_empty())
    }

    pub fn clear_selection(&mut self) {
        self.term.selection = None;
    }

    pub fn select_all(&mut self) {
        let mut selection = Selection::new(SelectionType::Lines, Point::new(self.term.topmost_line(), Column(0)), Side::Left);
        selection.update(Point::new(self.term.bottommost_line(), self.term.last_column()), Side::Right);
        self.term.selection = Some(selection);
    }

    pub fn clear_history(&mut self) {
        self.term.grid_mut().clear_history();
    }

    pub fn paste(&mut self, text: &str) -> Vec<u8> {
        self.term.scroll_display(Scroll::Bottom);
        keys::pasted(text, *self.term.mode())
    }

    /// Dán vào shell thường thì mỗi dấu xuống dòng, kể cả dấu cuối cùng hay `\r` đứng riêng, là một lệnh chạy ngay.
    pub fn runs_pasted_lines(&self, text: &str) -> bool {
        text.contains(['\r', '\n']) && !self.term.mode().contains(TermMode::BRACKETED_PASTE)
    }

    /// Tìm chữ thường, không phân biệt hoa thường nếu chữ cần tìm toàn chữ thường.
    pub fn find(&mut self, text: &str, back: bool) -> bool {
        let escaped: String = text.chars().flat_map(|c| if c.is_alphanumeric() || c == ' ' || c == '_' || !c.is_ascii() { vec![c] } else { vec!['\\', c] }).collect();
        let Ok(mut search) = RegexSearch::new(&escaped) else { return false };
        let range = self.term.selection.as_ref().and_then(|s| s.to_range(&self.term));
        let (direction, side) = if back { (Direction::Left, Side::Right) } else { (Direction::Right, Side::Left) };
        let origin = match range {
            Some(range) if back => range.start.sub(&self.term, Boundary::None, 1),
            Some(range) => range.end.add(&self.term, Boundary::None, 1),
            None => Point::new(self.term.bottommost_line(), self.term.last_column()),
        };
        let Some(found) = self.term.search_next(&mut search, origin, direction, side, None) else { return false };
        let mut selection = Selection::new(SelectionType::Simple, *found.start(), Side::Left);
        selection.update(*found.end(), Side::Right);
        self.term.selection = Some(selection);
        self.term.scroll_to_point(*found.start());
        true
    }

    /// Các dòng chữ đang hiện, cho các bài thử.
    #[cfg(test)]
    fn lines(&self) -> Vec<String> {
        (0..self.size.lines).map(|l| (0..self.size.columns).map(|c| self.term.grid()[Line(l as i32)][Column(c)].c).collect::<String>().trim_end().to_owned()).collect()
    }

    /// `active`: đang nhận phím. Con trỏ chuột và phím được đổi thành việc cho cửa sổ làm.
    pub fn show(&mut self, ui: &mut egui::Ui, area: Rect, active: bool, font_size: f32, scheme: &Scheme, manners: Manners) -> Vec<Out> {
        let font = FontId::new(font_size, FontFamily::Monospace);
        let scale = ui.ctx().pixels_per_point();
        // Ô chữ cao và rộng đúng số điểm ảnh nguyên thì các đường kẻ mới liền nhau.
        let (wide, high) = ui.fonts(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        self.cell = vec2((wide * scale).round().max(1.0) / scale, (high * scale).ceil().max(1.0) / scale);
        let inner = Rect::from_min_max(area.min + vec2(PADDING, PADDING), pos2(area.right() - BAR, area.bottom() - PADDING));
        let size = Size { columns: ((inner.width() / self.cell.x) as usize).clamp(2, 1000), lines: ((inner.height() / self.cell.y) as usize).clamp(1, 500) };
        let mut out = Vec::new();
        if size != self.size {
            self.size = size;
            self.term.resize(size);
            out.push(Out::Resize(size.columns, size.lines));
        }
        let response = ui.interact(area, ui.id().with("screen"), egui::Sense::click_and_drag()).on_hover_cursor(egui::CursorIcon::Text);
        self.pointer(ui, &response, inner, manners, &mut out);
        self.bar(ui, area);
        if active {
            self.typed(ui.ctx(), &mut out);
        }
        out.extend(self.collect(scheme));
        self.draw(ui, area, inner, active, &font, scheme);
        out
    }

    /// Ô chữ dưới con trỏ chuột, tính theo màn hình đang hiện, và nửa trái hay phải của ô.
    fn at(&self, inner: Rect, pointer: egui::Pos2) -> (usize, usize, Side) {
        let place = (pointer - inner.min) / self.cell;
        let column = (place.x.max(0.0) as usize).min(self.size.columns - 1);
        let line = (place.y.max(0.0) as usize).min(self.size.lines - 1);
        (column, line, if place.x - column as f32 > 0.5 { Side::Right } else { Side::Left })
    }

    fn point(&self, column: usize, line: usize) -> Point {
        Point::new(Line(line as i32 - self.term.grid().display_offset() as i32), Column(column))
    }

    fn pointer(&mut self, ui: &egui::Ui, response: &egui::Response, inner: Rect, manners: Manners, out: &mut Vec<Out>) {
        let (modifiers, pointer) = ui.input(|i| (i.modifiers, i.pointer.latest_pos()));
        let Some(pointer) = pointer else { return };
        let mode = *self.term.mode();
        let (column, line, side) = self.at(inner, pointer);
        // Giữ Shift thì chuột vẫn là của mình dù chương trình trên máy chủ xin nhận chuột.
        let theirs = mode.intersects(TermMode::MOUSE_MODE) && !modifiers.shift;
        if response.contains_pointer() {
            self.wheel += ui.input(|i| i.smooth_scroll_delta.y);
            let steps = (self.wheel / self.cell.y).trunc();
            self.wheel -= steps * self.cell.y;
            let steps = steps as i32;
            if steps != 0 && !modifiers.command {
                if theirs {
                    for _ in 0..steps.abs() {
                        out.extend(keys::mouse(mode, if steps > 0 { 64 } else { 65 }, column, line, true, false, modifiers).map(Out::Send));
                    }
                } else if mode.contains(TermMode::ALT_SCREEN) {
                    let key = if steps > 0 { egui::Key::ArrowUp } else { egui::Key::ArrowDown };
                    let code = keys::encode(key, egui::Modifiers::NONE, mode).unwrap_or_default();
                    out.push(Out::Send(code.repeat(steps.unsigned_abs() as usize)));
                } else {
                    self.term.scroll_display(Scroll::Delta(steps));
                }
            }
        }
        let over_bar = pointer.x > inner.right();
        if theirs {
            let buttons = [(PointerButton::Primary, 0), (PointerButton::Middle, 1), (PointerButton::Secondary, 2)];
            for (button, code) in buttons {
                let (pressed, released) = ui.input(|i| (i.pointer.button_pressed(button), i.pointer.button_released(button)));
                if pressed && response.contains_pointer() && !over_bar {
                    self.held = Some(code);
                    out.extend(keys::mouse(mode, code, column, line, true, false, modifiers).map(Out::Send));
                } else if released && self.held == Some(code) {
                    self.held = None;
                    out.extend(keys::mouse(mode, code, column, line, false, false, modifiers).map(Out::Send));
                }
            }
            let moved = self.last != Some((column, line));
            self.last = Some((column, line));
            let wanted = self.held.is_some() && mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) || mode.contains(TermMode::MOUSE_MOTION) && response.contains_pointer();
            if moved && wanted {
                out.extend(keys::mouse(mode, self.held.unwrap_or(3), column, line, true, true, modifiers).map(Out::Send));
            }
            return;
        }
        self.held = None;
        if over_bar && !response.dragged() {
            return;
        }
        let point = self.point(column, line);
        let pressed = response.contains_pointer() && ui.input(|i| i.pointer.primary_pressed());
        if response.triple_clicked() {
            self.term.selection = Some(Selection::new(SelectionType::Lines, point, side));
        } else if response.double_clicked() {
            self.term.selection = Some(Selection::new(SelectionType::Semantic, point, side));
        } else if pressed && modifiers.command {
            out.extend(self.link(point).map(Out::Open));
        } else if pressed && modifiers.shift && self.term.selection.is_some() {
            self.extend(point, side);
        } else if pressed {
            let kind = if modifiers.alt { SelectionType::Block } else { SelectionType::Simple };
            self.term.selection = Some(Selection::new(kind, point, side));
        } else if response.dragged_by(PointerButton::Primary) {
            // Kéo ra ngoài mép thì cuộn theo.
            let beyond = if pointer.y < inner.top() { 1 } else if pointer.y > inner.bottom() { -1 } else { 0 };
            if beyond != 0 {
                self.term.scroll_display(Scroll::Delta(beyond));
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
            }
            let point = self.point(column, line);
            self.extend(point, side);
        }
        let done = response.drag_stopped() || response.double_clicked() || response.triple_clicked();
        if done && manners.copy_on_select {
            out.extend(self.selected().map(Out::Copied));
        }
        if response.secondary_clicked() {
            out.push(if manners.right_click_pastes { Out::Paste } else { Out::Menu(pointer) });
        }
        if response.middle_clicked() {
            out.push(Out::Paste);
        }
    }

    fn extend(&mut self, point: Point, side: Side) {
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    /// Địa chỉ web ở chỗ này, do máy chủ gắn vào hay chỉ là chữ trên màn hình.
    fn link(&self, point: Point) -> Option<String> {
        let row = &self.term.grid()[point.line];
        let is_web = |text: &str| text.starts_with("https://") || text.starts_with("http://");
        if let Some(link) = row[point.column].hyperlink() {
            return Some(link.uri().to_owned()).filter(|l| is_web(l));
        }
        let text: Vec<char> = (0..self.size.columns).map(|c| row[Column(c)].c).collect();
        let stops = |c: &char| c.is_whitespace() || "\"'<>()[]{}|".contains(*c);
        if stops(&text[point.column.0]) {
            return None;
        }
        let start = text[..point.column.0].iter().rposition(stops).map_or(0, |at| at + 1);
        let end = text[point.column.0..].iter().position(stops).map_or(text.len(), |at| at + point.column.0);
        let word: String = text[start..end].iter().collect();
        Some(word.trim_end_matches(['.', ',', ';', ':']).to_owned()).filter(|w| is_web(w))
    }

    fn bar(&mut self, ui: &mut egui::Ui, area: Rect) {
        let history = self.term.history_size();
        if history == 0 {
            return;
        }
        let track = Rect::from_min_max(pos2(area.right() - BAR, area.top()), area.max);
        let response = ui.interact(track, ui.id().with("bar"), egui::Sense::click_and_drag());
        let length = (self.size.lines as f32 / (history + self.size.lines) as f32 * track.height()).clamp(24.0, track.height());
        let room = (track.height() - length).max(1.0);
        if let Some(at) = response.interact_pointer_pos() {
            let wanted = (1.0 - ((at.y - track.top() - length / 2.0) / room).clamp(0.0, 1.0)) * history as f32;
            self.term.scroll_display(Scroll::Delta(wanted.round() as i32 - self.term.grid().display_offset() as i32));
        }
        let y = track.top() + (1.0 - self.term.grid().display_offset() as f32 / history as f32) * room;
        let handle = Rect::from_min_size(pos2(track.left() + 2.0, y), vec2(BAR - 4.0, length));
        ui.painter().rect_filled(handle, 4.0, Color32::from_gray(128).gamma_multiply(if response.hovered() { 0.8 } else { 0.5 }));
    }

    fn typed(&mut self, context: &egui::Context, out: &mut Vec<Out>) {
        let (events, modifiers) = context.input(|i| (i.events.clone(), i.modifiers));
        let mode = *self.term.mode();
        let mut sent: Vec<u8> = Vec::new();
        for event in events {
            match event {
                egui::Event::Text(text) | egui::Event::Ime(egui::ImeEvent::Commit(text)) => {
                    if modifiers.alt && !modifiers.ctrl && text.is_ascii() {
                        sent.push(0x1b);
                    }
                    sent.extend(text.as_bytes());
                }
                // Ctrl+C: đang chọn chữ thì chép, không thì là lệnh dừng như trong mọi cửa sổ dòng lệnh.
                egui::Event::Copy => match self.selected() {
                    Some(text) => {
                        self.clear_selection();
                        out.push(Out::Copied(text));
                    }
                    None if cfg!(windows) && !modifiers.shift => sent.push(3),
                    None => {}
                },
                egui::Event::Cut if cfg!(windows) => sent.push(0x18),
                egui::Event::Key { key, pressed: true, modifiers, .. } => {
                    let page = self.size.lines as i32 - 1;
                    let scroll = match key {
                        _ if !modifiers.shift || modifiers.ctrl => None,
                        egui::Key::PageUp => Some(Scroll::Delta(page)),
                        egui::Key::PageDown => Some(Scroll::Delta(-page)),
                        egui::Key::Home => Some(Scroll::Top),
                        egui::Key::End => Some(Scroll::Bottom),
                        _ => None,
                    };
                    match scroll.filter(|_| !mode.contains(TermMode::ALT_SCREEN)) {
                        Some(scroll) => self.term.scroll_display(scroll),
                        // Ctrl+Shift+chữ là phím tắt của cửa sổ.
                        None if modifiers.ctrl && modifiers.shift && key.name().len() == 1 => {}
                        None => sent.extend(keys::encode(key, modifiers, mode).unwrap_or_default()),
                    }
                }
                _ => {}
            }
        }
        if !sent.is_empty() {
            self.term.scroll_display(Scroll::Bottom);
            self.clear_selection();
            out.push(Out::Send(sent));
        }
    }

    fn color(&self, color: Color, scheme: &Scheme) -> Color32 {
        let index = match color {
            Color::Spec(color) => return rgb(color),
            Color::Named(name) => name as usize,
            Color::Indexed(index) => index as usize,
        };
        self.term.colors()[index].map_or_else(|| scheme.at(index), rgb)
    }

    fn draw(&self, ui: &egui::Ui, area: Rect, inner: Rect, active: bool, font: &FontId, scheme: &Scheme) {
        let painter = ui.painter_at(area);
        let ground = self.color(Color::Named(NamedColor::Background), scheme);
        painter.rect_filled(area, 0.0, ground);
        let content = self.term.renderable_content();
        let bold = FontId::new(font.size, fixed_bold());
        let offset = content.display_offset as i32;
        let place = |line: i32, column: usize| inner.min + vec2(column as f32 * self.cell.x, (line + offset) as f32 * self.cell.y);
        // Gom các ô liền nhau cùng kiểu thành một mảnh chữ.
        let mut run = Run::default();
        for cell in content.display_iter {
            let point = cell.point;
            if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                continue;
            }
            let mut front = cell.fg;
            if let Color::Named(name) = front {
                // Chữ đậm thì sáng hơn, chữ mờ thì tối đi, như xterm.
                if cell.flags.contains(Flags::BOLD) && (name as usize) < 8 {
                    front = Color::Named(name.to_bright());
                }
            }
            let (mut front, mut back) = (self.color(front, scheme), self.color(cell.bg, scheme));
            if cell.flags.contains(Flags::DIM) {
                front = front.lerp_to_gamma(back, 0.4);
            }
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut front, &mut back);
            }
            if content.selection.is_some_and(|s| s.contains(point)) {
                (front, back) = (scheme.selected_text, scheme.selection);
            }
            if cell.flags.contains(Flags::HIDDEN) {
                front = back;
            }
            let wide = if cell.flags.contains(Flags::WIDE_CHAR) { 2.0 } else { 1.0 };
            let at = place(point.line.0, point.column.0);
            if back != ground {
                painter.rect_filled(Rect::from_min_size(at, vec2(self.cell.x * wide, self.cell.y)), 0.0, back);
            }
            let heavy = cell.flags.contains(Flags::BOLD);
            let under = cell.flags.intersects(Flags::ALL_UNDERLINES) || cell.hyperlink().is_some();
            if under || cell.flags.contains(Flags::STRIKEOUT) {
                let y = at.y + self.cell.y * if under { 0.93 } else { 0.55 };
                painter.hline(at.x..=at.x + self.cell.x * wide, y, Stroke::new(1.0, front));
            }
            if cell.c == ' ' || block(&painter, Rect::from_min_size(at, self.cell), cell.c, front) {
                run.end(&painter, font, &bold);
                continue;
            }
            // Ngoài bảng ASCII, bề rộng chữ có thể lệch nên vẽ riêng từng ô.
            let alone = !cell.c.is_ascii() || cell.zerowidth().is_some();
            if alone || run.color != front || run.heavy != heavy || run.next != Some(at) {
                run.end(&painter, font, &bold);
                run = Run { text: String::new(), at, next: None, color: front, heavy };
            }
            run.text.push(cell.c);
            run.text.extend(cell.zerowidth().into_iter().flatten());
            run.next = (!alone).then(|| at + vec2(self.cell.x, 0.0));
            if alone {
                run.end(&painter, font, &bold);
            }
        }
        run.end(&painter, font, &bold);

        let cursor = content.cursor;
        let at = Rect::from_min_size(place(cursor.point.line.0, cursor.point.column.0), self.cell);
        if active {
            // Bộ gõ cần biết chỗ để hiện danh sách chữ.
            ui.ctx().output_mut(|o| o.ime = Some(egui::output::IMEOutput { rect: area, cursor_rect: at }));
        }
        if cursor.shape == CursorShape::Hidden || !inner.expand(2.0).contains(at.center()) {
            return;
        }
        if !active {
            painter.rect_stroke(at, 0.0, Stroke::new(1.0, scheme.cursor), egui::StrokeKind::Inside);
            return;
        }
        match cursor.shape {
            CursorShape::Beam => painter.rect_filled(Rect::from_min_size(at.min, vec2(2.0, at.height())), 0.0, scheme.cursor),
            CursorShape::Underline => painter.rect_filled(Rect::from_min_max(pos2(at.left(), at.bottom() - 2.0), at.max), 0.0, scheme.cursor),
            _ => {
                painter.rect_filled(at, 0.0, scheme.cursor);
                let letter = self.term.grid()[cursor.point].c;
                if letter != ' ' {
                    painter.text(at.min, Align2::LEFT_TOP, letter, font.clone(), ground)
                } else {
                    at
                };
                return;
            }
        };
    }
}

#[derive(Default)]
struct Run {
    text: String,
    at: egui::Pos2,
    next: Option<egui::Pos2>,
    color: Color32,
    heavy: bool,
}

impl Run {
    fn end(&mut self, painter: &egui::Painter, font: &FontId, bold: &FontId) {
        let text = std::mem::take(&mut self.text);
        self.next = None;
        if !text.is_empty() {
            painter.text(self.at, Align2::LEFT_TOP, text, if self.heavy { bold.clone() } else { font.clone() }, self.color);
        }
    }
}

/// Các đường kẻ khung và khối đặc được vẽ bằng hình, vì chữ trong font hay để hở giữa hai dòng.
fn block(painter: &egui::Painter, cell: Rect, c: char, color: Color32) -> bool {
    let part = |left: f32, top: f32, right: f32, bottom: f32| {
        let size = cell.size();
        painter.rect_filled(Rect::from_min_max(cell.min + vec2(left, top) * size, cell.min + vec2(right, bottom) * size), 0.0, color);
    };
    match c {
        '█' => part(0.0, 0.0, 1.0, 1.0),
        '▀' => part(0.0, 0.0, 1.0, 0.5),
        '▁'..='▇' => part(0.0, 1.0 - (c as u32 - 0x2580) as f32 / 8.0, 1.0, 1.0),
        '▉'..='▏' => part(0.0, 0.0, 1.0 - (c as u32 - 0x2588) as f32 / 8.0, 1.0),
        '▐' => part(0.5, 0.0, 1.0, 1.0),
        '░' | '▒' | '▓' => {
            let share = (c as u32 - 0x2590) as f32 * 0.25;
            painter.rect_filled(cell, 0.0, color.gamma_multiply(share));
        }
        _ => {
            // Lên, xuống, trái, phải.
            let Some(arms) = arms(c) else { return false };
            let thin = (cell.width() / 8.0).max(1.0).round();
            let middle = (cell.center() - vec2(thin / 2.0, thin / 2.0)).round();
            let line = |from: egui::Pos2, to: egui::Pos2| {
                painter.rect_filled(Rect::from_min_max(from, to), 0.0, color);
            };
            let (right, bottom) = (middle.x + thin, middle.y + thin);
            if arms & 8 != 0 {
                line(pos2(middle.x, cell.top()), pos2(right, bottom));
            }
            if arms & 4 != 0 {
                line(middle, pos2(right, cell.bottom()));
            }
            if arms & 2 != 0 {
                line(pos2(cell.left(), middle.y), pos2(right, bottom));
            }
            if arms & 1 != 0 {
                line(middle, pos2(cell.right(), bottom));
            }
        }
    }
    true
}

/// Các nhánh của một ký tự kẻ khung; nét đôi cũng vẽ thành nét đơn.
fn arms(c: char) -> Option<u8> {
    Some(match c {
        '─' | '━' | '═' => 0b0011,
        '│' | '┃' | '║' => 0b1100,
        '┌' | '┏' | '╔' | '╭' => 0b0101,
        '┐' | '┓' | '╗' | '╮' => 0b0110,
        '└' | '┗' | '╚' | '╰' => 0b1001,
        '┘' | '┛' | '╝' | '╯' => 0b1010,
        '├' | '┣' | '╠' => 0b1101,
        '┤' | '┫' | '╣' => 0b1110,
        '┬' | '┳' | '╦' => 0b0111,
        '┴' | '┻' | '╩' => 0b1011,
        '┼' | '╋' | '╬' => 0b1111,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::terminal::colors::SCHEMES;

    fn fed(text: &str) -> (Screen, Vec<Out>) {
        let mut screen = Screen::new(1000);
        let out = screen.feed(text.as_bytes(), &SCHEMES[0]);
        (screen, out)
    }

    #[test]
    fn text_lands_where_the_server_says() {
        let (screen, out) = fed("xin chào\r\n\x1b[31mđỏ\x1b[0m\x1b[5;10Hgiữa\x1b]0;máy chủ\x07\x1b[6n");
        let lines = screen.lines();
        assert_eq!((lines[0].as_str(), lines[1].as_str(), lines[4].as_str()), ("xin chào", "đỏ", "         giữa"));
        assert!(matches!(&out[0], Out::Title(Some(t)) if t == "máy chủ"));
        assert!(matches!(&out[1], Out::Send(b) if b == b"\x1b[5;14R"));
    }

    #[test]
    fn the_server_cannot_touch_the_clipboard() {
        let (_, out) = fed("\x1b]52;c;cm0gLXJm\x07\x1b]52;c;?\x07");
        assert!(out.is_empty());
    }

    #[test]
    fn words_are_found_above_the_screen() {
        let lines: String = (0..200).map(|n| format!("dòng {n}.\r\n")).collect();
        let (mut screen, _) = fed(&lines);
        assert!(screen.find("dòng 7.", true));
        assert_eq!(screen.selected().unwrap(), "dòng 7.");
        assert!(screen.term.grid().display_offset() > 100);
        assert!(!screen.find("không có", true));
        screen.select_all();
        assert!(screen.selected().unwrap().starts_with("dòng 0."));
    }

    #[test]
    fn links_are_found_in_plain_text() {
        let (screen, _) = fed("xem (https://a.vn/b?c=1). file:///x");
        let at = |column| screen.link(Point::new(Line(0), Column(column)));
        assert_eq!(at(8).unwrap(), "https://a.vn/b?c=1");
        assert_eq!((at(1), at(28)), (None, None));
    }

    #[test]
    fn pasted_lines_are_questioned_only_when_they_would_run() {
        let (screen, _) = fed("");
        assert!(["a\nb", "a\rb", "a\n", "a\r"].iter().all(|t| screen.runs_pasted_lines(t)) && !screen.runs_pasted_lines("a b"));
        let (screen, _) = fed("\x1b[?2004h");
        assert!(!screen.runs_pasted_lines("a\nb"));
    }
}
