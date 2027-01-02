//! Bảng CSV mở để sửa: đọc nhanh, hoàn tác được, và dòng nào không sửa thì ghi lại y nguyên từng ký tự.
//!
//! Nội dung file nằm nguyên trong bộ nhớ; mỗi dòng chỉ là một con số. Sửa một dòng là ghi bản mới của nó vào
//! cuối danh sách `extra` rồi đổi con số, nên hoàn tác chỉ là trả con số cũ, kể cả với bảng hàng triệu dòng.

mod export;
mod format;
mod search;
mod values;

use std::borrow::Cow;
use std::path::Path;
use std::sync::Arc;

use anyhow::{Result, bail};
use fc_model::lang::tr;
use rayon::prelude::*;

pub use export::{Kind as ExportKind, read_block, write_over};
pub use format::{Coding, Format, Newline, SEPARATORS, decode, decode_checked, newline_of};
pub use search::{Filter, Finder, Test};
pub use values::{Meaning, Shape, Summary};

/// Giữ cả file trong bộ nhớ nên phải có giới hạn.
pub const LARGEST: u64 = 2 << 30;
const MOST_STEPS: usize = 500;

/// Các dòng và các cột đang hiện, theo thứ tự.
#[derive(Clone, Debug, PartialEq)]
struct Layout {
    rows: Arc<Vec<u32>>,
    columns: Arc<Vec<u32>>,
}

#[derive(Debug)]
enum Change {
    /// (vị trí, dòng cũ, dòng mới)
    Cells(Vec<(u32, u32, u32)>),
    Layout(Layout, Layout),
}

#[derive(Debug)]
struct Step {
    number: u64,
    change: Change,
}

#[derive(Debug)]
pub struct Document {
    /// Dùng chung qua `Arc` để `snapshot` gần như không tốn gì.
    text: Arc<String>,
    /// Chỗ bắt đầu từng dòng trong `text`, và chỗ kết thúc của dòng cuối.
    starts: Arc<Vec<usize>>,
    /// Các dòng đã sửa hoặc thêm; số của chúng nối tiếp số dòng trong file.
    extra: Vec<Arc<Vec<Box<str>>>>,
    layout: Layout,
    /// Số cột trong file, và số dành cho cột thêm tiếp theo.
    source_width: u32,
    next_column: u32,
    /// Dòng đầu là tên cột.
    pub header: bool,
    format: Format,
    original: Format,
    done: Vec<Step>,
    undone: Vec<Step>,
    counter: u64,
    saved: u64,
    /// Số của bước cũ nhất đã bỏ bớt: hoàn tác hết cũng chỉ về tới đó.
    base: u64,
}

/// Gọi `found` với từng ô của một dòng; trả về `false` để dừng.
fn split(line: &str, separator: u8, mut found: impl FnMut(Cow<str>) -> bool) {
    let bytes = line.as_bytes();
    let mut at = 0;
    loop {
        let quoted = bytes.get(at) == Some(&b'"');
        let (cell, end) = if quoted {
            let start = at + 1;
            let mut from = start;
            let mut owned: Option<String> = None;
            let close = loop {
                match bytes[from..].iter().position(|b| *b == b'"') {
                    None => break bytes.len(),
                    Some(offset) if bytes.get(from + offset + 1) == Some(&b'"') => {
                        let piece = &line[owned.as_ref().map_or(start, |_| from)..from + offset + 1];
                        owned.get_or_insert_default().push_str(piece);
                        from += offset + 2;
                    }
                    Some(offset) => break from + offset,
                }
            };
            let after = (close + 1).min(bytes.len());
            let end = bytes[after..].iter().position(|b| *b == separator).map_or(bytes.len(), |p| after + p);
            let cell = match owned {
                None if after == end => Cow::Borrowed(&line[start..close]),
                owned => {
                    let mut text = owned.map_or_else(|| line[start..close].to_owned(), |mut text| {
                        text.push_str(&line[from..close]);
                        text
                    });
                    text.push_str(&line[after..end]);
                    Cow::Owned(text)
                }
            };
            (cell, end)
        } else {
            let end = bytes[at..].iter().position(|b| *b == separator).map_or(bytes.len(), |p| at + p);
            (Cow::Borrowed(&line[at..end]), end)
        };
        if !found(cell) || end >= bytes.len() {
            return;
        }
        at = end + 1;
    }
}

/// Chỗ bắt đầu từng dòng, và số cột nhiều nhất.
fn scan(text: &str, separator: u8) -> (Vec<usize>, u32) {
    let bytes = text.as_bytes();
    let mut starts = vec![0];
    let (mut columns, mut widest) = (1u32, 0u32);
    let (mut quoted, mut fresh) = (false, true);
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        at += 1;
        if quoted {
            if byte == b'"' {
                if bytes.get(at) == Some(&b'"') {
                    at += 1;
                } else {
                    quoted = false;
                }
            }
        } else if byte == separator {
            columns += 1;
            fresh = true;
        } else if byte == b'"' && fresh {
            quoted = true;
            fresh = false;
        } else if byte == b'\n' || byte == b'\r' {
            if byte == b'\r' && bytes.get(at) == Some(&b'\n') {
                at += 1;
            }
            widest = widest.max(columns);
            columns = 1;
            fresh = true;
            starts.push(at);
        } else {
            fresh = false;
        }
    }
    if starts.last() != Some(&bytes.len()) {
        widest = widest.max(columns);
        starts.push(bytes.len());
    }
    (starts, widest.max(1))
}

impl Document {
    /// Bảng trống để tự nhập.
    pub fn new() -> Document {
        let mut document = Document::parse(String::new(), Format::default());
        document.extra.push(Arc::default());
        document.layout = Layout { rows: Arc::new(vec![0; 1]), columns: Arc::new((0..4).collect()) };
        document.source_width = 4;
        document.next_column = 4;
        document
    }

    pub fn open(path: &Path) -> Result<Document> {
        Document::open_as(path, None, None)
    }

    /// Mở với bảng mã hoặc dấu ngăn người dùng chọn, khi chương trình đoán sai.
    pub fn open_as(path: &Path, coding: Option<Coding>, separator: Option<u8>) -> Result<Document> {
        if std::fs::metadata(path)?.len() > LARGEST {
            bail!(tr("This file is over 2 GB, too large to edit as a table.", "File này trên 2 GB, quá lớn để sửa dạng bảng."));
        }
        Ok(Document::from_bytes(std::fs::read(path)?, coding, separator))
    }

    pub fn from_bytes(bytes: Vec<u8>, coding: Option<Coding>, separator: Option<u8>) -> Document {
        let (mut text, coding, lossy) = format::decode_checked(bytes, coding);
        let mut format = Format { coding, lossy, ..Format::default() };
        // Excel ghi dòng "sep=;" để báo dấu ngăn.
        if let Some(mark) = text.strip_prefix("sep=").and_then(|rest| rest.bytes().next()).filter(u8::is_ascii_punctuation) {
            format.separator = mark;
            format.sep_line = true;
            let end = text.find(['\r', '\n']).map_or(text.len(), |p| p + if text[p..].starts_with("\r\n") { 2 } else { 1 });
            text.replace_range(..end, "");
        } else {
            format.separator = format::guess_separator(&text);
        }
        if let Some(separator) = separator {
            format.separator = separator;
        }
        format.newline = format::newline_of(&text);
        format.final_newline = text.is_empty() || text.ends_with(['\n', '\r']);
        format.quote_all = format::quotes_everything(&text, format.separator);
        Document::parse(text, format)
    }

    fn parse(text: String, format: Format) -> Document {
        let (starts, width) = scan(&text, format.separator);
        let rows = starts.len() as u32 - 1;
        let mut document = Document {
            text: Arc::new(text),
            starts: Arc::new(starts),
            extra: Vec::new(),
            layout: Layout { rows: Arc::new((0..rows).collect()), columns: Arc::new((0..width).collect()) },
            source_width: width,
            next_column: width,
            header: false,
            original: format.clone(),
            format,
            done: Vec::new(),
            undone: Vec::new(),
            counter: 0,
            saved: 0,
            base: 0,
        };
        document.header = values::has_header(&document);
        document
    }

    /// Bản chụp để ghi hộ ở luồng khác: cùng nội dung, không có lịch sử hoàn tác.
    pub fn snapshot(&self) -> Document {
        Document {
            text: Arc::clone(&self.text),
            starts: Arc::clone(&self.starts),
            extra: self.extra.clone(),
            layout: self.layout.clone(),
            format: self.format.clone(),
            original: self.original.clone(),
            done: Vec::new(),
            undone: Vec::new(),
            base: self.now(),
            ..*self
        }
    }

    /// Coi như chưa lưu, với nội dung lấy lại từ bản giữ hộ.
    pub fn mark_unsaved(&mut self) {
        self.saved = u64::MAX;
    }

    /// File có chỗ không đọc được theo bảng mã này, giờ là "\u{fffd}": lưu đè lên file là mất hẳn chỗ ấy.
    pub fn is_damaged(&self) -> bool {
        self.text.contains('\u{fffd}')
    }

    pub fn rows(&self) -> usize {
        self.layout.rows.len()
    }

    pub fn columns(&self) -> usize {
        self.layout.columns.len()
    }

    /// Số riêng của cột, không đổi khi cột dời chỗ.
    pub fn column_id(&self, column: usize) -> Option<u32> {
        self.layout.columns.get(column).copied()
    }

    pub fn column_of(&self, id: u32) -> Option<usize> {
        self.layout.columns.iter().position(|c| *c == id)
    }

    pub fn format(&self) -> &Format {
        &self.format
    }

    pub fn set_format(&mut self, format: Format) {
        self.format = format;
    }

    fn source_rows(&self) -> u32 {
        self.starts.len() as u32 - 1
    }

    /// Một dòng như trong file, không kèm dấu xuống dòng.
    fn line(&self, id: u32) -> &str {
        let line = &self.text[self.starts[id as usize]..self.starts[id as usize + 1]];
        line.strip_suffix("\r\n").or_else(|| line.strip_suffix(['\n', '\r'])).unwrap_or(line)
    }

    /// Các ô theo số cột gốc, không theo thứ tự đang hiện.
    fn stored(&self, id: u32) -> Vec<Cow<'_, str>> {
        match id.checked_sub(self.source_rows()) {
            Some(extra) => self.extra[extra as usize].iter().map(|c| Cow::Borrowed(&**c)).collect(),
            None => {
                let mut cells = Vec::new();
                split(self.line(id), self.original.separator, |cell| {
                    // `split` cho mượn theo dòng, mà dòng sống cùng `self`.
                    cells.push(cell.into_owned().into());
                    true
                });
                cells
            }
        }
    }

    /// Các ô của một dòng, đúng số cột đang hiện.
    pub fn row(&self, row: usize) -> Vec<Cow<'_, str>> {
        let mut stored = self.stored(self.layout.rows[row]);
        self.layout.columns.iter().map(|c| stored.get_mut(*c as usize).map(std::mem::take).unwrap_or_default()).collect()
    }

    pub fn cell(&self, row: usize, column: usize) -> String {
        let (Some(id), Some(column)) = (self.layout.rows.get(row), self.layout.columns.get(column)) else { return String::new() };
        self.stored_cell(*id, *column)
    }

    fn stored_cell(&self, id: u32, column: u32) -> String {
        if let Some(extra) = id.checked_sub(self.source_rows()) {
            return self.extra[extra as usize].get(column as usize).map(|c| c.to_string()).unwrap_or_default();
        }
        let mut left = column;
        let mut found = String::new();
        split(self.line(id), self.original.separator, |cell| {
            if left == 0 {
                found = cell.into_owned();
                return false;
            }
            left -= 1;
            true
        });
        found
    }

    /// Dòng đầu tiên của dữ liệu, sau tên cột.
    pub fn first_row(&self) -> usize {
        usize::from(self.header && self.rows() > 0)
    }

    /// Tên cột theo dòng đầu, hoặc A, B, C.
    pub fn column_name(&self, column: usize) -> String {
        if self.header && self.rows() > 0 {
            let name = self.cell(0, column);
            if !name.trim().is_empty() {
                return name.split_whitespace().collect::<Vec<_>>().join(" ");
            }
        }
        letters(column)
    }

    fn push(&mut self, change: Change) {
        self.undone.clear();
        self.counter += 1;
        self.done.push(Step { number: self.counter, change });
        if self.done.len() > MOST_STEPS {
            self.base = self.done.remove(0).number;
        }
    }

    /// Ghi nhiều ô cùng lúc, tính là một lần sửa. Trả về số ô thật sự đổi.
    pub fn set(&mut self, mut cells: Vec<(usize, usize, String)>) -> usize {
        cells.retain(|(row, column, _)| *row < self.rows() && *column < self.columns());
        // Xếp ổn định: cùng một ô ghi hai lần thì lần sau thắng.
        cells.sort_by_key(|(row, _, _)| *row);
        let mut changes = Vec::new();
        let mut changed = 0;
        let rows = Arc::clone(&self.layout.rows);
        let columns = Arc::clone(&self.layout.columns);
        for group in cells.chunk_by(|a, b| a.0 == b.0) {
            let position = group[0].0;
            let id = rows[position];
            let mut row: Vec<Box<str>> = self.stored(id).into_iter().map(|c| c.into_owned().into_boxed_str()).collect();
            let before = changed;
            for (_, column, text) in group {
                let column = columns[*column] as usize;
                if row.get(column).map_or("", |c| c) == text {
                    continue;
                }
                if row.len() <= column {
                    row.resize(column + 1, "".into());
                }
                row[column] = text.as_str().into();
                changed += 1;
            }
            if changed > before {
                changes.push((position as u32, id, self.add(row)));
            }
        }
        if !changes.is_empty() {
            let rows = Arc::make_mut(&mut self.layout.rows);
            changes.iter().for_each(|(position, _, new)| rows[*position as usize] = *new);
            self.push(Change::Cells(changes));
        }
        changed
    }

    fn add(&mut self, row: Vec<Box<str>>) -> u32 {
        self.extra.push(Arc::new(row));
        self.source_rows() + self.extra.len() as u32 - 1
    }

    fn arrange(&mut self, rows: Option<Vec<u32>>, columns: Option<Vec<u32>>) {
        let before = self.layout.clone();
        let after = Layout { rows: rows.map_or_else(|| Arc::clone(&before.rows), Arc::new), columns: columns.map_or_else(|| Arc::clone(&before.columns), Arc::new) };
        if after != before {
            self.layout = after.clone();
            self.push(Change::Layout(before, after));
        }
    }

    pub fn insert_rows(&mut self, at: usize, count: usize) {
        let blank = self.add(Vec::new());
        self.insert_ids(at, vec![blank; count]);
    }

    fn insert_ids(&mut self, at: usize, ids: Vec<u32>) {
        let mut rows = self.layout.rows.to_vec();
        let at = at.min(rows.len());
        rows.splice(at..at, ids);
        self.arrange(Some(rows), None);
    }

    /// Chép các dòng này xuống ngay dưới dòng cuối trong số đó.
    pub fn duplicate_rows(&mut self, chosen: &[usize]) {
        let ids = chosen.iter().filter_map(|r| self.layout.rows.get(*r).copied()).collect();
        self.insert_ids(chosen.iter().max().map_or(0, |r| r + 1), ids);
    }

    /// Xoá các dòng; `chosen` xếp tăng dần.
    pub fn delete_rows(&mut self, chosen: &[usize]) {
        let rows = self.layout.rows.iter().enumerate().filter(|(index, _)| chosen.binary_search(index).is_err()).map(|(_, id)| *id).collect();
        self.arrange(Some(rows), None);
    }

    /// Dời các dòng (xếp tăng dần) tới trước dòng `to`.
    pub fn move_rows(&mut self, chosen: &[usize], to: usize) {
        self.arrange(Some(moved(&self.layout.rows, chosen, to)), None);
    }

    pub fn insert_columns(&mut self, at: usize, count: usize) {
        let mut columns = self.layout.columns.to_vec();
        let at = at.min(columns.len());
        columns.splice(at..at, self.next_column..self.next_column + count as u32);
        self.next_column += count as u32;
        self.arrange(None, Some(columns));
    }

    pub fn delete_columns(&mut self, chosen: &[usize]) {
        let columns: Vec<u32> = self.layout.columns.iter().enumerate().filter(|(index, _)| !chosen.contains(index)).map(|(_, id)| *id).collect();
        if !columns.is_empty() {
            self.arrange(None, Some(columns));
        }
    }

    pub fn move_columns(&mut self, chosen: &[usize], to: usize) {
        self.arrange(None, Some(moved(&self.layout.columns, chosen, to)));
    }

    /// Dán một khối ô từ góc trên trái; bảng tự rộng ra cho đủ chỗ. Trả về số dòng, số cột đã dán.
    pub fn paste(&mut self, at: (usize, usize), block: &[Vec<String>]) -> (usize, usize) {
        let width = block.iter().map(Vec::len).max().unwrap_or(0);
        let (rows, columns) = (at.0 + block.len(), at.1 + width);
        let steps = self.counter;
        if rows > self.rows() {
            self.insert_rows(self.rows(), rows - self.rows());
        }
        if columns > self.columns() {
            self.insert_columns(self.columns(), columns - self.columns());
        }
        let cells = block.iter().enumerate().flat_map(|(row, cells)| cells.iter().enumerate().map(move |(column, text)| (at.0 + row, at.1 + column, text.clone()))).collect();
        self.set(cells);
        self.merge_steps(steps);
        (block.len(), width)
    }

    /// Dán vào đúng các dòng này, khi bộ lọc đang giấu những dòng xen giữa. Bảng chỉ tự rộng ra theo cột. Trả về số
    /// dòng không còn chỗ để dán.
    pub fn paste_into(&mut self, rows: &[usize], column: usize, block: &[Vec<String>]) -> usize {
        let steps = self.counter;
        let wanted = column + block.iter().map(Vec::len).max().unwrap_or(0);
        if wanted > self.columns() {
            self.insert_columns(self.columns(), wanted - self.columns());
        }
        let rows: Vec<usize> = rows.iter().copied().filter(|r| *r < self.rows()).collect();
        let cells = rows.iter().zip(block).flat_map(|(row, cells)| cells.iter().enumerate().map(move |(index, text)| (*row, column + index, text.clone()))).collect();
        self.set(cells);
        self.merge_steps(steps);
        block.len().saturating_sub(rows.len())
    }

    /// Gộp các bước sau bước mang số `after` thành một lần hoàn tác.
    fn merge_steps(&mut self, after: u64) {
        let from = self.done.iter().position(|s| s.number > after).unwrap_or(self.done.len());
        if self.done.len() <= from + 1 {
            return;
        }
        // Trả về trạng thái trước các bước ấy để biết bắt đầu từ đâu.
        let after = self.layout.clone();
        let number = self.done.last().map_or(0, |s| s.number);
        for step in self.done.drain(from..).rev() {
            apply(&mut self.layout, &step.change, true);
        }
        let before = std::mem::replace(&mut self.layout, after.clone());
        self.done.push(Step { number, change: Change::Layout(before, after) });
    }

    /// Xếp theo một cột; cùng giá trị thì giữ thứ tự cũ, nên xếp lần lượt nhiều cột được. Ô trống luôn ở cuối.
    pub fn sort(&mut self, column: usize, descending: bool) {
        let Some(physical) = self.layout.columns.get(column).copied() else { return };
        let shape = self.shape(column);
        let first = self.first_row();
        let mut keyed: Vec<(values::Key, u32)> = self.layout.rows[first..].par_iter().map(|id| (shape.key(&self.stored_cell(*id, physical)), *id)).collect();
        keyed.par_sort_by(|a, b| values::compare(&a.0, &b.0, descending));
        let rows = self.layout.rows[..first].iter().copied().chain(keyed.into_iter().map(|(_, id)| id)).collect();
        self.arrange(Some(rows), None);
    }

    /// Bỏ các dòng trùng nhau ở những cột này, giữ dòng đầu tiên. Trả về số dòng đã bỏ.
    pub fn remove_duplicates(&mut self, columns: &[usize]) -> usize {
        let first = self.first_row();
        let keys: Vec<Vec<String>> = (first..self.rows())
            .into_par_iter()
            .map(|row| {
                let cells = self.row(row);
                columns.iter().map(|c| cells[*c].split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()).collect()
            })
            .collect();
        let mut seen = std::collections::HashSet::new();
        let extra: Vec<usize> = keys.iter().enumerate().filter(|(_, key)| !seen.insert(*key)).map(|(index, _)| first + index).collect();
        self.delete_rows(&extra);
        extra.len()
    }

    /// Tách một cột thành nhiều cột theo dấu ngăn. Trả về số cột có thêm.
    pub fn split_column(&mut self, column: usize, separator: &str) -> usize {
        if separator.is_empty() || column >= self.columns() {
            return 0;
        }
        let parts: Vec<Vec<String>> = (0..self.rows()).into_par_iter().map(|row| self.cell(row, column).split(separator).map(|p| p.trim().to_owned()).collect()).collect();
        let skip = self.first_row();
        // Tên cột thường không có dấu ngăn, nên số phần tính theo dữ liệu.
        let width = parts.iter().skip(skip).map(Vec::len).max().unwrap_or(1).min(200);
        if width < 2 {
            return 0;
        }
        let steps = self.counter;
        self.insert_columns(column + 1, width - 1);
        let name = self.cell(0, column);
        let mut cells = Vec::new();
        for (row, mut parts) in parts.into_iter().enumerate() {
            if row < skip && parts.len() < width {
                parts = (1..=width).map(|n| format!("{name} {n}").trim().to_owned()).collect();
            }
            if parts.len() > width {
                let rest = parts.split_off(width - 1).join(separator);
                parts.push(rest);
            }
            cells.extend(parts.into_iter().enumerate().map(|(index, text)| (row, column + index, text)));
        }
        self.set(cells);
        self.merge_steps(steps);
        width - 1
    }

    /// Đổi chữ trong các ô bằng một hàm. Trả về số ô đổi.
    pub fn map(&mut self, rows: &[usize], columns: &[usize], change: impl Fn(&str) -> Option<String> + Sync) -> usize {
        let cells = rows
            .par_iter()
            .flat_map_iter(|row| {
                let cells = self.row(*row);
                columns.iter().filter_map(|c| cells.get(*c).and_then(|text| change(text)).map(|text| (*row, *c, text))).collect::<Vec<_>>()
            })
            .collect();
        self.set(cells)
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    /// Dòng đầu tiên bị ảnh hưởng, để đưa vào khung nhìn.
    pub fn undo(&mut self) -> Option<usize> {
        let step = self.done.pop()?;
        apply(&mut self.layout, &step.change, true);
        let place = place_of(&step.change);
        self.undone.push(step);
        Some(place)
    }

    pub fn redo(&mut self) -> Option<usize> {
        let step = self.undone.pop()?;
        apply(&mut self.layout, &step.change, false);
        let place = place_of(&step.change);
        self.done.push(step);
        Some(place)
    }

    fn now(&self) -> u64 {
        self.done.last().map_or(self.base, |s| s.number)
    }

    pub fn is_changed(&self) -> bool {
        self.now() != self.saved || self.format != self.original
    }

    /// Ghi ra `path`. File cũ chỉ bị thay khi đã ghi xong trọn vẹn.
    pub fn save(&mut self, path: &Path) -> Result<()> {
        self.write(path)?;
        self.saved = self.now();
        // Dòng chưa sửa vẫn đọc theo dấu ngăn cũ; chỉ phần cách ghi là coi như đã lưu.
        let old = self.original.clone();
        self.original = Format { separator: old.separator, ..self.format.clone() };
        if old.separator != self.format.separator || old.quote_all != self.format.quote_all {
            // Đọc lại từ bản vừa ghi thì mất lịch sử hoàn tác, nên đổi luôn phần chữ đang giữ.
            self.restate();
        }
        Ok(())
    }

    /// Viết lại phần chữ gốc theo dấu ngăn và kiểu ngoặc kép mới, giữ nguyên số của từng dòng.
    fn restate(&mut self) {
        let mut text = String::with_capacity(self.text.len());
        let mut starts = vec![0];
        for id in 0..self.source_rows() {
            export::join(&mut text, self.stored(id).iter().map(|c| &**c), self.format.separator, self.format.quote_all);
            text.push('\n');
            starts.push(text.len());
        }
        (self.text, self.starts) = (Arc::new(text), Arc::new(starts));
        self.original = self.format.clone();
    }
}

impl Default for Document {
    fn default() -> Document {
        Document::new()
    }
}

fn apply(layout: &mut Layout, change: &Change, back: bool) {
    match change {
        Change::Cells(cells) => {
            let rows = Arc::make_mut(&mut layout.rows);
            cells.iter().for_each(|(position, old, new)| rows[*position as usize] = if back { *old } else { *new });
        }
        Change::Layout(before, after) => *layout = if back { before } else { after }.clone(),
    }
}

fn place_of(change: &Change) -> usize {
    match change {
        Change::Cells(cells) => cells.first().map_or(0, |c| c.0 as usize),
        Change::Layout(before, after) => before.rows.iter().zip(after.rows.iter()).position(|(a, b)| a != b).unwrap_or(if before.rows.len() == after.rows.len() { 0 } else { before.rows.len().min(after.rows.len()) }),
    }
}

/// Dời các mục `chosen` (xếp tăng dần) tới trước vị trí `to`.
fn moved(list: &[u32], chosen: &[usize], to: usize) -> Vec<u32> {
    let take = |keep: bool, range: std::ops::Range<usize>| range.filter(|i| chosen.binary_search(i).is_ok() == keep).map(|i| list[i]).collect::<Vec<_>>();
    let to = to.min(list.len());
    [take(false, 0..to), take(true, 0..list.len()), take(false, to..list.len())].concat()
}

/// A, B… Z, AA như Excel.
pub fn letters(mut index: usize) -> String {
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

#[cfg(test)]
mod tests;
