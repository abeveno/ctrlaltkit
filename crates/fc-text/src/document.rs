//! Nội dung đang sửa: chữ, các con trỏ, hoàn tác, dấu trang, bảng mã.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use fc_csv::{Coding, Newline};
use fc_model::lang::tr;
use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

/// Giữ cả file trong bộ nhớ nên phải có giới hạn.
pub const LARGEST: u64 = 1 << 30;
const MOST_STEPS: usize = 2000;
/// Gõ liền nhau trong khoảng này thì hoàn tác một lần là hết.
const TOGETHER: Duration = Duration::from_millis(1200);

/// Con trỏ; `anchor` khác `head` là đang chọn chữ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Caret {
    pub anchor: usize,
    pub head: usize,
    /// Cột muốn giữ khi đi lên xuống qua các dòng ngắn.
    pub column: Option<usize>,
}

impl Caret {
    pub fn at(place: usize) -> Caret {
        Caret { anchor: place, head: place, column: None }
    }

    pub fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    pub fn moved(&self, to: usize, extend: bool) -> Caret {
        Caret { anchor: if extend { self.anchor } else { to }, head: to, column: None }
    }
}

/// Số dòng đã thay đổi từ một dòng, để màn hình chỉ tính lại chỗ đó.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Change {
    pub line: usize,
    /// Số dấu xuống dòng đã bỏ và đã thêm.
    pub removed: usize,
    pub added: usize,
}

#[derive(Debug)]
struct Edit {
    /// Vị trí trước khi sửa.
    at: usize,
    removed: String,
    inserted: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Manner {
    Typing,
    Erasing,
    Other,
}

#[derive(Debug)]
struct Step {
    /// Các bước cùng nhóm được hoàn tác một lần.
    group: u64,
    number: u64,
    edits: Vec<Edit>,
    before: Vec<Caret>,
    after: Vec<Caret>,
}

pub struct Document {
    rope: Rope,
    carets: Vec<Caret>,
    /// Con trỏ chính: màn hình đi theo nó.
    main: usize,
    pub coding: Coding,
    pub newline: Newline,
    saved_as: (Coding, Newline),
    /// File mở ra có lẫn nhiều kiểu xuống dòng.
    pub mixed: bool,
    /// Có byte không hợp bảng mã và đã thành dấu �: lưu lại là mất hẳn chúng.
    pub broken: bool,
    done: Vec<Step>,
    undone: Vec<Step>,
    counter: u64,
    saved: u64,
    /// Số của bước cũ nhất đã bỏ bớt: hoàn tác hết cũng chỉ về tới đó.
    base: u64,
    /// Mọi bước đang làm thuộc về một nhóm này, để hoàn tác một lần.
    bundle: Option<u64>,
    last: Option<(Manner, Instant)>,
    revision: u64,
    changes: Vec<Change>,
    marks: BTreeSet<usize>,
    whole: Option<(u64, Arc<String>)>,
}

impl Default for Document {
    fn default() -> Document {
        Document::from_text("")
    }
}

/// Đổi mọi kiểu xuống dòng thành LF.
fn plain(text: String) -> String {
    if text.contains('\r') { text.replace("\r\n", "\n").replace('\r', "\n") } else { text }
}

impl Document {
    pub fn from_text(text: &str) -> Document {
        let (coding, newline) = (Coding::Utf8, if cfg!(windows) { Newline::Windows } else { Newline::Unix });
        Document {
            rope: Rope::from_str(&plain(text.to_owned())),
            carets: vec![Caret::at(0)],
            main: 0,
            coding,
            newline,
            saved_as: (coding, newline),
            mixed: false,
            broken: false,
            done: Vec::new(),
            undone: Vec::new(),
            counter: 0,
            saved: 0,
            base: 0,
            bundle: None,
            last: None,
            revision: 0,
            changes: Vec::new(),
            marks: BTreeSet::new(),
            whole: None,
        }
    }

    pub fn from_bytes(bytes: Vec<u8>, coding: Option<Coding>) -> Document {
        let valid = std::str::from_utf8(&bytes).is_ok();
        // Dấu � có sẵn trong file UTF-16 không phải là chỗ đọc hỏng.
        let real = if valid && !bytes.contains(&0) { 0 } else { bytes.chunks_exact(2).filter(|b| matches!(b, [0xfd, 0xff] | [0xff, 0xfd])).count() };
        let read = fc_csv::decode(bytes, coding);
        let (text, coding) = (read.0, read.1);
        let broken = match coding {
            Coding::Utf8 | Coding::Utf8Mark => !valid,
            Coding::Utf16Little | Coding::Utf16Big => text.matches('\u{fffd}').count() > real,
            Coding::Other(_) => text.contains('\u{fffd}'),
        };
        let newline = if text.contains(['\r', '\n']) { fc_csv::newline_of(&text) } else if cfg!(windows) { Newline::Windows } else { Newline::Unix };
        let (windows, all, mac) = (text.matches("\r\n").count(), text.matches('\n').count(), text.matches('\r').count());
        let mixed = [windows, all - windows, mac - windows].iter().filter(|n| **n > 0).count() > 1;
        let mut document = Document::from_text("");
        document.rope = Rope::from_str(&plain(text));
        (document.coding, document.newline, document.saved_as, document.mixed, document.broken) = (coding, newline, (coding, newline), mixed, broken);
        document
    }

    pub fn open(path: &Path, coding: Option<Coding>) -> Result<Document> {
        let name = || path.display().to_string();
        if path.metadata().with_context(name)?.len() > LARGEST {
            bail!("{} {}", tr("This file is too big to edit:", "File này quá lớn để sửa:"), name());
        }
        Ok(Document::from_bytes(std::fs::read(path).with_context(name)?, coding))
    }

    /// Nội dung theo bảng mã và kiểu xuống dòng của file.
    pub fn bytes(&self) -> Result<Vec<u8>> {
        let mut out = self.coding.mark().to_vec();
        let mut piece = String::new();
        let mut flush = |piece: &mut String| {
            let missing = self.coding.encode(piece, &mut out);
            piece.clear();
            missing.map_or(Ok(()), |c| Err(anyhow::anyhow!("{} {c}  (U+{:04X}). {}", tr("This encoding has no letter", "Bảng mã này không có chữ"), c as u32, tr("Choose UTF-8 to keep every letter.", "Hãy chọn UTF-8 để giữ đủ mọi chữ."))))
        };
        for line in self.rope.lines() {
            let start = piece.len();
            for chunk in line.chunks() {
                piece.push_str(chunk);
            }
            if piece[start..].ends_with('\n') {
                piece.pop();
                piece.push_str(self.newline.text());
            }
            if piece.len() > 1 << 16 {
                flush(&mut piece)?;
            }
        }
        flush(&mut piece)?;
        Ok(out)
    }

    /// Ổ đầy hay mất điện giữa chừng thì trên đĩa vẫn còn một bản đầy đủ.
    pub fn save(&mut self, path: &Path) -> Result<()> {
        let data = self.bytes()?;
        fc_csv::write_over(path, |file| Ok(file.write_all(&data)?))?;
        self.mark_saved();
        Ok(())
    }

    pub fn mark_saved(&mut self) {
        self.saved = self.now();
        self.saved_as = (self.coding, self.newline);
        self.mixed = false;
        self.last = None;
    }

    /// Có ký tự 0 là file chương trình, ảnh...: lưu lại dạng chữ sẽ làm hỏng nó.
    pub fn is_binary(&self) -> bool {
        self.rope.chunks().any(|c| c.as_bytes().contains(&0))
    }

    /// Coi như chưa lưu, với nội dung lấy lại từ lần mở trước.
    pub fn mark_unsaved(&mut self) {
        self.saved = u64::MAX;
    }

    fn now(&self) -> u64 {
        self.done.last().map_or(self.base, |s| s.number)
    }

    pub fn is_changed(&self) -> bool {
        self.now() != self.saved || self.saved_as != (self.coding, self.newline)
    }

    /// Đổi mỗi khi nội dung đổi.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    pub fn len(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn line_of(&self, place: usize) -> usize {
        self.rope.char_to_line(place.min(self.len()))
    }

    pub fn line_start(&self, line: usize) -> usize {
        self.rope.line_to_char(line.min(self.lines()))
    }

    /// Cuối dòng, không kể dấu xuống dòng.
    pub fn line_end(&self, line: usize) -> usize {
        if line + 1 >= self.lines() { self.len() } else { self.rope.line_to_char(line + 1) - 1 }
    }

    /// Chữ của dòng, không kể dấu xuống dòng.
    pub fn line(&self, line: usize) -> Cow<'_, str> {
        self.slice(self.line_start(line)..self.line_end(line))
    }

    pub fn slice(&self, range: Range<usize>) -> Cow<'_, str> {
        self.rope.slice(range).into()
    }

    pub fn char_at(&self, place: usize) -> Option<char> {
        self.rope.get_char(place)
    }

    /// Cả văn bản thành một chuỗi, giữ lại tới lần sửa sau.
    pub fn whole(&mut self) -> Arc<String> {
        if let Some((_, text)) = self.whole.as_ref().filter(|(revision, _)| *revision == self.revision) {
            return text.clone();
        }
        let text = Arc::new(self.rope.to_string());
        self.whole = Some((self.revision, text.clone()));
        text
    }

    pub fn carets(&self) -> &[Caret] {
        &self.carets
    }

    pub fn caret(&self) -> Caret {
        self.carets[self.main]
    }

    /// Đặt con trỏ; con trỏ chính là cái cuối trong danh sách đưa vào. Các vùng chọn chồng nhau được gộp lại.
    pub fn set_carets(&mut self, carets: Vec<Caret>) {
        let Some(main) = carets.last().copied() else { return };
        let most = self.len();
        let mut list: Vec<Caret> = carets.into_iter().map(|c| Caret { anchor: c.anchor.min(most), head: c.head.min(most), column: c.column }).collect();
        list.sort_by_key(|c| (c.range().start, c.range().end));
        let mut merged: Vec<Caret> = Vec::with_capacity(list.len());
        for caret in list {
            match merged.last_mut() {
                Some(last) if caret.range().start < last.range().end || caret.range().start == last.range().start || caret.range().start == last.range().end && (caret.is_empty() || last.is_empty()) => {
                    let (start, end) = (last.range().start, last.range().end.max(caret.range().end));
                    let forward = last.head >= last.anchor && !last.is_empty() || caret.head >= caret.anchor;
                    *last = Caret { anchor: if forward { start } else { end }, head: if forward { end } else { start }, column: None };
                }
                _ => merged.push(caret),
            }
        }
        let head = main.head.min(most);
        self.main = merged.iter().position(|c| c.head == head).or_else(|| merged.iter().position(|c| c.range().contains(&head) || c.range().end == head)).unwrap_or(merged.len() - 1);
        self.carets = merged;
        self.last = None;
    }

    pub fn selected(&self) -> String {
        let parts: Vec<Cow<str>> = self.carets.iter().filter(|c| !c.is_empty()).map(|c| self.slice(c.range())).collect();
        parts.join("\n")
    }

    /// Thay các đoạn chữ, xếp tăng dần và không chồng nhau. `after`: con trỏ sau khi sửa; trống thì đứng sau chữ mới.
    pub(crate) fn replace(&mut self, parts: Vec<(Range<usize>, String)>, after: Option<Vec<Caret>>, manner: Manner) {
        let mut parts: Vec<_> = parts.into_iter().filter(|(range, text)| !range.is_empty() || !text.is_empty()).collect();
        if parts.is_empty() {
            if let Some(after) = after {
                self.set_carets(after);
            }
            return;
        }
        // Hoàn tác tính lại vị trí từ đầu tới cuối, nên các đoạn lộn xộn hay chồng nhau sẽ làm hỏng văn bản.
        if parts.windows(2).any(|p| p[0].0.end > p[1].0.start) {
            debug_assert!(false, "các đoạn phải xếp tăng dần và không chồng nhau");
            parts.sort_by_key(|(range, _)| (range.start, range.end));
            let mut end = 0;
            parts.retain(|(range, _)| {
                let fits = range.start >= end;
                end = end.max(range.end);
                fits
            });
        }
        let now = Instant::now();
        let joined = manner != Manner::Other && self.last.is_some_and(|(last, at)| last == manner && now - at < TOGETHER) && !parts.iter().any(|(_, t)| t.contains('\n'));
        let before = self.carets.clone();
        let edits: Vec<Edit> = parts.into_iter().map(|(range, inserted)| Edit { at: range.start, removed: self.slice(range).into_owned(), inserted }).collect();
        let ends = self.apply(&edits, false);
        self.set_carets(after.unwrap_or_else(|| ends.into_iter().map(Caret::at).collect()));
        self.counter += 1;
        let group = self.bundle.unwrap_or_else(|| self.done.last().filter(|_| joined).map_or(self.counter, |s| s.group));
        self.done.push(Step { group, number: self.counter, edits, before, after: self.carets.clone() });
        // Bỏ cả nhóm một lúc, không thì lần hoàn tác cuối chỉ trả lại được một phần.
        // Nhóm rất dài (một macro) thì đợi có đủ bước mới hơn rồi mới bỏ.
        let count = if self.done.len() > MOST_STEPS && self.done[0].group != group { self.done.iter().take_while(|s| s.group == self.done[0].group).count() } else { 0 };
        if count > 0 && self.done.len() - count >= MOST_STEPS / 2 {
            self.base = self.done.drain(..count).next_back().map_or(self.base, |s| s.number);
        }
        self.undone.clear();
        self.last = Some((manner, now));
    }

    /// Làm hoặc làm ngược các chỗ sửa, từ cuối lên đầu để vị trí phía trước không đổi. Trả về cuối mỗi chỗ vừa sửa.
    fn apply(&mut self, edits: &[Edit], back: bool) -> Vec<usize> {
        let mut shift = 0isize;
        let places: Vec<usize> = edits
            .iter()
            .map(|e| {
                let (out, new) = (e.removed.chars().count(), e.inserted.chars().count());
                let at = if back { e.at.wrapping_add_signed(shift) } else { e.at };
                shift += new as isize - out as isize;
                at
            })
            .collect();
        for (edit, at) in edits.iter().zip(&places).rev() {
            let (out, new) = if back { (&edit.inserted, &edit.removed) } else { (&edit.removed, &edit.inserted) };
            let line = self.rope.char_to_line(*at);
            let whole_start = self.rope.line_to_char(line) == *at;
            self.rope.remove(*at..*at + out.chars().count());
            self.rope.insert(*at, new);
            let change = Change { line, removed: out.matches('\n').count(), added: new.matches('\n').count() };
            self.shift_marks(change, whole_start);
            self.changes.push(change);
        }
        self.revision += 1;
        let mut shift = 0isize;
        edits
            .iter()
            .map(|e| {
                let (out, new) = (e.removed.chars().count(), e.inserted.chars().count());
                let (start, out, new) = if back { (e.at, new, out) } else { (e.at.wrapping_add_signed(shift), out, new) };
                shift += new as isize - out as isize;
                start + new
            })
            .collect()
    }

    fn shift_marks(&mut self, change: Change, from_start: bool) {
        if change.removed == change.added || self.marks.is_empty() {
            return;
        }
        // Chèn ở đầu dòng thì chính dòng đó bị đẩy xuống.
        let first = if from_start { change.line } else { change.line + 1 };
        let moved = self.marks.split_off(&first);
        self.marks.extend(moved.into_iter().filter(|m| *m >= first + change.removed).map(|m| m - change.removed + change.added));
    }

    /// Mọi chỗ sửa từ đây tới `false` được hoàn tác một lần.
    pub fn bundle(&mut self, on: bool) {
        self.counter += 1;
        self.bundle = on.then_some(self.counter);
        self.last = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.done.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.undone.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(group) = self.done.last().map(|s| s.group) else { return false };
        while self.done.last().is_some_and(|s| s.group == group) {
            let Some(step) = self.done.pop() else { break };
            self.apply(&step.edits, true);
            self.carets = step.before.clone();
            self.main = self.carets.len() - 1;
            self.undone.push(step);
        }
        self.last = None;
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(group) = self.undone.last().map(|s| s.group) else { return false };
        while self.undone.last().is_some_and(|s| s.group == group) {
            let Some(step) = self.undone.pop() else { break };
            self.apply(&step.edits, false);
            self.carets = step.after.clone();
            self.main = self.carets.len() - 1;
            self.done.push(step);
        }
        self.last = None;
        true
    }

    /// Thay cả văn bản, chỉ sửa đúng khúc khác nhau để giữ con trỏ và dấu trang.
    pub fn set_text(&mut self, text: &str) {
        let text = plain(text.to_owned());
        let old = self.whole();
        let front: usize = old.chars().zip(text.chars()).take_while(|(a, b)| a == b).count();
        let (old_count, new_count) = (self.len(), text.chars().count());
        let back: usize = old.chars().rev().zip(text.chars().rev()).take(old_count.min(new_count) - front).take_while(|(a, b)| a == b).count();
        if front + back == old_count && old_count == new_count {
            return;
        }
        let piece: String = text.chars().skip(front).take(new_count - front - back).collect();
        let keep = |place: usize| if place <= front { place } else if place >= old_count - back { place + new_count - old_count } else { front + piece.chars().count() };
        let after = self.carets.iter().map(|c| Caret { anchor: keep(c.anchor), head: keep(c.head), column: None }).collect();
        self.replace(vec![(front..old_count - back, piece.clone())], Some(after), Manner::Other);
    }

    pub fn marks(&self) -> &BTreeSet<usize> {
        &self.marks
    }

    pub fn set_marks(&mut self, marks: impl IntoIterator<Item = usize>) {
        let lines = self.lines();
        self.marks = marks.into_iter().filter(|m| *m < lines).collect();
    }

    pub fn toggle_mark(&mut self, line: usize) {
        if !self.marks.remove(&line) {
            self.marks.insert(line);
        }
    }

    /// Dấu trang kế tiếp, hết thì vòng lại.
    pub fn next_mark(&self, line: usize, back: bool) -> Option<usize> {
        if back {
            self.marks.range(..line).next_back().or(self.marks.last()).copied()
        } else {
            self.marks.range(line + 1..).next().or(self.marks.first()).copied()
        }
    }

    /// Ký tự trước hoặc sau, tính cả chữ ghép từ nhiều mã như chữ có dấu rời hay hình mặt người.
    pub fn neighbour(&self, place: usize, back: bool) -> usize {
        let line = self.line_of(place);
        let (start, end) = (self.line_start(line), self.line_end(line));
        if back {
            if place == start {
                return start.saturating_sub(1);
            }
            // Chỉ nhìn một khúc ngắn phía trước: dòng có thể dài hàng triệu chữ.
            let text = self.slice(start.max(place.saturating_sub(64))..place);
            place - text.graphemes(true).next_back().map_or(1, |g| g.chars().count())
        } else {
            if place == end {
                return (end + 1).min(self.len());
            }
            let text = self.slice(place..end.min(place + 64));
            place + text.graphemes(true).next().map_or(1, |g| g.chars().count())
        }
    }

    /// Đầu hoặc cuối của từ, để nhảy từng từ.
    pub fn word_edge(&self, place: usize, back: bool) -> usize {
        let mut at = place;
        let step = |at: usize| if back { at.checked_sub(1).and_then(|p| self.char_at(p)) } else { self.char_at(at) };
        let go = |at: usize| if back { at - 1 } else { at + 1 };
        let Some(first) = step(at) else { return at };
        if first == '\n' {
            return go(at);
        }
        if back {
            while step(at).is_some_and(|c| kind(c) == Kind::Space) {
                at = go(at);
            }
        }
        if let Some(wanted) = step(at).filter(|c| *c != '\n').map(kind) {
            while step(at).is_some_and(|c| c != '\n' && kind(c) == wanted) {
                at = go(at);
            }
        }
        if !back {
            while step(at).is_some_and(|c| c != '\n' && kind(c) == Kind::Space) {
                at = go(at);
            }
        }
        at
    }

    /// Từ nằm dưới vị trí này.
    pub fn word_at(&self, place: usize) -> Range<usize> {
        let here = self.char_at(place).filter(|c| *c != '\n' && kind(*c) == Kind::Word);
        let place = if here.is_none() && place > 0 && self.char_at(place - 1).is_some_and(|c| kind(c) == Kind::Word) { place - 1 } else { place };
        let Some(wanted) = self.char_at(place).filter(|c| *c != '\n').map(kind) else { return place..place };
        let same = |p: usize| self.char_at(p).is_some_and(|c| c != '\n' && kind(c) == wanted);
        let mut range = place..place + 1;
        while range.start > 0 && same(range.start - 1) {
            range.start -= 1;
        }
        while same(range.end) {
            range.end += 1;
        }
        range
    }

    /// Dấu ngoặc ở cạnh vị trí này và dấu ngoặc khớp với nó.
    pub fn matching_bracket(&self, place: usize) -> Option<(usize, Option<usize>)> {
        const PAIRS: [(char, char); 3] = [('(', ')'), ('[', ']'), ('{', '}')];
        let bracket = |p: usize| self.char_at(p).and_then(|c| PAIRS.iter().find(|(a, b)| *a == c || *b == c).map(|pair| (p, c, *pair)));
        let (at, c, (open, close)) = place.checked_sub(1).and_then(bracket).or_else(|| bracket(place))?;
        let forward = c == open;
        let mut depth = 0i32;
        // Xa hơn mức này thì thôi, để gõ không bị khựng.
        const FAR: usize = 200_000;
        let mut check = |offset: usize, other: char| {
            depth += i32::from(other == open) - i32::from(other == close);
            (depth == 0).then_some(offset)
        };
        let found = if forward {
            self.rope.chars_at(at).take(FAR).enumerate().find_map(|(i, c)| check(i, c)).map(|i| at + i)
        } else {
            self.rope.chars_at(at + 1).reversed().take(FAR).enumerate().find_map(|(i, c)| check(i, c)).map(|i| at - i)
        };
        Some((at, found))
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Kind {
    Space,
    Word,
    Mark,
}

pub(crate) fn kind(c: char) -> Kind {
    if c.is_whitespace() {
        Kind::Space
    } else if c.is_alphanumeric() || c == '_' || matches!(c, '\u{300}'..='\u{36f}') {
        Kind::Word
    } else {
        Kind::Mark
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(document: &mut Document, text: &str) {
        let parts = document.carets().iter().map(|c| (c.range(), text.to_owned())).collect();
        document.replace(parts, None, Manner::Typing);
    }

    #[test]
    fn typing_at_many_carets_and_undoing() {
        let mut d = Document::from_text("một\nhai\nba");
        d.set_carets(vec![Caret::at(0), Caret { anchor: 4, head: 7, column: None }, Caret::at(10)]);
        typed(&mut d, "ă");
        typed(&mut d, "é");
        assert_eq!(d.rope().to_string(), "ăémột\năé\nbaăé");
        assert_eq!(d.carets().iter().map(|c| c.head).collect::<Vec<_>>(), [2, 8, 13]);
        assert!(d.is_changed() && d.undo() && !d.is_changed());
        assert_eq!(d.rope().to_string(), "một\nhai\nba");
        assert_eq!(d.carets().len(), 3);
        assert!(d.redo() && !d.redo());
        assert_eq!(d.rope().to_string(), "ăémột\năé\nbaăé");
        d.mark_saved();
        d.undo();
        assert!(d.is_changed());
    }

    #[test]
    fn changes_tell_which_lines_moved() {
        let mut d = Document::from_text("a\nb\nc\nd");
        d.set_marks([0, 2, 3]);
        d.replace(vec![(0..1, "x\ny".into()), (4..6, String::new())], None, Manner::Other);
        assert_eq!(d.rope().to_string(), "x\ny\nb\nd");
        assert_eq!(d.take_changes(), [Change { line: 2, removed: 1, added: 0 }, Change { line: 0, removed: 0, added: 1 }]);
        assert_eq!(d.marks().iter().copied().collect::<Vec<_>>(), [1, 3]);
        d.undo();
        assert_eq!(d.rope().to_string(), "a\nb\nc\nd");
    }

    #[test]
    fn files_keep_their_encoding_and_line_ends() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("thử.txt");
        for (bytes, coding) in [("xin chào\r\nbạn\r\n".as_bytes().to_vec(), Coding::Utf8), ([0xff, 0xfe].into_iter().chain("một\nhai".encode_utf16().flat_map(u16::to_le_bytes)).collect(), Coding::Utf16Little), (b"\xef\xbb\xbfa\rb\r".to_vec(), Coding::Utf8Mark)] {
            std::fs::write(&path, &bytes).unwrap();
            let mut d = Document::open(&path, None).unwrap();
            assert!(d.coding == coding && !d.mixed && !d.is_changed() && !d.rope().to_string().contains('\r'));
            d.save(&path).unwrap();
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        assert!(Document::from_bytes(b"a\r\nb\nc\r\n".to_vec(), None).mixed);
        let mut d = Document::from_text("漢");
        d.coding = Coding::all().into_iter().find(|c| c.name() == "windows-1252").unwrap();
        assert!(d.is_changed() && d.save(&path).unwrap_err().to_string().contains('漢'));
        assert_eq!(std::fs::read(&path).unwrap(), b"\xef\xbb\xbfa\rb\r");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn unreadable_bytes_are_noticed() {
        let thai = Coding::all().into_iter().find(|c| c.name() == "windows-874").unwrap();
        let broken = |bytes: &[u8], coding| Document::from_bytes(bytes.to_vec(), coding).broken;
        assert!(broken(b"m\xf4t", Some(Coding::Utf8)) && !broken("một \u{fffd}".as_bytes(), None));
        assert!(!broken(b"m\xf4t", Some(thai)) && broken(b"a\xdb", Some(thai)));
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("a\u{fffd}".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert!(!broken(&wide, None) && broken(&[&wide[..], &[0x41]].concat(), None));
        assert!(Document::from_bytes([vec![b'a'; 300_000], vec![0]].concat(), Some(Coding::Utf8)).is_binary());
    }

    #[test]
    fn forgotten_steps_still_count_as_changes() {
        let mut d = Document::from_text("");
        for _ in 0..MOST_STEPS + 10 {
            d.replace(vec![(0..0, "x\n".into())], None, Manner::Other);
        }
        while d.undo() {}
        assert!(d.len() == 20 && d.is_changed());
        d.mark_saved();
        assert!(!d.is_changed() && d.redo() && d.is_changed());
        // Cả một macro dài là một lần hoàn tác.
        let before = d.rope().to_string();
        d.bundle(true);
        for _ in 0..MOST_STEPS + 10 {
            d.replace(vec![(0..0, "y".into())], None, Manner::Other);
        }
        d.bundle(false);
        d.replace(vec![(0..0, "z".into())], None, Manner::Other);
        assert!(d.undo() && d.undo());
        assert_eq!(d.rope().to_string(), before);
    }

    #[cfg(unix)]
    #[test]
    fn saving_keeps_links_and_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let (real, link) = (folder.path().join("thật"), folder.path().join("liên kết"));
        std::fs::write(&real, "nội dung dài hơn").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        Document::from_text("ngắn").save(&link).unwrap();
        assert!(link.symlink_metadata().unwrap().file_type().is_symlink());
        assert_eq!((std::fs::read_to_string(&real).unwrap().as_str(), real.metadata().unwrap().permissions().mode() & 0o777), ("ngắn", 0o600));
    }

    #[test]
    fn moving_by_letters_and_words() {
        let d = Document::from_text("e\u{301}a 👨‍👩‍👧 x\nchào_bạn  +=1");
        assert_eq!((d.neighbour(0, false), d.neighbour(2, true), d.neighbour(4, false), d.neighbour(9, true)), (2, 0, 9, 4));
        let start = d.line_start(1);
        assert_eq!((d.neighbour(start, true), d.neighbour(start - 1, false)), (start - 1, start));
        assert_eq!(d.word_edge(start, false), start + 10);
        assert_eq!(d.word_edge(start + 10, true), start);
        assert_eq!(d.word_at(start + 3), start..start + 8);
        assert_eq!(d.word_at(start + 8), start..start + 8);
        assert_eq!(d.word_at(start + 10), start + 10..start + 12);
    }

    #[test]
    fn brackets() {
        let d = Document::from_text("f(a[1], {b}) )");
        assert_eq!(d.matching_bracket(1), Some((1, Some(11))));
        assert_eq!(d.matching_bracket(12), Some((11, Some(1))));
        assert_eq!(d.matching_bracket(14), Some((13, None)));
        assert_eq!(d.matching_bracket(0), None);
    }

    #[test]
    fn carets_never_overlap() {
        let mut d = Document::from_text("0123456789");
        let c = |anchor, head| Caret { anchor, head, column: None };
        d.set_carets(vec![c(5, 8), c(2, 6), Caret::at(2), Caret::at(99)]);
        assert_eq!(d.carets(), [c(2, 8), Caret::at(10)]);
        assert_eq!(d.caret().head, 10);
        d.set_carets(vec![c(0, 2), c(2, 4)]);
        assert_eq!(d.carets().len(), 2);
    }

    #[test]
    fn reloading_keeps_the_place() {
        let mut d = Document::from_text("một\nhai\nba\nbốn");
        d.set_marks([3]);
        d.set_carets(vec![Caret::at(13)]);
        d.set_text("một\nhai rưỡi\nthêm\r\nba\nbốn");
        assert_eq!(d.rope().to_string(), "một\nhai rưỡi\nthêm\nba\nbốn");
        assert_eq!((d.line_of(d.caret().head), d.marks().contains(&4)), (4, true));
        let revision = d.revision();
        d.set_text("một\nhai rưỡi\nthêm\nba\nbốn");
        assert_eq!(d.revision(), revision);
        d.undo();
        assert_eq!(d.rope().to_string(), "một\nhai\nba\nbốn");
    }
}
