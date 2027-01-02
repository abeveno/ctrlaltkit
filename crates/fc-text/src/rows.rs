//! Chia dòng thành các hàng trên màn hình. Màn hình là lưới ô đều nhau: chữ thường một ô, chữ Hán hai ô.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use rayon::prelude::*;
use unicode_width::UnicodeWidthChar;

use crate::document::{Change, Document, Kind, kind};

/// Không tự xuống dòng thì dòng dài hơn mức này vẫn được chia, để file chỉ có một dòng khổng lồ vẫn mở được.
const LONGEST: usize = 4000;

/// Số ô của ký tự khi đứng ở cột này.
pub fn cells(c: char, column: usize, tab: usize) -> usize {
    match c {
        '\t' => tab - column % tab,
        c if c.is_control() => 1,
        c => c.width().unwrap_or(1),
    }
}

/// Chỗ bắt đầu của từng hàng, tính bằng ký tự từ đầu dòng. Luôn có số 0 đầu tiên.
fn breaks(line: &str, width: usize, tab: usize) -> Vec<usize> {
    let mut starts = vec![0];
    // Dòng ngắn thì chắc chắn vừa, khỏi đếm.
    if line.len() <= width && !line.contains('\t') {
        return starts;
    }
    let (mut column, mut start) = (0, 0);
    // Chỗ ngắt tốt gần nhất: ký tự ngay sau khoảng trắng, và cột của nó.
    let mut gap: Option<(usize, usize)> = None;
    for (index, c) in line.chars().enumerate() {
        let wide = cells(c, column, tab);
        if column + wide > width && index > start {
            (start, column) = match gap.filter(|(at, _)| *at > start) {
                Some((at, before)) => (at, column - before),
                None => (index, 0),
            };
            starts.push(start);
            gap = None;
        }
        column += cells(c, column, tab);
        if kind(c) == Kind::Space || wide == 2 {
            gap = Some((index + 1, column));
        }
    }
    starts
}

/// Một hàng trên màn hình.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub line: usize,
    /// Hàng thứ mấy của dòng.
    pub part: usize,
    /// Các ký tự của hàng trong cả văn bản.
    pub chars: Range<usize>,
}

pub struct Rows {
    /// Số ô mỗi hàng; 0 là không tự xuống dòng.
    wrap: usize,
    tab: usize,
    /// Số hàng của từng dòng, chưa kể đang gấp hay không.
    counts: Vec<u32>,
    /// Các đoạn đang gấp: dòng đầu vẫn hiện, các dòng sau tới dòng cuối bị ẩn.
    folds: Vec<(usize, usize)>,
    /// Số hàng hiện ra phía trên mỗi dòng.
    above: Vec<u32>,
    /// Chỗ ngắt của dòng vừa hỏi: màn hình hỏi cùng một dòng dài nhiều lần liền.
    last: RefCell<Option<(usize, Rc<Vec<usize>>)>>,
}

impl Rows {
    pub fn new(document: &Document, wrap: usize, tab: usize) -> Rows {
        let mut rows = Rows { wrap, tab: tab.max(1), counts: Vec::new(), folds: Vec::new(), above: Vec::new(), last: RefCell::default() };
        rows.measure(document);
        rows
    }

    fn width(&self) -> usize {
        if self.wrap == 0 { LONGEST } else { self.wrap.max(4) }
    }

    fn measure(&mut self, document: &Document) {
        let (width, tab, rope) = (self.width(), self.tab, document.rope());
        let count = |line: usize| {
            let slice = rope.line(line);
            // Ngắn tới mức toàn dấu tab cũng vừa thì khỏi chia.
            if slice.len_bytes() * tab <= width { 1 } else { breaks(&document.line(line), width, tab).len() as u32 }
        };
        self.counts = if document.lines() > 10_000 { (0..document.lines()).into_par_iter().map(count).collect() } else { (0..document.lines()).map(count).collect() };
        self.sum();
    }

    fn breaks(&self, document: &Document, line: usize) -> Rc<Vec<usize>> {
        let mut last = self.last.borrow_mut();
        match &*last {
            Some((known, found)) if *known == line => found.clone(),
            _ => {
                let found = Rc::new(breaks(&document.line(line), self.width(), self.tab));
                *last = Some((line, found.clone()));
                found
            }
        }
    }

    fn sum(&mut self) {
        *self.last.get_mut() = None;
        self.above.clear();
        self.above.reserve(self.counts.len() + 1);
        let mut total = 0;
        let mut folds = self.folds.iter().peekable();
        for (line, count) in self.counts.iter().enumerate() {
            while folds.peek().is_some_and(|(_, last)| *last < line) {
                folds.next();
            }
            self.above.push(total);
            if !folds.peek().is_some_and(|(first, last)| *first < line && line <= *last) {
                total += count;
            }
        }
        self.above.push(total);
    }

    pub fn set_shape(&mut self, document: &Document, wrap: usize, tab: usize) {
        if (self.wrap, self.tab) != (wrap, tab.max(1)) {
            (self.wrap, self.tab) = (wrap, tab.max(1));
            self.measure(document);
        }
    }

    pub fn tab(&self) -> usize {
        self.tab
    }

    /// Theo các chỗ vừa sửa; chỉ tính lại những dòng đó.
    pub fn follow(&mut self, document: &Document, changes: &[Change]) {
        if changes.is_empty() {
            return;
        }
        // Nhiều chỗ sửa: từng cái được tính theo văn bản ở giữa chừng, nên chỉ dời số dòng rồi đo lại sau.
        let mut dirty: Vec<Range<usize>> = Vec::new();
        for change in changes {
            let end = (change.line + change.removed + 1).min(self.counts.len());
            self.counts.splice(change.line..end, std::iter::repeat_n(0, change.added + 1));
            let shift = |line: usize| if line > change.line + change.removed { line - change.removed + change.added } else { line.min(change.line + change.added) };
            for range in &mut dirty {
                *range = shift(range.start)..shift(range.end.saturating_sub(1)) + 1;
            }
            dirty.push(change.line..change.line + change.added + 1);
            self.folds = self.folds.iter().filter(|(first, last)| *last < change.line || *first > change.line + change.removed || change.removed == 0 && change.added == 0 && *first == change.line).map(|(first, last)| (shift(*first), shift(*last))).collect();
        }
        if self.counts.len() != document.lines() {
            self.measure(document);
            return;
        }
        let (width, tab) = (self.width(), self.tab);
        for line in dirty.into_iter().flatten() {
            self.counts[line] = breaks(&document.line(line), width, tab).len() as u32;
        }
        // Con số 0 còn lại là dòng bị dời khỏi khoảng đã ghi.
        for line in 0..self.counts.len() {
            if self.counts[line] == 0 {
                self.counts[line] = breaks(&document.line(line), width, tab).len() as u32;
            }
        }
        self.sum();
    }

    pub fn total(&self) -> usize {
        self.above.last().map_or(0, |t| *t as usize)
    }

    pub fn is_hidden(&self, line: usize) -> bool {
        self.folds.iter().any(|(first, last)| *first < line && line <= *last)
    }

    /// Hàng thứ `row` từ đầu văn bản.
    pub fn row(&self, document: &Document, row: usize) -> Row {
        let row = row.min(self.total().saturating_sub(1)) as u32;
        let line = self.above[..self.counts.len()].partition_point(|above| *above <= row).saturating_sub(1);
        // Dòng ẩn có cùng số với dòng hiện ngay sau nó: lùi về dòng thật sự có hàng này.
        let line = (0..=line).rev().find(|l| !self.is_hidden(*l)).unwrap_or(0);
        self.part(document, line, (row - self.above[line]) as usize)
    }

    fn part(&self, document: &Document, line: usize, part: usize) -> Row {
        let (start, end) = (document.line_start(line), document.line_end(line));
        if self.counts[line] == 1 {
            return Row { line, part: 0, chars: start..end };
        }
        let breaks = self.breaks(document, line);
        let part = part.min(breaks.len() - 1);
        Row { line, part, chars: start + breaks[part]..breaks.get(part + 1).map_or(end, |b| start + b) }
    }

    /// Hàng và ô của một vị trí. Vị trí trong đoạn đang gấp thì tính vào dòng đầu của đoạn.
    pub fn place(&self, document: &Document, at: usize) -> (usize, usize) {
        let line = document.line_of(at);
        if let Some((first, _)) = self.folds.iter().find(|(first, last)| *first < line && line <= *last) {
            return self.place(document, document.line_end(*first));
        }
        let start = document.line_start(line);
        let offset = at - start;
        let (part, from) = if self.counts[line] == 1 {
            (0, 0)
        } else {
            let breaks = self.breaks(document, line);
            let part = breaks.partition_point(|b| *b <= offset) - 1;
            (part, breaks[part])
        };
        let column = document.slice(start + from..at).chars().fold(0, |column, c| column + cells(c, column, self.tab));
        (self.above[line] as usize + part, column)
    }

    /// Vị trí gần ô này nhất trên một hàng.
    pub fn at(&self, document: &Document, row: usize, cell: usize) -> usize {
        let row = self.row(document, row);
        let (mut column, mut place) = (0, row.chars.start);
        let text = document.slice(row.chars.clone());
        for c in text.chars() {
            let wide = cells(c, column, self.tab);
            // Nửa phải của chữ thì tính là sau chữ.
            if wide > 0 && cell < column + wide.div_ceil(2) {
                return place;
            }
            column += wide;
            place += 1;
        }
        // Cuối hàng bị ngắt giữa chừng cũng là đầu hàng sau: đứng trước chữ cuối để con trỏ ở đúng hàng này.
        if row.chars.end < document.line_end(row.line) && !row.chars.is_empty() { document.neighbour(row.chars.end, true) } else { row.chars.end }
    }

    /// Con trỏ đi lên hoặc xuống `by` hàng, giữ cột.
    pub fn climb(&self, document: &mut Document, by: isize, extend: bool) {
        let carets = document.carets().iter().map(|caret| {
            // Đang chọn mà đi không kèm Shift: đi từ mép của vùng chọn.
            let from = if extend || caret.is_empty() { caret.head } else if by < 0 { caret.range().start } else { caret.range().end };
            let (row, cell) = self.place(document, from);
            let wanted = caret.column.unwrap_or(cell);
            let to = match row.checked_add_signed(by) {
                Some(row) if row < self.total() => self.at(document, row, wanted),
                Some(_) => document.len(),
                None => 0,
            };
            crate::Caret { column: Some(wanted), ..caret.moved(to, extend) }
        });
        let carets = carets.collect();
        document.set_carets(carets);
    }

    /// Chọn theo cột giữa hai góc, tính bằng hàng và ô: mỗi hàng một con trỏ.
    pub fn block(&self, document: &Document, from: (usize, usize), to: (usize, usize)) -> Vec<crate::Caret> {
        let rows = from.0.min(to.0)..=from.0.max(to.0).min(self.total().saturating_sub(1));
        let mut carets: Vec<_> = rows.map(|row| crate::Caret { anchor: self.at(document, row, from.1), head: self.at(document, row, to.1), column: None }).collect();
        // Hàng ngắn hơn mép trái của khối thì không có gì để chọn, nhưng vẫn giữ con trỏ nếu cả khối đều rỗng.
        if carets.iter().any(|c| !c.is_empty()) {
            carets.retain(|c| !c.is_empty());
        }
        if from.0 > to.0 {
            carets.reverse();
        }
        carets
    }

    /// Ô của vị trí tính từ đầu dòng, không kể tự xuống dòng; và ngược lại. Dùng cho chọn theo cột.
    pub fn column(&self, document: &Document, at: usize) -> usize {
        let line = document.line_of(at);
        document.slice(document.line_start(line)..at).chars().fold(0, |column, c| column + cells(c, column, self.tab))
    }

    /// Dòng này mở đầu một khối thụt vào sâu hơn, nên gấp được.
    pub fn can_fold(&self, document: &Document, line: usize) -> bool {
        let Some(own) = depth(document, line, self.tab) else { return false };
        (line + 1..document.lines()).take(50).find_map(|l| depth(document, l, self.tab)).is_some_and(|next| next > own)
    }

    fn fold_end(&self, document: &Document, line: usize) -> Option<usize> {
        let own = depth(document, line, self.tab)?;
        let mut last = line;
        for next in line + 1..document.lines() {
            match depth(document, next, self.tab) {
                Some(depth) if depth > own => last = next,
                Some(_) => break,
                None => {}
            }
        }
        (last > line).then_some(last)
    }

    pub fn is_folded(&self, line: usize) -> bool {
        self.folds.iter().any(|(first, _)| *first == line)
    }

    pub fn toggle_fold(&mut self, document: &Document, line: usize) {
        if self.is_folded(line) {
            self.folds.retain(|(first, _)| *first != line);
        } else if let Some(last) = self.fold_end(document, line) {
            self.add_fold(line, last);
        }
        self.sum();
    }

    /// Đoạn nằm trong đoạn khác thì nhập vào đoạn ngoài.
    fn add_fold(&mut self, line: usize, last: usize) {
        self.folds.retain(|(first, _)| *first < line || *first > last);
        self.folds.push((line, last));
        self.folds.sort_unstable();
    }

    /// Gấp mọi khối ngoài cùng, hoặc mở hết.
    pub fn fold_all(&mut self, document: &Document, close: bool) {
        self.folds.clear();
        let mut line = 0;
        while close && line < document.lines() {
            let last = if self.can_fold(document, line) { self.fold_end(document, line) } else { None };
            if let Some(last) = last {
                self.folds.push((line, last));
            }
            line = last.unwrap_or(line) + 1;
        }
        self.sum();
    }

    /// Mở các đoạn đang giấu dòng này.
    pub fn reveal(&mut self, line: usize) {
        let before = self.folds.len();
        self.folds.retain(|(first, last)| !(*first < line && line <= *last));
        if self.folds.len() != before {
            self.sum();
        }
    }
}

/// Độ thụt của dòng; trống khi dòng chỉ có khoảng trắng.
fn depth(document: &Document, line: usize, tab: usize) -> Option<usize> {
    let mut column = 0;
    for c in document.rope().line(line).chars() {
        match c {
            ' ' | '\t' => column += cells(c, column, tab),
            '\n' => return None,
            _ => return Some(column),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Caret;
    use crate::{Command, Scene, perform};

    fn texts(document: &Document, rows: &Rows) -> Vec<String> {
        (0..rows.total()).map(|r| document.slice(rows.row(document, r).chars).into_owned()).collect()
    }

    #[test]
    fn long_lines_break_between_words() {
        let d = Document::from_text("một hai ba bốn\n\nabcdefghijkl\n漢字漢字漢");
        let rows = Rows::new(&d, 8, 4);
        assert_eq!(texts(&d, &rows), ["một hai ", "ba bốn", "", "abcdefgh", "ijkl", "漢字漢字", "漢"]);
        assert_eq!(rows.place(&d, 8), (1, 0));
        assert_eq!(rows.place(&d, 10), (1, 2));
        assert_eq!(rows.at(&d, 1, 2), 10);
        assert_eq!(rows.at(&d, 0, 99), 7);
        assert_eq!(rows.at(&d, 1, 99), 14);
        let end = d.len();
        assert_eq!(rows.place(&d, end), (6, 2));
        assert_eq!((rows.at(&d, 6, 0), rows.at(&d, 6, 1)), (end - 1, end));
    }

    #[test]
    fn tabs_reach_the_next_stop() {
        let d = Document::from_text("a\tb\t\tc");
        let rows = Rows::new(&d, 0, 4);
        assert_eq!((0..=6).map(|p| rows.place(&d, p).1).collect::<Vec<_>>(), [0, 1, 4, 5, 8, 12, 13]);
        assert_eq!((rows.at(&d, 0, 2), rows.at(&d, 0, 3)), (1, 2));
    }

    fn follow(rows: &mut Rows, d: &mut Document) {
        let changes = d.take_changes();
        rows.follow(d, &changes);
    }

    /// Sửa từng chút phải cho đúng kết quả như đo lại từ đầu.
    #[test]
    fn following_edits_matches_measuring_again() {
        let mut d = Document::from_text("một hai ba bốn năm\nsáu\n    bảy tám chín\nmười");
        let mut rows = Rows::new(&d, 9, 4);
        let scene = Scene { tab: 4, ..Scene::default() };
        let places = [3, 19, 0, 25, 7, 40, 12, 30, 1, 22];
        for (turn, place) in places.into_iter().enumerate() {
            d.set_carets(vec![Caret::at(place), Caret { anchor: place + 6, head: place + 9, column: None }]);
            let command = match turn % 4 {
                0 => Command::Type("x\ny dài dài\n".into()),
                1 => Command::Erase { back: true, word: false },
                2 => Command::Type("漢 chữ".into()),
                _ => Command::NewLine,
            };
            perform(&mut d, &scene, &command);
            follow(&mut rows, &mut d);
            let fresh = Rows::new(&d, 9, 4);
            assert_eq!((&rows.counts, &rows.above), (&fresh.counts, &fresh.above), "lượt {turn}");
        }
        while d.undo() {
            follow(&mut rows, &mut d);
            assert_eq!(rows.counts, Rows::new(&d, 9, 4).counts);
        }
    }

    #[test]
    fn folding_hides_the_deeper_lines() {
        let mut d = Document::from_text("fn a() {\n    x\n\n    if y {\n        z\n    }\n}\nfn b() {\n    w\n}");
        let mut rows = Rows::new(&d, 0, 4);
        assert!(rows.can_fold(&d, 0) && !rows.can_fold(&d, 1) && rows.can_fold(&d, 3) && !rows.can_fold(&d, 6));
        rows.toggle_fold(&d, 3);
        rows.toggle_fold(&d, 0);
        assert_eq!(texts(&d, &rows), ["fn a() {", "}", "fn b() {", "    w", "}"]);
        assert_eq!(rows.place(&d, 12), (0, 8));
        assert_eq!(rows.row(&d, 1).line, 6);
        // Sửa phía dưới không mở đoạn đang gấp.
        d.set_carets(vec![Caret::at(d.len())]);
        perform(&mut d, &Scene::default(), &Command::Type("\n!".into()));
        follow(&mut rows, &mut d);
        assert_eq!(rows.total(), 6);
        rows.reveal(4);
        assert_eq!(rows.total(), 11);
        rows.fold_all(&d, true);
        assert_eq!(texts(&d, &rows), ["fn a() {", "}", "fn b() {", "}", "!"]);
        rows.fold_all(&d, false);
        assert_eq!(rows.total(), 11);
    }

    #[test]
    fn climbing_keeps_the_column() {
        let mut d = Document::from_text("một dòng dài\nab\nmột dòng dài");
        let rows = Rows::new(&d, 0, 4);
        d.set_carets(vec![Caret::at(8)]);
        rows.climb(&mut d, 1, false);
        assert_eq!(d.caret().head, 15);
        rows.climb(&mut d, 1, true);
        assert_eq!((d.caret().anchor, d.caret().head), (15, 24));
        rows.climb(&mut d, 1, false);
        assert_eq!(d.caret().head, d.len());
        rows.climb(&mut d, -9, false);
        assert_eq!(d.caret().head, 0);
        let block = rows.block(&d, (0, 1), (2, 4));
        assert_eq!(block.iter().map(|c| c.range()).collect::<Vec<_>>(), [1..4, 14..15, 17..20]);
        assert_eq!(rows.block(&d, (2, 9), (0, 9)).len(), 3);
    }

    #[test]
    fn one_huge_line_is_cut() {
        let d = Document::from_text(&"x".repeat(10_000));
        assert_eq!(Rows::new(&d, 0, 4).total(), 3);
    }
}
