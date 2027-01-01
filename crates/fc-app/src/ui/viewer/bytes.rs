//! Xem từng byte, đọc thẳng từ file nên lớn mấy cũng mở ngay.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

use anyhow::Result;
use eframe::egui::{self, FontId, Rect, Sense, pos2};
use fc_capture::tr;

use super::scroll::{BAR, Scroller};
use super::text::{Find, Search};
use crate::ui::ACCENT;
use crate::ui::tools::{finished, work};

const ROW: u64 = 16;

pub struct BytesView {
    path: PathBuf,
    file: Option<File>,
    size: u64,
    scroller: Scroller,
    /// Khúc đang hiện: vị trí và nội dung.
    block: (u64, Vec<u8>),
    pub search: Search,
    searching: Option<JoinHandle<Result<Option<(u64, usize)>>>>,
    found: Option<(u64, usize)>,
}

/// "de ad be ef" hay "DEADBEEF" là byte; còn lại là chữ.
fn pattern(query: &str) -> Vec<u8> {
    let digits: String = query.chars().filter(|c| !c.is_whitespace()).collect();
    let is_bytes = digits.len() >= 2 && digits.len() % 2 == 0 && digits.chars().all(|c| c.is_ascii_hexdigit());
    if !is_bytes {
        return query.as_bytes().to_vec();
    }
    (0..digits.len()).step_by(2).filter_map(|i| u8::from_str_radix(&digits[i..i + 2], 16).ok()).collect()
}

fn read_at(file: &mut File, at: u64, length: usize) -> Vec<u8> {
    let mut data = Vec::new();
    if file.seek(SeekFrom::Start(at)).is_ok() {
        let _ = file.take(length as u64).read_to_end(&mut data);
    }
    data
}

fn search(path: &Path, wanted: &[u8], from: u64, exact: bool, back: bool) -> Result<Option<u64>> {
    const CHUNK: u64 = 4 << 20;
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let fold = |b: u8| if exact { b } else { b.to_ascii_lowercase() };
    let wanted: Vec<u8> = wanted.iter().map(|b| fold(*b)).collect();
    let chunks = size.div_ceil(CHUNK);
    let first = (from / CHUNK).min(chunks.saturating_sub(1));
    // Khúc đầu được xem hai lần: lần cuối để lấy phần nằm phía bên kia chỗ bắt đầu.
    for step in 0..=chunks {
        let chunk = if back { (first + chunks * 2 - step) % chunks } else { (first + step) % chunks };
        let start = chunk * CHUNK;
        let data: Vec<u8> = read_at(&mut file, start, CHUNK as usize + wanted.len() - 1).into_iter().map(fold).collect();
        let fits = |at: &usize| {
            let at = start + *at as u64;
            step > 0 || if back { at < from } else { at >= from }
        };
        let mut matches = (0..data.len().saturating_sub(wanted.len() - 1)).filter(|i| data[*i] == wanted[0] && data[*i..].starts_with(&wanted)).filter(fits);
        let found = if back { matches.last() } else { matches.next() };
        if let Some(found) = found {
            return Ok(Some(start + found as u64));
        }
    }
    Ok(None)
}

impl BytesView {
    pub fn new(path: &Path, size: u64) -> BytesView {
        BytesView { path: path.to_owned(), file: File::open(path).ok(), size, scroller: Scroller::default(), block: (0, Vec::new()), search: Search::default(), searching: None, found: None }
    }

    fn line(offset: u64, data: &[u8]) -> String {
        let mut text = format!("{offset:010X}  ");
        for index in 0..ROW as usize {
            match data.get(index) {
                Some(byte) => text += &format!("{byte:02X} "),
                None => text += "   ",
            }
            if index == 7 {
                text.push(' ');
            }
        }
        text.push(' ');
        text.extend(data.iter().map(|b| if (32..127).contains(b) { *b as char } else { '·' }));
        text
    }

    pub fn show(&mut self, ui: &mut egui::Ui, size: f32, keys: bool) {
        if let Some(find) = self.search.bar(ui).filter(|_| self.searching.is_none() && self.size > 0) {
            let (path, exact) = (self.path.clone(), self.search.exact);
            let wanted = pattern(&self.search.query);
            let here = self.scroller.top as u64 * ROW;
            let back = matches!(find, Find::Back);
            let from = if back { self.found.map_or(here, |f| f.0) } else { self.found.map_or(here, |f| f.0 + 1) };
            self.searching = Some(work(ui.ctx(), move || Ok(search(&path, &wanted, from, exact, back)?.map(|at| (at, wanted.len())))));
        }
        let keys = keys && ui.memory(|m| m.focused().is_none());
        let font = FontId::monospace(size);
        let (column, row_height) = ui.fonts(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 2.0));
        let (area, _) = ui.allocate_exact_size(ui.available_size(), Sense::click());
        if let Some(result) = finished(&mut self.searching) {
            self.found = result.ok().flatten();
            self.search.found(self.found.is_some());
            if let Some((at, _)) = self.found {
                self.scroller.reveal((at / ROW) as usize, (area.height() / row_height) as usize);
            }
        }
        let rows = self.size.div_ceil(ROW);
        let visible = self.scroller.show(ui, area, rows, row_height, keys);
        let start = self.scroller.top as u64 * ROW;
        let length = visible * ROW as usize;
        if let Some(file) = self.file.as_mut().filter(|_| self.block.0 != start || self.block.1.len() < length.min((self.size - start.min(self.size)) as usize)) {
            self.block = (start, read_at(file, start, length));
        }
        let visuals = ui.visuals();
        let painter = ui.painter_at(area.with_max_x(area.right() - BAR));
        painter.rect_filled(area, 0.0, visuals.extreme_bg_color);
        let origin = area.min + egui::vec2(8.0, 1.0);
        for (index, data) in self.block.1.chunks(ROW as usize).enumerate() {
            let offset = start + index as u64 * ROW;
            let y = origin.y + index as f32 * row_height;
            if let Some((at, length)) = self.found {
                for byte in (at.max(offset)..(at + length as u64).min(offset + ROW)).map(|b| b - offset) {
                    let hex = 12.0 + byte as f32 * 3.0 + if byte > 7 { 1.0 } else { 0.0 };
                    for (left, width) in [(hex, 2.0), (62.0 + byte as f32, 1.0)] {
                        let mark = Rect::from_min_size(pos2(origin.x + left * column, y), egui::vec2(width * column, row_height));
                        painter.rect_filled(mark, 0.0, ACCENT.gamma_multiply(0.5));
                    }
                }
            }
            painter.text(pos2(origin.x, y), egui::Align2::LEFT_TOP, Self::line(offset, data), font.clone(), visuals.text_color());
        }
        if self.searching.is_some() {
            painter.text(area.right_top() + egui::vec2(-BAR - 8.0, 6.0), egui::Align2::RIGHT_TOP, tr("Searching...", "Đang tìm..."), FontId::proportional(14.0), visuals.weak_text_color());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_patterns() {
        assert_eq!(BytesView::line(16, b"Hi\n"), format!("0000000010  48 69 0A {}  Hi·", "   ".repeat(13)));
        assert_eq!(pattern("DE ad"), [0xde, 0xad]);
        assert_eq!(pattern("cửa"), "cửa".as_bytes());
        assert_eq!(pattern("abc"), b"abc");
    }

    #[test]
    fn searching_a_file() {
        let path = std::env::temp_dir().join(format!("ctrlaltkit-bytes-{}", std::process::id()));
        // Có một chỗ vắt qua ranh giới hai khúc.
        let mut data = vec![0u8; 5 << 20];
        data[100..104].copy_from_slice(b"Kit!");
        data[(4 << 20) - 2..(4 << 20) + 2].copy_from_slice(b"kit!");
        std::fs::write(&path, &data).unwrap();
        let (one, two) = (100, (4 << 20) - 2);
        let look = |from, exact, back| search(&path, b"kit!", from, exact, back).unwrap();
        assert_eq!([look(0, false, false), look(101, false, false), look(two + 1, false, false)], [Some(one), Some(two), Some(one)]);
        assert_eq!([look(two, false, true), look(one, false, true), look(0, true, false)], [Some(one), Some(two), Some(two)]);
        assert_eq!(search(&path, b"none", 0, false, false).unwrap(), None);
        std::fs::remove_file(path).unwrap();
    }
}
