//! Xem chữ: chỉ dàn những dòng đang thấy, nên file vài chục MB vẫn cuộn nhẹ.

use std::ops::Range;
use std::sync::Arc;

use eframe::egui::{self, Color32, FontId, Galley, Key, Modifiers, Rect, Sense, pos2, vec2};
use fc_capture::tr;
use fc_view::Text;

use super::scroll::{BAR, Scroller};
use crate::ui::ACCENT;

/// Dòng dài hơn mức này vẫn bị ngắt dù không bật xuống dòng, vì dàn cả dòng thì quá chậm.
const LONGEST: usize = 3000;

pub struct TextView {
    text: Arc<Text>,
    /// Chỗ bắt đầu của từng dòng trong file.
    lines: Vec<u32>,
    /// Từng dòng trên màn hình.
    rows: Vec<Range<u32>>,
    columns: usize,
    scroller: Scroller,
    left: f32,
    /// Chỗ bắt đầu bôi và chỗ con trỏ, tính theo byte.
    selection: Option<(usize, usize)>,
    pub search: Search,
}

#[derive(Default)]
pub struct Search {
    pub open: bool,
    pub query: String,
    pub exact: bool,
    missing: bool,
    focus: bool,
}

pub enum Find {
    Next,
    Back,
}

impl Search {
    pub fn start(&mut self) {
        self.open = true;
        self.focus = true;
    }

    /// Ô tìm; trả về hướng tìm khi người dùng yêu cầu.
    pub fn bar(&mut self, ui: &mut egui::Ui) -> Option<Find> {
        if !self.open {
            return None;
        }
        let mut find = None;
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut self.query).hint_text(tr("Find", "Tìm")).desired_width(260.0));
            if std::mem::take(&mut self.focus) {
                edit.request_focus();
            }
            if edit.changed() {
                self.missing = false;
            }
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                find = Some(if ui.input(|i| i.modifiers.shift) { Find::Back } else { Find::Next });
                self.focus = true;
            }
            if ui.button("⏶").on_hover_text("Shift+Enter").clicked() {
                find = Some(Find::Back);
            }
            if ui.button("⏷").on_hover_text("Enter").clicked() {
                find = Some(Find::Next);
            }
            ui.checkbox(&mut self.exact, tr("Match case", "Phân biệt hoa thường"));
            if self.missing {
                ui.colored_label(crate::ui::FAILURE, tr("Not found", "Không thấy"));
            }
            if ui.button("×").clicked() || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.open = false;
            }
        });
        find.filter(|_| !self.query.is_empty())
    }

    pub fn found(&mut self, found: bool) {
        self.missing = !found;
    }
}

fn same(a: char, b: char, exact: bool) -> bool {
    a == b || !exact && a.to_lowercase().eq(b.to_lowercase())
}

fn matches_at(text: &str, query: &str, exact: bool) -> Option<usize> {
    let mut rest = text.chars();
    let mut length = 0;
    for wanted in query.chars() {
        let found = rest.next().filter(|c| same(*c, wanted, exact))?;
        length += found.len_utf8();
    }
    Some(length)
}

/// Chỗ khớp đầu tiên từ `from`; hết file thì vòng lại từ đầu.
fn find(text: &str, query: &str, from: usize, exact: bool) -> Option<Range<usize>> {
    let look = |range: Range<usize>| {
        let start = range.start;
        text[range].char_indices().find_map(|(at, _)| matches_at(&text[start + at..], query, exact).map(|length| start + at..start + at + length))
    };
    look(from..text.len()).or_else(|| look(0..from))
}

fn find_back(text: &str, query: &str, before: usize, exact: bool) -> Option<Range<usize>> {
    let look = |range: Range<usize>| {
        let start = range.start;
        text[range].char_indices().rev().find_map(|(at, _)| matches_at(&text[start + at..], query, exact).map(|length| start + at..start + at + length))
    };
    look(0..before).or_else(|| look(before..text.len()))
}

/// Bề ngang của một chữ, tính theo cột của font đều nét.
fn width_of(c: char) -> usize {
    match c as u32 {
        9 => 4,
        0x300..=0x36f | 0x200b..=0x200f => 0,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe6f | 0xff00..=0xff60 | 0x1f300..=0x1faff => 2,
        _ => 1,
    }
}

/// Ngắt các dòng của file thành dòng trên màn hình, ưu tiên ngắt sau dấu cách.
fn wrap(text: &str, lines: &[u32], columns: usize) -> Vec<Range<u32>> {
    let mut rows = Vec::with_capacity(lines.len());
    for (index, start) in lines.iter().enumerate() {
        let end = lines.get(index + 1).map_or(text.len(), |n| *n as usize - 1);
        let mut begin = *start as usize;
        // Mỗi cột ít nhất một byte nên dòng ngắn khỏi phải đếm.
        if end - begin > columns / 4 {
            let (mut used, mut space) = (0, None);
            for (at, c) in text[begin..end].char_indices().map(|(i, c)| (i + *start as usize, c)) {
                let width = width_of(c);
                if used + width > columns && at > begin {
                    let cut = space.filter(|s| *s > begin).unwrap_or(at);
                    rows.push(begin as u32..cut as u32);
                    used = text[cut..at].chars().map(width_of).sum();
                    begin = cut;
                    space = None;
                }
                used += width;
                if c == ' ' || c == '\t' {
                    space = Some(at + c.len_utf8());
                }
            }
        }
        rows.push(begin as u32..end as u32);
    }
    rows
}

impl TextView {
    pub fn new(text: Arc<Text>) -> TextView {
        let lines = std::iter::once(0).chain(text.text.bytes().enumerate().filter(|(_, b)| *b == b'\n').map(|(i, _)| i as u32 + 1)).collect();
        TextView { text, lines, rows: Vec::new(), columns: 0, scroller: Scroller::default(), left: 0.0, selection: None, search: Search::default() }
    }

    pub fn summary(&self) -> String {
        format!("{}  ·  {} {}", self.text.encoding, self.lines.len(), tr("lines", "dòng"))
    }

    pub fn is_truncated(&self) -> bool {
        self.text.truncated
    }

    pub fn sample(&self) -> String {
        self.text.text.chars().take(200_000).filter(|c| !c.is_ascii()).collect()
    }

    fn row_at(&self, offset: usize) -> usize {
        self.rows.partition_point(|r| (r.start as usize) <= offset).saturating_sub(1)
    }

    fn selected(&self) -> Option<Range<usize>> {
        self.selection.map(|(a, b)| a.min(b)..a.max(b)).filter(|r| !r.is_empty())
    }

    fn look_for(&mut self, direction: Find, visible: usize) {
        let text = &self.text.text;
        let here = self.selected();
        let found = match direction {
            Find::Next => {
                let from = here.map_or_else(|| self.rows.get(self.scroller.top as usize).map_or(0, |r| r.start as usize), |r| r.end);
                find(text, &self.search.query, from, self.search.exact)
            }
            Find::Back => find_back(text, &self.search.query, here.map_or(text.len(), |r| r.start), self.search.exact),
        };
        self.search.found(found.is_some());
        if let Some(found) = found {
            self.scroller.reveal(self.row_at(found.start), visible);
            self.selection = Some((found.start, found.end));
        }
    }

    /// `keys`: khung này có được nhận phím không.
    pub fn show(&mut self, ui: &mut egui::Ui, wrapped: bool, size: f32, keys: bool) {
        let find = self.search.bar(ui);
        let keys = keys && ui.memory(|m| m.focused().is_none());
        let font = FontId::monospace(size);
        let (column, row_height) = ui.fonts(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 2.0));
        let (area, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        let gutter = column * (self.lines.len().max(100).to_string().len() as f32 + 1.5);
        let columns = if wrapped { (((area.width() - gutter - BAR - 8.0) / column) as usize).clamp(20, LONGEST) } else { LONGEST };
        if columns != self.columns {
            // Giữ nguyên chỗ đang đọc khi đổi bề ngang.
            let here = self.rows.get(self.scroller.top as usize).map_or(0, |r| r.start as usize);
            self.rows = wrap(&self.text.text, &self.lines, columns);
            self.columns = columns;
            self.scroller.top = self.row_at(here) as f64;
        }
        let visible = (area.height() / row_height) as usize;
        if let Some(find) = find {
            self.look_for(find, visible);
        }
        let visible = self.scroller.show(ui, area, self.rows.len() as u64, row_height, keys);
        if wrapped {
            self.left = 0.0;
        } else if response.contains_pointer() {
            self.left = (self.left - ui.input(|i| i.smooth_scroll_delta.x)).max(0.0);
        }
        if keys && !wrapped {
            let by = ui.input(|i| i.key_pressed(Key::ArrowRight) as i32 - i.key_pressed(Key::ArrowLeft) as i32);
            self.left = (self.left + by as f32 * column * 8.0).max(0.0);
        }
        self.copy_keys(ui, keys);

        let visuals = ui.visuals().clone();
        let painter = ui.painter_at(area.with_max_x(area.right() - BAR));
        painter.rect_filled(area, 0.0, visuals.extreme_bg_color);
        let origin = pos2(area.left() + gutter, area.top() + 1.0);
        let body = painter.with_clip_rect(Rect::from_min_max(pos2(origin.x - 2.0, area.top()), area.max).intersect(painter.clip_rect()));
        let first = self.scroller.top as usize;
        let selected = self.selected();
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        let mut under = None;
        let mut widest = 0f32;
        for (line, index) in (first..self.rows.len().min(first + visible)).enumerate() {
            let range = self.rows[index].start as usize..self.rows[index].end as usize;
            let y = origin.y + line as f32 * row_height;
            let row = &self.text.text[range.clone()];
            let galley = painter.layout_no_wrap(row.to_owned(), font.clone(), visuals.text_color());
            widest = widest.max(galley.size().x);
            let x = origin.x - self.left;
            if let Some(part) = selected.as_ref().filter(|s| s.start <= range.end && s.end > range.start) {
                let at = |offset: usize| x_of(&galley, row, offset.clamp(range.start, range.end) - range.start);
                let end = if part.end > range.end { at(range.end) + column / 2.0 } else { at(part.end) };
                body.rect_filled(Rect::from_min_max(pos2(x + at(part.start), y), pos2(x + end, y + row_height)), 0.0, ACCENT.gamma_multiply(0.45));
            }
            if let Ok(number) = self.lines.binary_search(&self.rows[index].start) {
                let text = painter.layout_no_wrap((number + 1).to_string(), font.clone(), visuals.weak_text_color());
                painter.galley(pos2(origin.x - column - text.size().x, y), text, Color32::GRAY);
            }
            if let Some(pointer) = pointer.filter(|p| p.y >= y && p.y < y + row_height) {
                under = Some(range.start + offset_at(&galley, row, pointer.x - x));
            }
            body.galley(pos2(x, y), galley, visuals.text_color());
        }
        if !wrapped {
            self.left = self.left.min((widest - (area.right() - origin.x) + 60.0).max(0.0));
        }
        self.select(ui, &response, area, under, pointer);
    }

    fn select(&mut self, ui: &egui::Ui, response: &egui::Response, area: Rect, under: Option<usize>, pointer: Option<egui::Pos2>) {
        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Text);
        }
        if response.drag_started() || response.clicked() {
            self.selection = under.map(|u| (u, u));
        }
        if response.double_clicked() {
            self.selection = under.map(|at| {
                let text = &self.text.text;
                let word = |c: char| c.is_alphanumeric() || c == '_';
                let start = text[..at].char_indices().rev().take_while(|(_, c)| word(*c)).last().map_or(at, |(i, _)| i);
                (start, at + text[at..].chars().take_while(|c| word(*c)).map(char::len_utf8).sum::<usize>())
            });
        } else if response.dragged() {
            if let (Some((start, _)), Some(under)) = (self.selection, under) {
                self.selection = Some((start, under));
            }
            // Kéo ra ngoài thì cuộn theo.
            if let Some(pointer) = pointer {
                let past = (pointer.y - area.bottom()).max(0.0) - (area.top() - pointer.y).max(0.0);
                if past != 0.0 {
                    self.scroller.top += past.signum() as f64;
                    ui.ctx().request_repaint_after(std::time::Duration::from_millis(40));
                }
            }
        }
    }

    fn copy_keys(&mut self, ui: &egui::Ui, keys: bool) {
        if !keys {
            return;
        }
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::A)) {
            self.selection = Some((0, self.text.text.len()));
        }
        if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
            self.copy(ui.ctx());
        }
    }

    /// Chép phần bôi, không bôi gì thì chép cả file.
    pub fn copy(&self, context: &egui::Context) {
        context.copy_text(self.text.text[self.selected().unwrap_or(0..self.text.text.len())].to_owned());
    }
}

fn x_of(galley: &Galley, row: &str, offset: usize) -> f32 {
    let index = row[..offset].chars().count();
    galley.pos_from_ccursor(egui::text::CCursor::new(index)).left()
}

fn offset_at(galley: &Galley, row: &str, x: f32) -> usize {
    let index = galley.cursor_from_pos(vec2(x, 1.0)).ccursor.index;
    row.char_indices().nth(index).map_or(row.len(), |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, columns: usize) -> Vec<&str> {
        let view = TextView::new(Arc::new(Text { text: text.into(), encoding: "", truncated: false }));
        wrap(&view.text.text, &view.lines, columns).iter().map(|r| &text[r.start as usize..r.end as usize]).collect()
    }

    #[test]
    fn rows_break_after_spaces() {
        assert_eq!(rows("một hai ba\n\nbốn", 8), ["một hai ", "ba", "", "bốn"]);
        assert_eq!(rows("abcdefghij", 4), ["abcd", "efgh", "ij"]);
        assert_eq!(rows("漢字漢字", 4), ["漢字", "漢字"]);
        assert_eq!(rows("", 4), [""]);
        assert_eq!(rows("x\n", 4), ["x", ""]);
    }

    #[test]
    fn searching_goes_round_both_ways() {
        let text = "Đường đi, ĐƯỜNG về";
        let first = find(text, "đường", 0, false).unwrap();
        assert_eq!(&text[first.clone()], "Đường");
        let second = find(text, "đường", first.end, false).unwrap();
        assert_eq!(&text[second.clone()], "ĐƯỜNG");
        assert_eq!(find(text, "đường", second.end, false).unwrap(), first);
        assert_eq!(find_back(text, "đường", first.start, false).unwrap(), second);
        assert_eq!(find(text, "ĐƯỜNG", 0, true).unwrap(), second);
        assert!(find(text, "không", 0, false).is_none());
    }
}
