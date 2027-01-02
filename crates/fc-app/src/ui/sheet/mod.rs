//! Cửa sổ xem và sửa bảng CSV.

mod backup;
mod filters;
mod grid;

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Result, anyhow};
use eframe::egui::{self, Event, Key, Modifiers, RichText, vec2};
use fc_capture::{icons, tr};
use fc_csv::{Coding, Document, ExportKind, Finder, Format, Newline, SEPARATORS, Summary};
use fc_model::paths::extension_of;

use super::editor::canvas::Icons;
use super::tools::{finished, open, work};
use super::viewer::item;
use super::{ACCENT, FAILURE, file_name, fonts, primary_button};
use crate::launch::{composed, launch};
use crate::selection::{Asked, open_command};
use backup::{Backup, Orphan};
use filters::{Draft, Rule};
use grid::Grid;

/// Bảng có nhiều ô hơn mức này thì việc nặng chạy ở luồng riêng, để cửa sổ không đứng hình.
const QUICK: usize = 300_000;

pub fn run(file: Option<PathBuf>) -> ExitCode {
    super::open_window(tr("Table - Ctrl-Alt-Kit", "Bảng CSV - Ctrl-Alt-Kit"), [1180.0, 780.0], move |context| Box::new(Editor::new(context, file)))
}

/// Kết quả của một việc chạy trên bảng.
struct Outcome {
    document: Document,
    visible: Option<Vec<usize>>,
    message: Result<Option<String>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Typing {
    /// Gõ thẳng vào ô: phím mũi tên là xong và sang ô khác.
    Over,
    /// Mở ô ra sửa: phím mũi tên đi trong chữ.
    Inside,
}

enum Dialog {
    Unsaved(Leave),
    /// File đã bị chương trình khác sửa sau khi mở.
    Conflict(PathBuf),
    /// File có chỗ không đọc được, lưu đè sẽ mất.
    Damaged(PathBuf),
    Go(String),
    Split(String),
    Rename(usize, String),
    /// Bảng chưa lưu của lần chạy bị tắt ngang.
    Recover(Vec<Orphan>),
    Keys,
}

/// Việc mở file đang chạy. Chỉ khi mở xong thì cửa sổ mới nhận tên file mới; không mở được thì trả lại bảng cũ.
struct Opening {
    path: Option<PathBuf>,
    stamp: Option<SystemTime>,
    chosen: (bool, bool),
    before: Option<Document>,
    orphan: Option<Orphan>,
}

#[derive(Clone)]
enum Leave {
    Open(PathBuf),
    Blank,
    Close,
}

#[derive(Default)]
struct Search {
    open: bool,
    focus: bool,
    query: String,
    with: String,
    exact: bool,
    whole: bool,
    regex: bool,
    chosen_only: bool,
    finder: Option<Finder>,
    error: Option<String>,
}

impl Search {
    fn refresh(&mut self) {
        self.error = None;
        self.finder = None;
        if !self.query.is_empty() {
            match Finder::new(&self.query, self.exact, self.whole, self.regex) {
                Ok(finder) => self.finder = Some(finder),
                Err(error) => self.error = Some(format!("{error:#}")),
            }
        }
    }
}

struct Editor {
    document: Option<Document>,
    grid: Grid,
    icons: Icons,
    path: Option<PathBuf>,
    /// Lúc file được ghi lần cuối mà chương trình biết.
    stamp: Option<SystemTime>,
    /// Người dùng đã tự chọn bảng mã, dấu ngăn cho file này: đọc lại thì đừng đoán nữa.
    chosen: (bool, bool),
    /// File trên đĩa có chỗ không đọc được theo bảng mã này.
    damaged: bool,
    loading: Option<JoinHandle<Result<Document>>>,
    opening: Option<Opening>,
    /// File đang được lưu vào.
    saving: Option<PathBuf>,
    backup: Backup,
    working: Option<JoinHandle<Result<Outcome>>>,
    rules: Vec<Rule>,
    draft: Option<Draft>,
    buffer: String,
    typing: Option<Typing>,
    /// Đặt con trỏ xuống cuối chữ ở khung hình sau.
    to_end: bool,
    search: Search,
    dialog: Option<Dialog>,
    details: bool,
    summary: Option<(grid::Place, grid::Place, u64, Summary)>,
    revision: u64,
    message: Option<(String, bool, Instant)>,
    fonts: fonts::Fonts,
    asked: Asked,
    title: String,
    allow_close: bool,
}

fn modified(path: &Path) -> Option<SystemTime> {
    path.metadata().ok()?.modified().ok()
}

fn separator_name(separator: u8) -> String {
    match separator {
        b',' => tr("Comma  ,", "Dấu phẩy  ,").into(),
        b';' => tr("Semicolon  ;", "Dấu chấm phẩy  ;").into(),
        b'\t' => tr("Tab", "Dấu tab").into(),
        other => (other as char).to_string(),
    }
}

fn newline_name(newline: Newline) -> &'static str {
    match newline {
        Newline::Windows => "CRLF",
        Newline::Unix => "LF",
        Newline::Mac => "CR",
    }
}

/// Số gọn, có dấu phân cách hàng nghìn.
fn figure(value: f64) -> String {
    let text = format!("{:.4}", value.abs());
    let (whole, part) = text.split_once('.').unwrap_or((&text, ""));
    let mut grouped = String::new();
    for (index, digit) in whole.chars().enumerate() {
        if index > 0 && (whole.len() - index) % 3 == 0 {
            grouped.push('\u{202f}');
        }
        grouped.push(digit);
    }
    let part = part.trim_end_matches('0');
    format!("{}{grouped}{}{part}", if value < 0.0 { "-" } else { "" }, if part.is_empty() { "" } else { "." })
}

fn title_case(text: &str) -> String {
    let mut start = true;
    text.chars()
        .flat_map(|c| {
            let letters: Vec<char> = if start { c.to_uppercase().collect() } else { c.to_lowercase().collect() };
            start = !c.is_alphanumeric() && c != '\'';
            letters
        })
        .collect()
}

/// Việc nào hỏng giữa chừng thì trả lại bảng như trước việc ấy, chứ không để mất chữ chưa lưu.
fn run_job(mut document: Document, rules: &[Rule], job: impl FnOnce(&mut Document) -> Result<Option<String>>) -> Outcome {
    let before = document.snapshot();
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let message = job(&mut document);
        (filters::apply(&document, rules), message)
    }));
    match result {
        Ok((visible, message)) => Outcome { document, visible, message },
        Err(_) => Outcome { document: before, visible: None, message: Err(anyhow!("{}", tr("Something went wrong, so the table was put back as it was before.", "Có lỗi xảy ra nên bảng được trả lại như trước đó."))) },
    }
}

impl Editor {
    fn new(context: &egui::Context, file: Option<PathBuf>) -> Editor {
        let document = Document::new();
        let mut editor = Editor {
            grid: Grid::new(&document),
            icons: Icons::default(),
            document: Some(document),
            path: None,
            stamp: None,
            chosen: (false, false),
            damaged: false,
            loading: None,
            opening: None,
            saving: None,
            backup: Backup::new(backup::folder()),
            working: None,
            rules: Vec::new(),
            draft: None,
            buffer: String::new(),
            typing: None,
            to_end: false,
            search: Search::default(),
            dialog: None,
            details: false,
            summary: None,
            revision: 0,
            message: None,
            fonts: fonts::Fonts::install_with_bold(context),
            asked: Asked::new(context),
            title: String::new(),
            allow_close: false,
        };
        if let Some(file) = file {
            editor.load(context, file, None, None);
        }
        let orphans = backup::folder().map(|f| backup::orphans(&f)).unwrap_or_default();
        if !orphans.is_empty() {
            editor.dialog = Some(Dialog::Recover(orphans));
        }
        editor
    }

    fn say(&mut self, text: impl Into<String>, good: bool) {
        self.message = Some((text.into(), good, Instant::now()));
    }

    fn report<T>(&mut self, result: Result<T>) {
        if let Err(error) = result {
            self.say(format!("{error:#}"), false);
        }
    }

    fn load(&mut self, context: &egui::Context, path: PathBuf, coding: Option<Coding>, separator: Option<u8>) {
        let opening = Opening { stamp: modified(&path), path: Some(path.clone()), chosen: (coding.is_some(), separator.is_some()), before: None, orphan: None };
        self.start(context, opening, move || Document::open_as(&path, coding, separator));
    }

    fn start(&mut self, context: &egui::Context, opening: Opening, job: impl FnOnce() -> Result<Document> + Send + 'static) {
        self.cancel();
        // Đang mở dở file khác thì bảng cũ nằm ở lần mở ấy.
        let before = self.opening.take().map_or_else(|| self.document.take(), |o| o.before);
        self.opening = Some(Opening { before, ..opening });
        self.loading = Some(work(context, job));
    }

    fn opened(&mut self, result: Result<Document>) {
        let Some(opening) = self.opening.take() else { return };
        match result {
            Ok(document) => {
                (self.path, self.stamp, self.chosen, self.damaged) = (opening.path, opening.stamp, opening.chosen, document.is_damaged());
                if self.damaged {
                    self.say(tr("Some of this file does not fit its encoding, and saving over it would lose those places. Choose another encoding to read it again.", "Có chỗ trong file không hợp bảng mã, lưu đè sẽ mất những chỗ đó. Hãy chọn bảng mã khác để đọc lại."), false);
                }
                self.take_document(document);
                match opening.orphan {
                    Some(orphan) => self.backup.adopt(orphan, self.revision),
                    None => self.backup.clear(),
                }
            }
            Err(error) => {
                self.say(format!("{error:#}"), false);
                match opening.before {
                    Some(document) => self.document = Some(document),
                    None => self.take_document(Document::new()),
                }
            }
        }
    }

    /// Đọc lại file đang mở, giữ bảng mã và dấu ngăn mà người dùng đã chọn.
    fn reread(&mut self, context: &egui::Context, path: PathBuf, coding: Option<Coding>, separator: Option<u8>) {
        let format = self.document.as_ref().map(|d| d.format().clone());
        let coding = coding.or_else(|| format.as_ref().filter(|_| self.chosen.0).map(|f| f.coding));
        let separator = separator.or_else(|| format.as_ref().filter(|_| self.chosen.1).map(|f| f.separator));
        self.load(context, path, coding, separator);
    }

    fn take_document(&mut self, document: Document) {
        self.grid = Grid::new(&document);
        if document.header && document.rows() > 1 {
            self.grid.go((1, 0), false);
        }
        self.document = Some(document);
        self.rules.clear();
        self.draft = None;
        self.typing = None;
        self.buffer.clear();
        self.revision += 1;
    }

    fn is_changed(&self) -> bool {
        self.typing.is_some() || self.document.as_ref().is_none_or(Document::is_changed) && self.loading.is_none()
    }

    /// Chạy một việc trên bảng rồi lọc lại. Bảng lớn thì chạy ở luồng riêng.
    fn change(&mut self, context: &egui::Context, job: impl FnOnce(&mut Document) -> Result<Option<String>> + Send + 'static) {
        self.commit();
        let Some(document) = self.document.take() else { return };
        let rules: Vec<Rule> = self.rules.clone();
        let big = document.rows().saturating_mul(document.columns()) > QUICK;
        let all = move || Ok(run_job(document, &rules, job));
        if big {
            self.working = Some(work(context, all));
        } else if let Ok(outcome) = all() {
            self.finish(outcome);
        }
    }

    fn finish(&mut self, outcome: Outcome) {
        self.revision += 1;
        self.grid.visible = outcome.visible;
        self.grid.forget_shapes();
        self.grid.clamp(&outcome.document);
        self.document = Some(outcome.document);
        if let Some(path) = self.saving.take().filter(|_| outcome.message.is_ok()) {
            self.stamp = modified(&path);
            self.path = Some(path);
            self.damaged = false;
        }
        match outcome.message {
            Ok(Some(text)) => self.say(text, true),
            Ok(None) => {}
            Err(error) => self.say(format!("{error:#}"), false),
        }
    }

    /// Ghi chữ đang gõ vào ô.
    fn commit(&mut self) {
        if self.typing.take().is_none() {
            return;
        }
        let text = std::mem::take(&mut self.buffer);
        if let Some(document) = &mut self.document {
            let row = self.grid.row(document, self.grid.cursor.0);
            document.set(vec![(row, self.grid.cursor.1, text)]);
            self.revision += 1;
        }
    }

    fn cancel(&mut self) {
        self.typing = None;
        self.buffer.clear();
    }

    fn start_edit(&mut self) {
        let Some(document) = &self.document else { return };
        if document.rows() == 0 || document.columns() == 0 {
            return;
        }
        self.buffer = document.cell(self.grid.row(document, self.grid.cursor.0), self.grid.cursor.1);
        self.typing = Some(Typing::Inside);
        self.to_end = true;
    }

    fn step(&mut self, down: isize, across: isize, extend: bool) {
        let Some(document) = &self.document else { return };
        let (rows, columns) = (self.grid.count(document), document.columns());
        let by = |at: usize, by: isize, count: usize| at.saturating_add_signed(by).min(count.saturating_sub(1));
        let (row, column) = self.grid.cursor;
        self.grid.go((by(row, down, rows), by(column, across, columns)), extend);
    }

    /// Ctrl + mũi tên: tới mép của khối ô có chữ.
    fn jump(&mut self, down: isize, across: isize, extend: bool) {
        let Some(document) = &self.document else { return };
        let (rows, columns) = (self.grid.count(document), document.columns());
        let (mut row, mut column) = self.grid.cursor;
        let filled = |row: usize, column: usize| !document.cell(self.grid.row(document, row), column).is_empty();
        let next = |row: usize, column: usize| {
            let (r, c) = (row.checked_add_signed(down)?, column.checked_add_signed(across)?);
            (r < rows && c < columns).then_some((r, c))
        };
        let Some(first) = next(row, column) else { return };
        // Đang ở trong khối thì tới ô cuối của khối; đứng ở mép thì tới khối kế tiếp.
        let inside = filled(row, column) && filled(first.0, first.1);
        while let Some((r, c)) = next(row, column) {
            if inside && !filled(r, c) {
                break;
            }
            (row, column) = (r, c);
            if !inside && filled(r, c) {
                break;
            }
        }
        self.grid.go((row, column), extend);
    }

    fn undo(&mut self, back: bool) {
        self.cancel();
        let Some(document) = &mut self.document else { return };
        let Some(row) = (if back { document.undo() } else { document.redo() }) else { return };
        self.revision += 1;
        self.grid.visible = filters::apply(document, &self.rules);
        self.grid.forget_shapes();
        self.grid.clamp(document);
        if let Some(place) = self.grid.place_of(document, row.min(document.rows().saturating_sub(1))) {
            let column = self.grid.cursor.1;
            self.grid.go((place, column), false);
        }
    }

    fn copy(&mut self, context: &egui::Context, cut: bool) {
        let Some(document) = &self.document else { return };
        let (rows, columns) = (self.grid.rows(document), self.grid.columns(document));
        context.copy_text(document.copy(&rows, &columns));
        if cut {
            self.clear(context);
        }
    }

    fn clear(&mut self, context: &egui::Context) {
        let Some(document) = &self.document else { return };
        let (rows, columns) = (self.grid.rows(document), self.grid.columns(document));
        self.change(context, move |d| {
            d.map(&rows, &columns, |_| Some(String::new()));
            Ok(None)
        });
    }

    fn paste(&mut self, context: &egui::Context, text: &str) {
        let Some(document) = &self.document else { return };
        let block = fc_csv::read_block(text);
        let (rows, columns) = (self.grid.rows(document), self.grid.columns(document));
        let (Some(&row), Some(&column)) = (rows.first(), columns.first()) else { return };
        if block.is_empty() {
            return;
        }
        if block.len() == 1 && block[0].len() == 1 && rows.len() * columns.len() > 1 {
            // Một giá trị dán vào cả vùng chọn.
            let text = block[0][0].clone();
            return self.change(context, move |d| {
                d.map(&rows, &columns, |_| Some(text.clone()));
                Ok(None)
            });
        }
        let start = (*self.grid.selected().0.start(), column);
        let size = (block.len(), block.iter().map(Vec::len).max().unwrap_or(1).max(1));
        // Đang lọc thì dán vào các dòng đang thấy, không đụng tới dòng bị giấu.
        let places: Option<Vec<usize>> = self.grid.visible.is_some().then(|| (0..block.len()).map(|i| self.grid.row(document, start.0 + i)).collect());
        self.change(context, move |d| {
            match places {
                Some(places) => {
                    let left = d.paste_into(&places, column, &block);
                    if left > 0 {
                        return Err(anyhow!("{left} {}", tr("rows did not fit below the filter and were not pasted.", "dòng không còn chỗ dưới bộ lọc nên chưa được dán.")));
                    }
                }
                None => {
                    d.paste((row, column), &block);
                }
            }
            Ok(None)
        });
        self.grid.anchor = start;
        self.grid.cursor = (start.0 + size.0 - 1, start.1 + size.1 - 1);
        if let Some(document) = &self.document {
            self.grid.clamp(document);
        }
    }

    /// Chép dòng đầu của vùng chọn xuống các dòng dưới.
    fn fill_down(&mut self, context: &egui::Context) {
        let Some(document) = &self.document else { return };
        let (rows, columns) = (self.grid.rows(document), self.grid.columns(document));
        self.change(context, move |d| {
            let Some((first, rest)) = rows.split_first() else { return Ok(None) };
            let source: Vec<String> = d.row(*first).into_iter().map(|c| c.into_owned()).collect();
            d.set(rest.iter().flat_map(|r| columns.iter().map(|c| (*r, *c, source[*c].clone()))).collect());
            Ok(None)
        });
    }

    fn map(&mut self, context: &egui::Context, change: fn(&str) -> String) {
        let Some(document) = &self.document else { return };
        let (rows, columns) = (self.grid.rows(document), self.grid.columns(document));
        self.change(context, move |d| {
            let count = d.map(&rows, &columns, |text| Some(change(text)));
            Ok(Some(format!("{count} {}", tr("cells changed", "ô đã đổi"))))
        });
    }

    fn insert_rows(&mut self, context: &egui::Context, below: bool) {
        let Some(document) = &self.document else { return };
        let rows = self.grid.rows(document);
        let count = rows.len().max(1);
        let at = if below { rows.last().map_or(document.rows(), |r| r + 1) } else { rows.first().copied().unwrap_or(0) };
        // Dòng mới trống nên bộ lọc sẽ giấu nó; bỏ lọc để thấy chỗ vừa thêm.
        self.rules.clear();
        self.change(context, move |d| {
            d.insert_rows(at, count);
            Ok(None)
        });
        let column = self.grid.cursor.1;
        self.grid.go((at, column), false);
    }

    fn with_rows(&mut self, context: &egui::Context, job: impl FnOnce(&mut Document, &[usize]) + Send + 'static) {
        let Some(document) = &self.document else { return };
        let rows = self.grid.rows(document);
        self.change(context, move |d| {
            job(d, &rows);
            Ok(None)
        });
    }

    fn with_columns(&mut self, context: &egui::Context, job: impl FnOnce(&mut Document, &[usize]) + Send + 'static) {
        let Some(document) = &self.document else { return };
        let columns = self.grid.columns(document);
        self.change(context, move |d| {
            job(d, &columns);
            Ok(None)
        });
    }

    fn move_selection(&mut self, context: &egui::Context, down: isize, across: isize) {
        let Some(document) = &self.document else { return };
        let (rows, columns) = self.grid.selected();
        if across != 0 {
            let last = document.columns() - 1;
            if across < 0 && *columns.start() == 0 || across > 0 && *columns.end() >= last {
                return;
            }
            let to = if across < 0 { columns.start() - 1 } else { columns.end() + 2 };
            self.with_columns(context, move |d, chosen| d.move_columns(chosen, to));
        } else {
            // Dời dòng giữa các dòng bị giấu thì không biết là đi đâu.
            let first = document.first_row();
            if self.grid.visible.is_some() || *rows.start() < first || down < 0 && *rows.start() <= first || down > 0 && *rows.end() + 1 >= document.rows() {
                return;
            }
            let to = if down < 0 { rows.start() - 1 } else { rows.end() + 2 };
            self.with_rows(context, move |d, chosen| d.move_rows(chosen, to));
        }
        for place in [&mut self.grid.anchor, &mut self.grid.cursor] {
            *place = (place.0.saturating_add_signed(down), place.1.saturating_add_signed(across));
        }
    }

    fn sort(&mut self, context: &egui::Context, descending: bool) {
        let column = self.grid.cursor.1;
        self.change(context, move |d| {
            d.sort(column, descending);
            Ok(None)
        });
    }

    fn remove_duplicates(&mut self, context: &egui::Context) {
        let Some(document) = &self.document else { return };
        // Chọn một ô thì so cả dòng; chọn cả cột thì chỉ so các cột ấy.
        let whole = self.grid.selected().0.count() < self.grid.count(document);
        let columns = if whole { (0..document.columns()).collect() } else { self.grid.columns(document) };
        self.change(context, move |d| {
            let count = d.remove_duplicates(&columns);
            Ok(Some(format!("{count} {}", tr("duplicate rows removed", "dòng trùng đã bỏ"))))
        });
    }

    fn seek(&mut self, back: bool) {
        self.commit();
        let (Some(finder), Some(document)) = (&self.search.finder, &self.document) else { return };
        let rows: Vec<usize> = (0..self.grid.count(document)).map(|p| self.grid.row(document, p)).collect();
        let from = (self.grid.row(document, self.grid.cursor.0), self.grid.cursor.1);
        match document.find(finder, &rows, from, back) {
            Some((row, column)) => {
                if let Some(place) = self.grid.place_of(document, row) {
                    self.grid.go((place, column), false);
                }
            }
            None => self.say(tr("Not found", "Không thấy"), false),
        }
    }

    /// Các dòng và cột mà lệnh thay thế được đụng tới.
    fn scope(&self, document: &Document) -> (Vec<usize>, Vec<usize>) {
        if self.search.chosen_only {
            (self.grid.rows(document), self.grid.columns(document))
        } else {
            ((0..self.grid.count(document)).map(|p| self.grid.row(document, p)).collect(), (0..document.columns()).collect())
        }
    }

    fn replace(&mut self, context: &egui::Context, all: bool) {
        self.commit();
        let (Some(finder), Some(document)) = (self.search.finder.clone(), &self.document) else { return };
        let with = self.search.with.clone();
        if all {
            let (rows, columns) = self.scope(document);
            self.change(context, move |d| {
                let count = d.map(&rows, &columns, |text| finder.replace(text, &with));
                Ok(Some(format!("{count} {}", tr("cells changed", "ô đã đổi"))))
            });
            return;
        }
        let (row, column) = (self.grid.row(document, self.grid.cursor.0), self.grid.cursor.1);
        if let Some(new) = finder.replace(&document.cell(row, column), &with) {
            self.change(context, move |d| {
                d.set(vec![(row, column, new)]);
                Ok(None)
            });
        }
        self.seek(false);
    }

    fn save(&mut self, context: &egui::Context) {
        match self.path.clone() {
            Some(path) if path.exists() && modified(&path) != self.stamp => self.dialog = Some(Dialog::Conflict(path)),
            Some(path) if self.damaged => self.dialog = Some(Dialog::Damaged(path)),
            Some(path) => self.save_to(context, path),
            None => self.save_as(context),
        }
    }

    fn save_to(&mut self, context: &egui::Context, path: PathBuf) {
        self.commit();
        let Some(document) = &mut self.document else { return };
        // Tên file nói dấu ngăn nào thì ghi dấu ngăn ấy.
        let wanted = match extension_of(&path).as_str() {
            "tsv" | "tab" => Some(b'\t'),
            "csv" if document.format().separator == b'\t' && self.path.as_deref().is_none_or(|p| extension_of(p) != "csv") => Some(b','),
            _ => None,
        };
        if let Some(separator) = wanted {
            document.set_format(Format { separator, ..document.format().clone() });
        }
        let target = path.clone();
        // Ghi xong mới nhận tên và giờ của file; với bảng lớn thì đó là lúc việc xong.
        self.saving = Some(path);
        self.change(context, move |d| d.save(&target).map(|()| Some(format!("{} {}", tr("Saved", "Đã lưu"), file_name(&target)))));
    }

    fn save_as(&mut self, context: &egui::Context) {
        let mut dialog = rfd::FileDialog::new().add_filter("CSV", &["csv"]).add_filter("TSV", &["tsv"]).add_filter("*.*", &["*"]);
        match &self.path {
            Some(path) => {
                dialog = dialog.set_file_name(file_name(path));
                if let Some(folder) = path.parent() {
                    dialog = dialog.set_directory(folder);
                }
            }
            None => dialog = dialog.set_file_name(format!("{}.csv", tr("Table", "Bảng"))),
        }
        if let Some(path) = dialog.save_file() {
            self.save_to(context, path);
        }
    }

    /// Xuất các dòng đang thấy, đúng thứ tự trên màn hình.
    fn export(&mut self, context: &egui::Context, extension: &'static str) {
        let Some(document) = &self.document else { return };
        let stem = self.path.as_deref().map_or_else(|| tr("Table", "Bảng").to_owned(), fc_tools::output::stem);
        let mut dialog = rfd::FileDialog::new().add_filter(extension, &[extension]).set_file_name(format!("{stem}.{extension}"));
        if let Some(folder) = self.path.as_deref().and_then(Path::parent) {
            dialog = dialog.set_directory(folder);
        }
        let Some(path) = dialog.save_file() else { return };
        let rows: Vec<usize> = (0..self.grid.count(document)).map(|p| self.grid.row(document, p)).collect();
        self.change(context, move |d| {
            let columns: Vec<usize> = (0..d.columns()).collect();
            match extension {
                "xlsx" => {
                    let rows = rows.iter().map(|r| d.row(*r).into_iter().map(|c| c.into_owned()).collect()).collect();
                    fc_tools::table::save_workbook(&stem, rows, &path)?;
                }
                "json" => std::fs::write(&path, d.export(ExportKind::Json, &rows, &columns))?,
                "md" => std::fs::write(&path, d.export(ExportKind::Markdown, &rows, &columns))?,
                _ => std::fs::write(&path, d.export(ExportKind::Html, &rows, &columns))?,
            }
            Ok(Some(format!("{} {}", tr("Saved", "Đã lưu"), file_name(&path))))
        });
    }

    fn leave(&mut self, context: &egui::Context, leave: Leave) {
        if self.is_busy() {
            return;
        }
        if self.is_changed() {
            self.dialog = Some(Dialog::Unsaved(leave));
        } else {
            self.follow(context, leave);
        }
    }

    /// Việc đang chạy giữ bảng: bỏ đi lúc này thì khi xong nó sẽ đè lên bảng mới.
    fn is_busy(&mut self) -> bool {
        if self.working.is_some() {
            self.say(tr("The table is still busy. Try again when that is done.", "Bảng đang bận. Hãy thử lại khi xong việc."), false);
        }
        self.working.is_some()
    }

    fn follow(&mut self, context: &egui::Context, leave: Leave) {
        if self.is_busy() {
            return;
        }
        match leave {
            Leave::Open(path) => self.load(context, path, None, None),
            Leave::Blank => {
                (self.path, self.stamp, self.chosen, self.damaged) = (None, None, (false, false), false);
                (self.loading, self.opening) = (None, None);
                self.backup.clear();
                self.take_document(Document::new());
            }
            Leave::Close => {
                self.allow_close = true;
                context.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn choose(&mut self, context: &egui::Context) {
        let dialog = rfd::FileDialog::new().add_filter(tr("Tables", "Bảng"), &["csv", "tsv", "tab", "txt"]).add_filter("*.*", &["*"]);
        if let Some(path) = dialog.pick_file() {
            self.leave(context, Leave::Open(path));
        }
    }

    /// Lấy các phím của lưới ra khỏi hàng đợi trước khi ô nhập thấy chúng.
    fn keys(&mut self, context: &egui::Context, height: f32) {
        let typing = self.typing;
        let taken: Vec<Event> = context.input_mut(|input| {
            let mut taken = Vec::new();
            input.events.retain(|event| {
                let take = match event {
                    Event::Copy | Event::Cut | Event::Paste(_) => typing.is_none(),
                    Event::Key { key, pressed: true, modifiers, .. } => {
                        let plain = !modifiers.command && !modifiers.alt;
                        match key {
                            Key::Enter | Key::Tab | Key::Escape => true,
                            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => typing != Some(Typing::Inside),
                            Key::PageUp | Key::PageDown => true,
                            Key::S | Key::F | Key::H | Key::G | Key::O | Key::N => modifiers.command && !modifiers.alt,
                            Key::F2 | Key::F3 => true,
                            Key::Home | Key::End | Key::Delete | Key::Backspace => typing.is_none(),
                            Key::Z | Key::Y | Key::A | Key::D => typing.is_none() && modifiers.command && !modifiers.alt,
                            Key::Space => typing.is_none() && (modifiers.command || modifiers.shift),
                            _ => typing.is_none() && plain && matches!(key, Key::Insert),
                        }
                    }
                    _ => false,
                };
                if take {
                    taken.push(event.clone());
                }
                !take
            });
            taken
        });
        for event in taken {
            match event {
                Event::Copy => self.copy(context, false),
                Event::Cut => self.copy(context, true),
                Event::Paste(text) => self.paste(context, &text),
                Event::Key { key, modifiers, .. } => self.key(context, key, modifiers, height),
                _ => {}
            }
        }
    }

    fn key(&mut self, context: &egui::Context, key: Key, held: Modifiers, height: f32) {
        let extend = held.shift;
        let (down, across) = match key {
            Key::ArrowUp => (-1, 0),
            Key::ArrowDown => (1, 0),
            Key::ArrowLeft => (0, -1),
            Key::ArrowRight => (0, 1),
            _ => (0, 0),
        };
        match key {
            Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight => {
                self.commit();
                if held.alt {
                    self.move_selection(context, down, across);
                } else if held.command {
                    self.jump(down, across, extend);
                } else {
                    self.step(down, across, extend);
                }
            }
            Key::Enter if held.alt && self.typing.is_some() => context.input_mut(|i| i.events.push(Event::Paste("\n".into()))),
            Key::Enter if held.command && self.typing.is_some() => {
                // Ghi chữ đang gõ vào mọi ô đang chọn.
                let text = std::mem::take(&mut self.buffer);
                self.typing = None;
                let Some(document) = &self.document else { return };
                let (rows, columns) = (self.grid.rows(document), self.grid.columns(document));
                self.change(context, move |d| {
                    d.map(&rows, &columns, |_| Some(text.clone()));
                    Ok(None)
                });
            }
            Key::Enter | Key::Tab => {
                self.commit();
                let by = if extend { -1 } else { 1 };
                let Some(document) = &self.document else { return };
                // Enter ở dòng cuối thì thêm dòng, để nhập liên tục được.
                if key == Key::Enter && !extend && self.grid.visible.is_none() && self.grid.cursor.0 + 1 >= document.rows() {
                    self.insert_rows(context, true);
                } else if key == Key::Enter {
                    self.step(by, 0, false);
                } else {
                    self.step(0, by, false);
                }
            }
            Key::Escape if self.typing.is_some() => self.cancel(),
            Key::Escape => self.search.open = false,
            Key::PageUp | Key::PageDown => {
                self.commit();
                let page = self.grid.page(height) as isize;
                self.step(if key == Key::PageUp { -page } else { page }, 0, extend);
            }
            Key::Home | Key::End => {
                let Some(document) = &self.document else { return };
                let (last_row, last_column) = (self.grid.count(document).saturating_sub(1), document.columns().saturating_sub(1));
                let row = if !held.command { self.grid.cursor.0 } else if key == Key::Home { 0 } else { last_row };
                self.grid.go((row, if key == Key::Home { 0 } else { last_column }), extend);
            }
            Key::Delete | Key::Backspace if held.command => self.with_rows(context, |d, rows| d.delete_rows(rows)),
            Key::Delete | Key::Backspace => self.clear(context),
            Key::Insert => self.insert_rows(context, false),
            Key::F2 => self.start_edit(),
            Key::F3 => self.seek(extend),
            Key::S if extend => self.save_as(context),
            Key::S => self.save(context),
            Key::O => self.choose(context),
            Key::N => self.leave(context, Leave::Blank),
            Key::F | Key::H => {
                self.commit();
                self.search.open = true;
                self.search.focus = true;
            }
            Key::G => self.dialog = Some(Dialog::Go(String::new())),
            Key::Z => self.undo(!extend),
            Key::Y => self.undo(false),
            Key::D => self.fill_down(context),
            Key::A => self.select_all(),
            Key::Space => {
                let Some(document) = &self.document else { return };
                let last = (self.grid.count(document).saturating_sub(1), document.columns().saturating_sub(1));
                let (rows, columns) = self.grid.selected();
                if held.command {
                    (self.grid.anchor, self.grid.cursor) = ((0, *columns.start()), (last.0, *columns.end()));
                } else {
                    (self.grid.anchor, self.grid.cursor) = ((*rows.start(), 0), (*rows.end(), last.1));
                }
            }
            _ => {}
        }
    }

    fn select_all(&mut self) {
        let Some(document) = &self.document else { return };
        (self.grid.anchor, self.grid.cursor) = ((0, 0), (self.grid.count(document).saturating_sub(1), document.columns().saturating_sub(1)));
    }

    fn row_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        if item(ui, true, tr("Insert rows above", "Thêm dòng phía trên"), "Insert") {
            self.insert_rows(context, false);
        }
        if item(ui, true, tr("Insert rows below", "Thêm dòng phía dưới"), "") {
            self.insert_rows(context, true);
        }
        if item(ui, true, tr("Duplicate the rows", "Nhân đôi dòng"), "") {
            self.with_rows(context, |d, rows| d.duplicate_rows(rows));
        }
        if item(ui, self.grid.visible.is_none(), tr("Move up", "Dời lên"), "Alt+↑") {
            self.move_selection(context, -1, 0);
        }
        if item(ui, self.grid.visible.is_none(), tr("Move down", "Dời xuống"), "Alt+↓") {
            self.move_selection(context, 1, 0);
        }
        if item(ui, true, tr("Delete the rows", "Xoá dòng"), "Ctrl+Delete") {
            self.with_rows(context, |d, rows| d.delete_rows(rows));
        }
    }

    fn column_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        if item(ui, true, tr("Sort A to Z, small to large", "Xếp tăng dần (A → Z)"), "") {
            self.sort(context, false);
        }
        if item(ui, true, tr("Sort Z to A, large to small", "Xếp giảm dần (Z → A)"), "") {
            self.sort(context, true);
        }
        if item(ui, true, tr("Filter...", "Lọc..."), "") {
            let column = self.grid.cursor.1;
            self.open_filter(column, context.screen_rect().center_top() + vec2(-160.0, 120.0));
        }
        ui.separator();
        if item(ui, true, tr("Insert columns to the left", "Thêm cột bên trái"), "") {
            self.with_columns(context, |d, chosen| d.insert_columns(chosen[0], chosen.len()));
        }
        if item(ui, true, tr("Insert columns to the right", "Thêm cột bên phải"), "") {
            self.with_columns(context, |d, chosen| d.insert_columns(chosen[chosen.len() - 1] + 1, chosen.len()));
        }
        if item(ui, true, tr("Move left", "Dời sang trái"), "Alt+←") {
            self.move_selection(context, 0, -1);
        }
        if item(ui, true, tr("Move right", "Dời sang phải"), "Alt+→") {
            self.move_selection(context, 0, 1);
        }
        let header = self.document.as_ref().is_some_and(|d| d.header);
        if item(ui, header, tr("Rename the column...", "Đổi tên cột..."), "") {
            let column = self.grid.cursor.1;
            self.dialog = self.document.as_ref().map(|d| Dialog::Rename(column, d.cell(0, column)));
        }
        if item(ui, true, tr("Split into columns...", "Tách thành nhiều cột..."), "") {
            self.dialog = Some(Dialog::Split(" ".into()));
        }
        if item(ui, true, tr("Delete the columns", "Xoá cột"), "") {
            self.with_columns(context, |d, chosen| d.delete_columns(chosen));
        }
        ui.separator();
        if item(ui, true, tr("Fit the width", "Vừa độ rộng"), "") {
            if let Some(document) = &self.document {
                let columns = self.grid.columns(document);
                self.grid.measure(document, columns.into_iter());
            }
        }
        if item(ui, true, tr("Keep the columns up to here in view", "Cố định các cột tới đây"), "") {
            self.grid.frozen = self.grid.cursor.1 + 1;
        }
        if item(ui, self.grid.frozen > 0, tr("Let all columns scroll", "Bỏ cố định cột"), "") {
            self.grid.frozen = 0;
        }
    }

    fn edit_menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        if item(ui, true, tr("Cut", "Cắt"), "Ctrl+X") {
            self.copy(context, true);
        }
        if item(ui, true, tr("Copy", "Chép"), "Ctrl+C") {
            self.copy(context, false);
        }
        if item(ui, true, tr("Copy as Markdown", "Chép dạng Markdown"), "") {
            if let Some(document) = &self.document {
                context.copy_text(document.export(ExportKind::Markdown, &self.grid.rows(document), &self.grid.columns(document)));
            }
        }
        if item(ui, true, tr("Copy as JSON", "Chép dạng JSON"), "") {
            if let Some(document) = &self.document {
                context.copy_text(document.export(ExportKind::Json, &self.grid.rows(document), &self.grid.columns(document)));
            }
        }
        if item(ui, true, tr("Paste", "Dán"), "Ctrl+V") {
            context.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        if item(ui, true, tr("Fill down", "Chép xuống dưới"), "Ctrl+D") {
            self.fill_down(context);
        }
        if item(ui, true, tr("Clear the cells", "Xoá nội dung"), "Delete") {
            self.clear(context);
        }
    }

    fn open_filter(&mut self, column: usize, at: egui::Pos2) {
        self.commit();
        if let Some(document) = &self.document {
            let others: Vec<Rule> = self.rules.iter().filter(|r| Some(r.column) != document.column_id(column)).cloned().collect();
            self.draft = Draft::new(document, column, at, &self.rules, &others);
        }
    }

    fn menu(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        let (undo, redo) = self.document.as_ref().map_or((false, false), |d| (d.can_undo(), d.can_redo()));
        egui::menu::bar(ui, |ui| {
            ui.menu_button(tr("File", "File"), |ui| {
                if item(ui, true, tr("New table", "Bảng mới"), "Ctrl+N") {
                    self.leave(context, Leave::Blank);
                }
                if item(ui, true, tr("Open...", "Mở..."), "Ctrl+O") {
                    self.choose(context);
                }
                if item(ui, true, tr("Save", "Lưu"), "Ctrl+S") {
                    self.save(context);
                }
                if item(ui, true, tr("Save as...", "Lưu thành..."), "Ctrl+Shift+S") {
                    self.save_as(context);
                }
                ui.menu_button(tr("Export the visible rows", "Xuất các dòng đang thấy"), |ui| {
                    for (extension, name) in [("xlsx", "Excel (.xlsx)"), ("json", "JSON"), ("md", "Markdown"), ("html", "HTML")] {
                        if item(ui, true, name, "") {
                            self.export(context, extension);
                        }
                    }
                });
                ui.separator();
                let path = self.path.clone().filter(|p| p.exists());
                if item(ui, path.is_some(), tr("Open in another program", "Mở bằng chương trình khác"), "") {
                    path.as_deref().inspect(|p| open(p));
                }
                if item(ui, path.is_some(), tr("Table tools...", "Công cụ bảng tính..."), "") {
                    if let Some(path) = &path {
                        let result = launch([Path::new("--open"), path]);
                        self.report(result);
                    }
                }
            });
            ui.menu_button(tr("Edit", "Sửa"), |ui| {
                if item(ui, undo, tr("Undo", "Hoàn tác"), "Ctrl+Z") {
                    self.undo(true);
                }
                if item(ui, redo, tr("Redo", "Làm lại"), "Ctrl+Y") {
                    self.undo(false);
                }
                ui.separator();
                self.edit_menu(context, ui);
                ui.separator();
                if item(ui, true, tr("Find and replace", "Tìm và thay"), "Ctrl+F") {
                    self.search.open = true;
                    self.search.focus = true;
                }
                if item(ui, true, tr("Go to row...", "Tới dòng..."), "Ctrl+G") {
                    self.dialog = Some(Dialog::Go(String::new()));
                }
                if item(ui, true, tr("Select all", "Chọn tất cả"), "Ctrl+A") {
                    self.select_all();
                }
            });
            ui.menu_button(tr("Rows", "Dòng"), |ui| self.row_menu(context, ui));
            ui.menu_button(tr("Columns", "Cột"), |ui| self.column_menu(context, ui));
            ui.menu_button(tr("Clean up", "Dọn dẹp"), |ui| {
                if item(ui, true, tr("Remove extra spaces", "Bỏ khoảng trắng thừa"), "") {
                    self.map(context, |t| t.split_whitespace().collect::<Vec<_>>().join(" "));
                }
                if item(ui, true, tr("UPPER CASE", "CHỮ HOA"), "") {
                    self.map(context, str::to_uppercase);
                }
                if item(ui, true, tr("lower case", "chữ thường"), "") {
                    self.map(context, str::to_lowercase);
                }
                if item(ui, true, tr("Capitalize Each Word", "Viết Hoa Đầu Từ"), "") {
                    self.map(context, title_case);
                }
                ui.separator();
                if item(ui, true, tr("Remove duplicate rows", "Bỏ dòng trùng"), "") {
                    self.remove_duplicates(context);
                }
                if item(ui, true, tr("Delete the empty rows", "Xoá dòng trống"), "") {
                    self.change(context, |d| {
                        let empty: Vec<usize> = (d.first_row()..d.rows()).filter(|r| d.row(*r).iter().all(|c| c.trim().is_empty())).collect();
                        d.delete_rows(&empty);
                        Ok(Some(format!("{} {}", empty.len(), tr("empty rows deleted", "dòng trống đã xoá"))))
                    });
                }
                ui.weak(tr("The first four act on the selected cells.", "Bốn mục đầu làm trên các ô đang chọn."));
            });
            ui.menu_button(tr("View", "Xem"), |ui| {
                if let Some(document) = &mut self.document {
                    if ui.checkbox(&mut document.header, tr("The first row holds the column names", "Dòng đầu là tên cột")).changed() {
                        self.grid.visible = filters::apply(document, &self.rules);
                        self.grid.forget_shapes();
                        self.grid.clamp(document);
                        ui.close_menu();
                    }
                }
                if ui.checkbox(&mut self.details, tr("Show the whole row on the side", "Hiện trọn một dòng ở bên cạnh")).changed() {
                    ui.close_menu();
                }
                if item(ui, true, tr("Keyboard shortcuts", "Phím tắt"), "F1") {
                    self.dialog = Some(Dialog::Keys);
                }
            });
            ui.separator();
            if ui.add_enabled_ui(undo, |ui| self.icons.button(ui, icons::UNDO, false, tr("Undo", "Hoàn tác"))).inner.clicked() {
                self.undo(true);
            }
            if ui.add_enabled_ui(redo, |ui| self.icons.button(ui, icons::REDO, false, tr("Redo", "Làm lại"))).inner.clicked() {
                self.undo(false);
            }
            if ui.add_enabled(self.is_changed(), primary_button(tr("Save", "Lưu"))).clicked() {
                self.save(context);
            }
            if !self.rules.is_empty() && ui.button(format!("{} ({})", tr("Show all rows", "Bỏ lọc"), self.rules.len())).clicked() {
                self.rules.clear();
                self.change(context, |_| Ok(None));
            }
        });
    }

    /// Ô đang đứng và toàn bộ nội dung của nó.
    fn cell_bar(&mut self, ui: &mut egui::Ui) {
        let Some(document) = &self.document else { return };
        let (place, column) = self.grid.cursor;
        let row = self.grid.row(document, place);
        let name = format!("{}{}", fc_csv::letters(column), row.saturating_add(1));
        let text = if self.typing.is_some() { self.buffer.clone() } else { document.cell(row, column) };
        let mut edit = false;
        ui.horizontal_top(|ui| {
            ui.add_sized([70.0, 20.0], egui::Label::new(RichText::new(name).strong()));
            let lines = text.lines().count().clamp(1, 5);
            egui::ScrollArea::vertical().max_height(lines as f32 * 18.0 + 4.0).min_scrolled_height(20.0).auto_shrink([false, true]).id_salt("cell").show(ui, |ui| {
                let label = egui::Label::new(if text.is_empty() { RichText::new("—").weak() } else { RichText::new(&text) }).wrap().sense(egui::Sense::click());
                edit = ui.add(label).on_hover_text(tr("Double-click a cell or press F2 to edit it", "Bấm đúp vào ô hoặc nhấn F2 để sửa")).double_clicked();
            });
        });
        if edit {
            self.start_edit();
        }
    }

    fn search_bar(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        let (mut next, mut replace) = (None, None);
        ui.horizontal_wrapped(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(&mut self.search.query).hint_text(tr("Find", "Tìm")).desired_width(220.0));
            if std::mem::take(&mut self.search.focus) {
                edit.request_focus();
            }
            let mut changed = edit.changed();
            if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                next = Some(ui.input(|i| i.modifiers.shift));
                self.search.focus = true;
            }
            if ui.button("⏶").on_hover_text("Shift+F3").clicked() {
                next = Some(true);
            }
            if ui.button("⏷").on_hover_text("F3").clicked() {
                next = Some(false);
            }
            ui.add(egui::TextEdit::singleline(&mut self.search.with).hint_text(tr("Replace with", "Thay bằng")).desired_width(180.0));
            let ready = self.search.finder.is_some();
            if ui.add_enabled(ready, egui::Button::new(tr("Replace", "Thay"))).clicked() {
                replace = Some(false);
            }
            if ui.add_enabled(ready, egui::Button::new(tr("Replace all", "Thay hết"))).clicked() {
                replace = Some(true);
            }
            changed |= ui.checkbox(&mut self.search.exact, tr("Match case", "Phân biệt hoa thường")).changed();
            changed |= ui.checkbox(&mut self.search.whole, tr("Whole cell", "Khớp cả ô")).changed();
            changed |= ui.checkbox(&mut self.search.regex, tr("Regular expression", "Biểu thức chính quy")).changed();
            ui.checkbox(&mut self.search.chosen_only, tr("Replace in the selection only", "Chỉ thay trong vùng chọn"));
            if changed {
                self.search.refresh();
            }
            if ready && ui.button(tr("Count", "Đếm")).clicked() {
                if let (Some(document), Some(finder)) = (&self.document, &self.search.finder) {
                    let (rows, columns) = self.scope(document);
                    let count = document.count(finder, &rows, &columns);
                    self.say(format!("{count} {}", tr("matching cells", "ô khớp")), true);
                }
            }
            if let Some(error) = &self.search.error {
                ui.colored_label(FAILURE, error.lines().next().unwrap_or_default());
            }
            if ui.button("×").clicked() || ui.memory(|m| m.focused().is_some()) && ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
                self.search.open = false;
            }
        });
        if let Some(back) = next {
            self.seek(back);
        }
        if let Some(all) = replace {
            self.replace(context, all);
        }
    }

    fn status(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let Some(document) = &self.document else {
                ui.spinner();
                return;
            };
            let total = document.rows() - document.first_row();
            let size = match &self.grid.visible {
                Some(rows) => format!("{} / {total} {}", rows.len(), tr("rows", "dòng")),
                None => format!("{total} {} × {} {}", tr("rows", "dòng"), document.columns(), tr("columns", "cột")),
            };
            ui.label(size);
            if !self.grid.is_single() {
                let key = (self.grid.anchor, self.grid.cursor, self.revision);
                let fresh = self.summary.as_ref().is_some_and(|s| (s.0, s.1, s.2) == key);
                // Đang kéo chuột thì chờ thả ra mới tính.
                if !fresh && !ui.input(|i| i.pointer.any_down()) {
                    let rows: Vec<usize> = self.grid.rows(document).into_iter().filter(|r| *r >= document.first_row()).collect();
                    self.summary = Some((key.0, key.1, key.2, document.summary(&rows, &self.grid.columns(document))));
                }
                if let Some((_, _, _, sum)) = self.summary.as_ref().filter(|s| (s.0, s.1, s.2) == key) {
                    ui.separator();
                    ui.label(format!("{}: {}", tr("Filled cells", "Ô có chữ"), sum.filled));
                    if sum.numbers > 0 {
                        for (name, value) in [(tr("Sum", "Tổng"), sum.sum), (tr("Average", "Trung bình"), sum.sum / sum.numbers as f64), (tr("Smallest", "Nhỏ nhất"), sum.least), (tr("Largest", "Lớn nhất"), sum.most)] {
                            ui.label(format!("{name}: {}", figure(value)));
                        }
                    }
                }
            }
            let format = document.format().clone();
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut wanted = format.clone();
                let mut again = None;
                ui.menu_button(newline_name(format.newline), |ui| {
                    for newline in [Newline::Windows, Newline::Unix, Newline::Mac] {
                        if ui.selectable_value(&mut wanted.newline, newline, newline_name(newline)).clicked() {
                            ui.close_menu();
                        }
                    }
                });
                ui.menu_button(separator_name(format.separator), |ui| {
                    ui.weak(tr("Save with", "Lưu bằng"));
                    for separator in SEPARATORS {
                        if ui.selectable_value(&mut wanted.separator, separator, separator_name(separator)).clicked() {
                            ui.close_menu();
                        }
                    }
                    ui.checkbox(&mut wanted.quote_all, tr("Quotes around every cell", "Ngoặc kép quanh mọi ô"));
                    if self.path.is_some() {
                        ui.separator();
                        ui.weak(tr("Read the file again with", "Đọc lại file bằng"));
                        for separator in SEPARATORS {
                            if item(ui, true, &separator_name(separator), "") {
                                again = Some((None, Some(separator)));
                            }
                        }
                    }
                });
                ui.menu_button(format.coding.name(), |ui| {
                    ui.weak(tr("Save with", "Lưu bằng"));
                    for coding in Coding::all().into_iter().take(4) {
                        if ui.selectable_value(&mut wanted.coding, coding, coding.name()).clicked() {
                            ui.close_menu();
                        }
                    }
                    if self.path.is_some() {
                        ui.separator();
                        ui.weak(tr("Read the file again with", "Đọc lại file bằng"));
                        for coding in Coding::all() {
                            if item(ui, true, coding.name(), "") {
                                again = Some((Some(coding), None));
                            }
                        }
                    }
                });
                if wanted != format {
                    self.chosen.0 |= wanted.coding != format.coding;
                    self.chosen.1 |= wanted.separator != format.separator;
                    if let Some(document) = &mut self.document {
                        document.set_format(wanted);
                    }
                }
                if let (Some((coding, separator)), Some(path)) = (again, self.path.clone()) {
                    if self.is_changed() {
                        self.say(tr("Save or undo your changes before reading the file again.", "Hãy lưu hoặc hoàn tác chỗ đã sửa trước khi đọc lại file."), false);
                    } else {
                        self.reread(context, path, coding, separator);
                    }
                }
                if let Some((text, good, _)) = &self.message {
                    let color = if *good { ui.visuals().text_color() } else { FAILURE };
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                }
            });
        });
        if let Some((_, good, since)) = &self.message {
            let life = Duration::from_secs(if *good { 5 } else { 20 });
            if since.elapsed() > life {
                self.message = None;
            } else {
                context.request_repaint_after(life - since.elapsed());
            }
        }
    }

    /// Mọi cột của dòng đang đứng, xếp dọc: tiện cho bảng rất nhiều cột.
    fn row_details(&mut self, ui: &mut egui::Ui) {
        let Some(document) = &self.document else { return };
        let row = self.grid.row(document, self.grid.cursor.0);
        if row >= document.rows() {
            return;
        }
        ui.add_space(4.0);
        ui.strong(format!("{} {}", tr("Row", "Dòng"), row + 1));
        ui.separator();
        let mut go = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for (column, text) in document.row(row).iter().enumerate() {
                let name = ui.add(egui::Label::new(RichText::new(document.column_name(column)).small().color(if column == self.grid.cursor.1 { ACCENT } else { ui.visuals().weak_text_color() })).sense(egui::Sense::click()));
                if name.clicked() {
                    go = Some(column);
                }
                ui.add(egui::Label::new(if text.is_empty() { RichText::new("—").weak() } else { RichText::new(&**text) }).wrap().selectable(true));
                ui.add_space(5.0);
            }
        });
        if let Some(column) = go {
            let row = self.grid.cursor.0;
            self.grid.go((row, column), false);
        }
    }

    fn table(&mut self, context: &egui::Context, ui: &mut egui::Ui) {
        let id = egui::Id::new("cell editor");
        let busy = self.dialog.is_some() || self.draft.is_some();
        let other = ui.memory(|m| m.focused()).is_some_and(|f| f != id);
        if !busy && !other && self.document.is_some() {
            self.keys(context, ui.available_height());
        }
        let Some(document) = &self.document else {
            ui.centered_and_justified(|ui| ui.spinner());
            return;
        };
        let highlight = self.search.finder.as_ref().filter(|_| self.search.open);
        let filtered: Vec<u32> = self.rules.iter().map(|r| r.column).collect();
        let before = self.grid.cursor;
        let mut shown = self.grid.show(ui, document, highlight, &filtered);
        self.fonts.ensure(context, std::mem::take(&mut shown.texts).into_iter());
        if shown.clicked && self.typing.is_some() {
            // Bấm ô khác thì ghi chữ đang gõ vào ô cũ trước.
            let after = (self.grid.anchor, self.grid.cursor);
            if after.1 != before {
                self.grid.cursor = before;
                self.commit();
                (self.grid.anchor, self.grid.cursor) = after;
            }
        }
        if shown.edit && self.typing.is_none() {
            self.start_edit();
        }
        if let Some((column, at)) = shown.filter {
            self.open_filter(column, at);
        }
        if let Some(response) = shown.response.take() {
            response.context_menu(|ui| {
                self.edit_menu(context, ui);
                ui.separator();
                ui.menu_button(tr("Rows", "Dòng"), |ui| self.row_menu(context, ui));
                ui.menu_button(tr("Columns", "Cột"), |ui| self.column_menu(context, ui));
            });
            if shown.clicked {
                ui.memory_mut(|m| m.request_focus(id));
            }
        }
        // Ô nhập luôn nằm sẵn ở ô đang đứng, nên gõ thẳng được bằng mọi bộ gõ, kể cả tiếng Nhật, Trung, Hàn.
        if let Some(cell) = shown.cell.filter(|_| !busy && !other || self.typing.is_some()) {
            let typing = self.typing.is_some();
            let lines = self.buffer.lines().count().max(1) + usize::from(self.buffer.ends_with('\n'));
            let width = cell.width().max(if typing { 160.0 } else { 20.0 }).min(ui.max_rect().right() - cell.left());
            let place = egui::Rect::from_min_size(cell.min, vec2(width, if typing { cell.height().max(lines.min(12) as f32 * 18.0 + 6.0) } else { cell.height() }));
            if typing {
                ui.painter().rect(place, 0.0, ui.visuals().extreme_bg_color, egui::Stroke::new(2.0, ACCENT), egui::StrokeKind::Outside);
            }
            let edit = egui::TextEdit::multiline(&mut self.buffer).id(id).frame(false).desired_rows(1).margin(vec2(6.0, 3.0)).desired_width(width);
            let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(place));
            inner.set_clip_rect(place.intersect(ui.clip_rect()));
            if !typing {
                // Chưa gõ gì thì không thấy con nháy.
                inner.visuals_mut().text_cursor.stroke.color = egui::Color32::TRANSPARENT;
            }
            let output = edit.show(&mut inner);
            if !typing && !self.buffer.is_empty() {
                self.typing = Some(Typing::Over);
            }
            if std::mem::take(&mut self.to_end) {
                let mut state = output.state;
                let end = egui::text::CCursor::new(self.buffer.chars().count());
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                state.store(context, id);
            }
            if !other {
                super::take_keys(context, id);
            }
        }
    }

    fn dialogs(&mut self, context: &egui::Context) {
        let Some(dialog) = &mut self.dialog else { return };
        let (mut close, mut act) = (context.input(|i| i.key_pressed(Key::Escape)), None::<Box<dyn FnOnce(&mut Editor, &egui::Context)>>);
        let enter = context.input(|i| i.key_pressed(Key::Enter));
        let title = match dialog {
            Dialog::Unsaved(_) => tr("Save the changes?", "Lưu chỗ đã sửa?"),
            Dialog::Conflict(_) => tr("The file has changed", "File đã thay đổi"),
            Dialog::Damaged(_) => tr("Save the changes?", "Lưu chỗ đã sửa?"),
            Dialog::Go(_) => tr("Go to row", "Tới dòng"),
            Dialog::Split(_) => tr("Split into columns", "Tách thành nhiều cột"),
            Dialog::Rename(..) => tr("Rename the column", "Đổi tên cột"),
            Dialog::Recover(_) => tr("Unsaved table", "Bảng chưa lưu"),
            Dialog::Keys => tr("Keyboard shortcuts", "Phím tắt"),
        };
        let damaged = matches!(dialog, Dialog::Damaged(_));
        egui::Window::new(title).collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, vec2(0.0, -40.0)).show(context, |ui| match dialog {
            Dialog::Unsaved(leave) => {
                ui.label(tr("The table has changes that are not saved yet.", "Bảng có chỗ sửa chưa lưu."));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary_button(tr("Save", "Lưu"))).clicked() {
                        close = true;
                        act = Some(Box::new(|e, c| e.save(c)));
                    }
                    let leave = leave.clone();
                    if ui.button(tr("Discard them", "Bỏ đi")).clicked() {
                        close = true;
                        act = Some(Box::new(move |e, c| e.follow(c, leave)));
                    }
                    close |= ui.button(tr("Cancel", "Huỷ")).clicked();
                });
            }
            Dialog::Conflict(path) | Dialog::Damaged(path) => {
                ui.label(if damaged {
                    tr("Some of this file does not fit its encoding, and saving over it would lose those places. Choose another encoding to read it again.", "Có chỗ trong file không hợp bảng mã, lưu đè sẽ mất những chỗ đó. Hãy chọn bảng mã khác để đọc lại.")
                } else {
                    tr("Another program changed this file after it was opened here.", "Một chương trình khác đã sửa file này sau khi bạn mở nó ở đây.")
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let path = path.clone();
                    if ui.button(tr("Save over it", "Ghi đè lên")).clicked() {
                        close = true;
                        act = Some(Box::new(move |e, c| e.save_to(c, path)));
                    }
                    if ui.button(tr("Save as...", "Lưu thành...")).clicked() {
                        close = true;
                        act = Some(Box::new(|e, c| e.save_as(c)));
                    }
                    close |= ui.button(tr("Cancel", "Huỷ")).clicked();
                });
            }
            Dialog::Go(text) => {
                ui.add(egui::TextEdit::singleline(text).desired_width(200.0)).request_focus();
                if enter {
                    close = true;
                    if let Ok(row) = text.trim().parse::<usize>() {
                        act = Some(Box::new(move |e, _| {
                            let Some(document) = &e.document else { return };
                            let row = row.clamp(1, document.rows().max(1)) - 1;
                            let column = e.grid.cursor.1;
                            match e.grid.place_of(document, row) {
                                Some(place) => e.grid.go((place, column), false),
                                None => e.say(tr("The filter hides that row.", "Bộ lọc đang giấu dòng đó."), false),
                            }
                        }));
                    }
                }
            }
            Dialog::Split(separator) => {
                ui.label(tr("Split where this text appears:", "Tách ở chỗ có chữ này:"));
                ui.add(egui::TextEdit::singleline(separator).desired_width(200.0)).request_focus();
                ui.add_space(8.0);
                if (ui.add_enabled(!separator.is_empty(), primary_button(tr("Split", "Tách"))).clicked() || enter) && !separator.is_empty() {
                    close = true;
                    let separator = separator.clone();
                    act = Some(Box::new(move |e, c| {
                        let column = e.grid.cursor.1;
                        e.change(c, move |d| {
                            let count = d.split_column(column, &separator);
                            Ok(Some(if count == 0 { tr("Nothing to split in this column", "Cột này không có gì để tách").to_owned() } else { format!("{count} {}", tr("columns added", "cột đã thêm")) }))
                        });
                    }));
                }
            }
            Dialog::Rename(column, name) => {
                ui.add(egui::TextEdit::singleline(name).desired_width(260.0)).request_focus();
                if enter {
                    close = true;
                    let (column, name) = (*column, name.clone());
                    act = Some(Box::new(move |e, c| {
                        e.change(c, move |d| {
                            d.set(vec![(0, column, name)]);
                            Ok(None)
                        });
                    }));
                }
            }
            Dialog::Recover(orphans) => {
                let name = orphans.last().map_or_else(String::new, |o| o.about.path.as_deref().map_or_else(|| tr("New table", "Bảng mới").to_owned(), file_name));
                ui.label(format!("{name}: {}", tr("the program stopped before this table was saved. A copy was kept.", "chương trình đã tắt trước khi bảng này được lưu. Vẫn còn một bản giữ hộ.")));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(primary_button(tr("Open", "Mở"))).clicked() {
                        close = true;
                        if let Some(orphan) = orphans.pop() {
                            act = Some(Box::new(move |e, c| {
                                let opening = Opening { path: orphan.about.path.clone(), stamp: orphan.about.stamp, chosen: (true, true), before: None, orphan: None };
                                let job = orphan.reader();
                                e.start(c, Opening { orphan: Some(orphan), ..opening }, job);
                            }));
                        }
                    }
                    if ui.button(tr("Discard them", "Bỏ đi")).clicked() {
                        if let Some(orphan) = orphans.pop() {
                            orphan.discard();
                        }
                        close |= orphans.is_empty();
                    }
                    // Để nguyên: lần mở sau lại hỏi.
                    close |= ui.button(tr("Cancel", "Huỷ")).clicked();
                });
            }
            Dialog::Keys => {
                let keys = [
                    ("F2", tr("Edit the cell", "Sửa ô")),
                    ("Enter  Tab", tr("Done, go down or right", "Xong, xuống dưới hoặc sang phải")),
                    ("Alt + Enter", tr("New line inside the cell", "Xuống dòng trong ô")),
                    ("Ctrl + Enter", tr("Write into every selected cell", "Ghi vào mọi ô đang chọn")),
                    ("Ctrl + ↑ ↓ ← →", tr("To the edge of the data", "Tới mép khối dữ liệu")),
                    ("Shift + ↑ ↓ ← →", tr("Select more cells", "Chọn thêm ô")),
                    ("Ctrl + Space,  Shift + Space", tr("Select the column, the row", "Chọn cả cột, cả dòng")),
                    ("Alt + ↑ ↓ ← →", tr("Move the rows or columns", "Dời dòng hoặc cột")),
                    ("Ctrl + D", tr("Fill down", "Chép xuống dưới")),
                    ("Insert,  Ctrl + Delete", tr("Insert, delete rows", "Thêm, xoá dòng")),
                    ("Ctrl + F,  F3,  Shift + F3", tr("Find, next, previous", "Tìm, tiếp, lùi")),
                    ("Ctrl + G", tr("Go to row", "Tới dòng")),
                    ("Ctrl + Z,  Ctrl + Y", tr("Undo, redo", "Hoàn tác, làm lại")),
                ];
                egui::Grid::new("keys").num_columns(2).spacing([24.0, 6.0]).show(ui, |ui| {
                    for (key, text) in keys {
                        ui.monospace(key);
                        ui.label(text);
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
                close |= ui.button(tr("Close", "Đóng")).clicked();
            }
        });
        if close {
            self.dialog = None;
        }
        if let Some(act) = act {
            act(self, context);
        }
    }
}

impl eframe::App for Editor {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.backup.clear();
    }

    fn update(&mut self, context: &egui::Context, _frame: &mut eframe::Frame) {
        if self.asked.now(context) {
            let file = self.path.clone().filter(|p| p.exists());
            self.report(open_command(file.as_slice()));
        }
        if let Some(result) = finished(&mut self.loading) {
            self.opened(result);
        }
        if let Some(result) = finished(&mut self.working) {
            match result {
                Ok(outcome) => self.finish(outcome),
                Err(error) => {
                    // Không còn bảng trong bộ nhớ: đọc lại từ file.
                    self.say(format!("{error:#}"), false);
                    self.saving = None;
                    match self.path.clone() {
                        Some(path) => self.load(context, path, None, None),
                        None => self.take_document(Document::new()),
                    }
                }
            }
        }
        if let Some(document) = self.document.as_ref().filter(|_| self.loading.is_none()) {
            if document.is_changed() {
                context.request_repaint_after(Duration::from_secs(5));
            }
            let result = self.backup.tick(document, self.revision, self.path.as_deref(), self.stamp);
            if let Err(error) = result {
                self.say(format!("{} {error:#}", tr("The unsaved table could not be backed up:", "Không giữ hộ được bảng chưa lưu:")), false);
            }
        }
        let dropped = context.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.as_deref().map(composed)));
        if let Some(path) = dropped {
            self.leave(context, Leave::Open(path));
        }
        if context.input(|i| i.viewport().close_requested()) && !self.allow_close && (self.is_changed() || self.working.is_some()) {
            context.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if self.working.is_none() {
                self.dialog = Some(Dialog::Unsaved(Leave::Close));
            }
        }
        // Chương trình khác vừa ghi file: chưa sửa gì ở đây thì đọc lại luôn.
        if context.input(|i| i.events.iter().any(|e| matches!(e, Event::WindowFocused(true)))) && self.loading.is_none() && self.working.is_none() && !self.is_changed() {
            if let Some(path) = self.path.clone().filter(|p| modified(p).is_some_and(|m| Some(m) != self.stamp)) {
                self.reread(context, path, None, None);
                self.say(tr("The file changed on disk and was read again.", "File đã đổi trên đĩa nên được đọc lại."), true);
            }
        }
        if context.input_mut(|i| i.consume_key(Modifiers::NONE, Key::F1)) {
            self.dialog = Some(Dialog::Keys);
        }
        let name = self.path.as_deref().map_or_else(|| tr("New table", "Bảng mới").to_owned(), file_name);
        let title = format!("{}{name} - Ctrl-Alt-Kit", if self.is_changed() { "● " } else { "" });
        if title != self.title {
            context.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
        egui::TopBottomPanel::top("menu").show(context, |ui| {
            ui.add_space(2.0);
            self.menu(context, ui);
            if self.search.open {
                self.search_bar(context, ui);
            }
            self.cell_bar(ui);
            ui.add_space(3.0);
        });
        egui::TopBottomPanel::bottom("status").show(context, |ui| {
            ui.add_space(2.0);
            self.status(context, ui);
            ui.add_space(1.0);
        });
        if self.details {
            egui::SidePanel::right("details").resizable(true).default_width(280.0).show(context, |ui| self.row_details(ui));
        }
        let frame = egui::Frame::new().fill(context.style().visuals.extreme_bg_color);
        egui::CentralPanel::default().frame(frame).show(context, |ui| self.table(context, ui));
        if let (Some(mut draft), Some(document)) = (self.draft.take(), &self.document) {
            match draft.show(context) {
                filters::Answer::Open => self.draft = Some(draft),
                filters::Answer::Close => {}
                filters::Answer::Apply(rule) => {
                    let column = draft.column;
                    self.rules.retain(|r| r.column != column);
                    self.rules.extend(rule);
                    self.rules.retain(|r| document.column_of(r.column).is_some());
                    self.change(context, |_| Ok(None));
                }
                filters::Answer::Sort(descending) => {
                    if let Some(column) = document.column_of(draft.column) {
                        self.grid.cursor.1 = column;
                        self.grid.anchor.1 = column;
                        self.sort(context, descending);
                    }
                }
            }
        }
        self.dialogs(context);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_that_fails_gives_the_table_back() {
        let mut document = Document::new();
        document.set(vec![(0, 0, "giữ".into())]);
        let outcome = run_job(document, &[], |d| {
            d.set(vec![(0, 0, "hỏng".into())]);
            panic!("thử")
        });
        assert!(outcome.message.is_err() && outcome.document.is_changed());
        assert_eq!(outcome.document.cell(0, 0), "giữ");
    }

    #[test]
    fn figures_and_words() {
        assert_eq!(figure(1_234_567.5), "1\u{202f}234\u{202f}567.5");
        assert_eq!((figure(-0.25).as_str(), figure(100.0).as_str()), ("-0.25", "100"));
        assert_eq!(title_case("nguyễn VĂN a, hà-nội"), "Nguyễn Văn A, Hà-Nội");
    }
}
