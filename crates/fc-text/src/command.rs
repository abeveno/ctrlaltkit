//! Mọi việc sửa chữ và đưa con trỏ. Ghi lại được thành macro, nên mỗi việc là một giá trị.

use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::document::{Caret, Document, Manner};
use crate::lines::{self, Case, LineJob};
use crate::syntax::Comments;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Command {
    Type(String),
    Paste(String),
    NewLine,
    Erase { back: bool, word: bool },
    Tab,
    Untab,
    Left { word: bool, extend: bool },
    Right { word: bool, extend: bool },
    LineStart { extend: bool },
    LineEnd { extend: bool },
    Top { extend: bool },
    Bottom { extend: bool },
    SelectAll,
    SelectLine,
    /// Chọn từ dưới con trỏ, rồi thêm chỗ kế tiếp giống hệt.
    SelectNext,
    /// Mọi chỗ giống phần đang chọn.
    SelectSame,
    AddCaret { down: bool },
    OneCaret,
    Duplicate,
    DeleteLines,
    MoveLines { down: bool },
    EmptyLine { below: bool },
    Lines(LineJob),
    Case(Case),
    Comment,
    BlockComment,
    /// Chèn số tăng dần, mỗi con trỏ một số.
    Numbers { from: i64, step: i64, digits: usize },
    Undo,
    Redo,
}

/// Cách gõ của file đang mở.
#[derive(Clone, Debug)]
pub struct Scene {
    pub tab: usize,
    /// Phím Tab chèn khoảng trắng.
    pub spaces: bool,
    /// Tự đóng ngoặc và dấu nháy.
    pub pairs: bool,
    pub comments: Comments,
}

impl Default for Scene {
    fn default() -> Scene {
        Scene { tab: 4, spaces: true, pairs: false, comments: Comments::default() }
    }
}

const PAIRS: [(char, char); 5] = [('(', ')'), ('[', ']'), ('{', '}'), ('"', '"'), ('\'', '\'')];

fn count(text: &str) -> usize {
    text.chars().count()
}

/// Các dòng mà con trỏ chạm tới, gộp thành khúc liền nhau.
fn touched(document: &Document) -> Vec<Range<usize>> {
    let mut blocks: Vec<Range<usize>> = Vec::new();
    for caret in document.carets() {
        let range = caret.range();
        let first = document.line_of(range.start);
        let mut last = document.line_of(range.end);
        // Chọn tới đầu dòng sau thì không tính dòng đó.
        if last > first && range.end == document.line_start(last) {
            last -= 1;
        }
        match blocks.last_mut() {
            Some(block) if first <= block.end => block.end = block.end.max(last + 1),
            _ => blocks.push(first..last + 1),
        }
    }
    blocks
}

fn type_text(document: &mut Document, scene: &Scene, text: &str) {
    let mut letters = text.chars();
    let single = letters.next().filter(|_| letters.next().is_none() && scene.pairs);
    let pair = single.and_then(|c| PAIRS.iter().find(|(open, _)| *open == c));
    let carets = document.carets().to_vec();
    if let Some((open, close)) = pair {
        // Đang chọn chữ thì bọc lại thay vì xoá mất.
        if carets.iter().all(|c| !c.is_empty()) {
            let parts = carets.iter().map(|c| (c.range(), format!("{open}{}{close}", document.slice(c.range())))).collect();
            let after = carets.iter().enumerate().map(|(i, c)| Caret { anchor: c.anchor + i * 2 + 1, head: c.head + i * 2 + 1, column: None }).collect();
            return document.replace(parts, Some(after), Manner::Other);
        }
    }
    let next = |c: &Caret| document.char_at(c.head);
    let before = |c: &Caret| c.head.checked_sub(1).and_then(|p| document.char_at(p));
    if let Some(close) = single.filter(|c| PAIRS.iter().any(|(_, close)| close == c)) {
        // Dấu đóng đã có sẵn ngay sau con trỏ: bước qua nó.
        let paired = |c: &Caret| PAIRS.iter().any(|(open, end)| *end == close && before(c).is_some_and(|b| b == *open || close != *open));
        if carets.iter().all(|c| c.is_empty() && next(c) == Some(close) && paired(c)) {
            return document.set_carets(carets.iter().map(|c| Caret::at(c.head + 1)).collect());
        }
    }
    if let Some((open, close)) = pair {
        let free = |c: &Caret| next(c).is_none_or(|n| n.is_whitespace() || ")]},;".contains(n)) && (open != close || before(c).is_none_or(|b| !b.is_alphanumeric() && b != *open));
        if carets.iter().all(|c| c.is_empty() && free(c)) {
            let parts = carets.iter().map(|c| (c.range(), format!("{open}{close}"))).collect();
            let after = carets.iter().enumerate().map(|(i, c)| Caret::at(c.head + i * 2 + 1)).collect();
            return document.replace(parts, Some(after), Manner::Typing);
        }
    }
    document.replace(carets.iter().map(|c| (c.range(), text.to_owned())).collect(), None, Manner::Typing);
}

fn paste(document: &mut Document, text: &str) {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let carets = document.carets().to_vec();
    let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(&text).split('\n').collect();
    // Chép từ nhiều con trỏ rồi dán vào đúng bằng ấy con trỏ: mỗi chỗ một dòng.
    let each = carets.len() > 1 && lines.len() == carets.len();
    let parts = carets.iter().enumerate().map(|(i, c)| (c.range(), if each { lines[i].to_owned() } else { text.clone() })).collect();
    document.replace(parts, None, Manner::Other);
}

/// Giữ độ thụt của dòng trên; sau dấu mở ngoặc thì thụt thêm một bậc.
fn new_line(document: &mut Document, scene: &Scene) {
    let unit = if scene.spaces { " ".repeat(scene.tab) } else { "\t".to_owned() };
    let mut parts = Vec::new();
    let mut after = Vec::new();
    let mut shift = 0isize;
    for caret in document.carets() {
        let range = caret.range();
        let line = document.slice(document.line_start(document.line_of(range.start))..range.start).into_owned();
        let indent: String = line.chars().take_while(|c| matches!(c, ' ' | '\t')).collect();
        let last = line.trim_end().chars().next_back();
        let opens = last.is_some_and(|c| "{[(".contains(c)) || last == Some(':') && line.trim_start().chars().next().is_some_and(char::is_alphabetic) && scene.comments.line == Some("#");
        let closes = document.char_at(range.end).is_some_and(|c| "}])".contains(c));
        let mut text = format!("\n{indent}");
        if opens {
            text.push_str(&unit);
        }
        let place = range.start as isize + shift + count(&text) as isize;
        if opens && closes {
            text.push_str(&format!("\n{indent}"));
        }
        shift += count(&text) as isize - range.len() as isize;
        after.push(Caret::at(place as usize));
        parts.push((range, text));
    }
    document.replace(parts, Some(after), Manner::Other);
}

fn erase(document: &mut Document, scene: &Scene, back: bool, word: bool) {
    let mut parts: Vec<(Range<usize>, String)> = Vec::new();
    for caret in document.carets() {
        let mut range = caret.range();
        if range.is_empty() {
            let at = caret.head;
            if word {
                let edge = document.word_edge(at, back);
                range = at.min(edge)..at.max(edge);
            } else if back {
                let start = document.line_start(document.line_of(at));
                let text = document.slice(start..at);
                range = document.neighbour(at, true)..at;
                // Trong phần thụt đầu dòng, xoá lùi về mốc thụt trước.
                if scene.spaces && !text.is_empty() && text.chars().all(|c| c == ' ') {
                    range.start = at - ((text.len() - 1) % scene.tab + 1);
                }
                // Xoá dấu mở thì bỏ luôn dấu đóng tự thêm.
                let empty_pair = scene.pairs && PAIRS.iter().any(|(open, close)| at > 0 && document.char_at(at - 1) == Some(*open) && document.char_at(at) == Some(*close));
                if empty_pair {
                    range.end = at + 1;
                }
            } else {
                range = at..document.neighbour(at, false);
            }
        }
        // Hai con trỏ gần nhau có thể cùng xoá một khúc.
        if let Some((last, _)) = parts.last_mut() {
            if range.start < last.end {
                last.end = last.end.max(range.end);
                continue;
            }
        }
        parts.push((range, String::new()));
    }
    document.replace(parts, None, Manner::Erasing);
}

/// Sửa phần đầu của từng dòng được chọn; con trỏ dời theo.
fn edit_starts(document: &mut Document, change: impl Fn(&str) -> Option<(usize, usize, String)>) {
    let mut parts = Vec::new();
    for line in touched(document).into_iter().flatten() {
        let start = document.line_start(line);
        if let Some((from, removed, text)) = change(&document.line(line)) {
            parts.push((start + from..start + from + removed, text));
        }
    }
    shift_carets(document, parts);
}

/// Sửa nhiều chỗ nhỏ mà giữ vùng đang chọn.
fn shift_carets(document: &mut Document, parts: Vec<(Range<usize>, String)>) {
    let moved = |place: usize, sticky: bool| {
        let mut shift = 0isize;
        for (range, text) in &parts {
            if range.end < place || range.end == place && !(sticky && range.is_empty()) {
                shift += count(text) as isize - range.len() as isize;
            } else if range.start < place {
                shift += count(text) as isize - (place - range.start) as isize;
            }
        }
        place.saturating_add_signed(shift)
    };
    let after = document.carets().iter().map(|c| {
        // Mép đầu vùng chọn đứng yên khi chèn ngay tại đó, để phần mới cũng nằm trong vùng chọn.
        let (start, end) = (moved(c.range().start, !c.is_empty()), moved(c.range().end, false));
        if c.head < c.anchor { Caret { anchor: end, head: start, column: None } } else { Caret { anchor: start, head: end, column: None } }
    });
    let after = after.collect();
    document.replace(parts, Some(after), Manner::Other);
}

fn tab(document: &mut Document, scene: &Scene) {
    let many = document.carets().iter().any(|c| document.line_of(c.range().start) != document.line_of(c.range().end));
    if many {
        let unit = if scene.spaces { " ".repeat(scene.tab) } else { "\t".to_owned() };
        return edit_starts(document, |line| (!line.trim().is_empty()).then(|| (0, 0, unit.clone())));
    }
    let parts = document.carets().iter().map(|c| {
        let text = document.slice(document.line_start(document.line_of(c.range().start))..c.range().start);
        let column = text.chars().fold(0, |column, c| column + crate::rows::cells(c, column, scene.tab));
        (c.range(), if scene.spaces { " ".repeat(scene.tab - column % scene.tab) } else { "\t".to_owned() })
    });
    let parts = parts.collect();
    document.replace(parts, None, Manner::Typing);
}

fn comment(document: &mut Document, scene: &Scene) {
    let Some(mark) = scene.comments.line else { return block_comment(document, scene) };
    let lines: Vec<String> = touched(document).into_iter().flatten().map(|l| document.line(l).into_owned()).filter(|l| !l.trim().is_empty()).collect();
    let indent = |line: &str| line.chars().take_while(|c| matches!(c, ' ' | '\t')).count();
    if lines.iter().all(|l| l.trim_start().starts_with(mark)) {
        edit_starts(document, |line| {
            let rest = line.trim_start().strip_prefix(mark)?;
            Some((indent(line), count(mark) + usize::from(rest.starts_with(' ')), String::new()))
        });
    } else {
        // Các dấu thẳng hàng với nhau ở chỗ thụt ít nhất.
        let least = lines.iter().map(|l| indent(l)).min().unwrap_or(0);
        edit_starts(document, |line| (!line.trim().is_empty() || lines.is_empty()).then(|| (least.min(indent(line)), 0, format!("{mark} "))));
    }
}

fn block_comment(document: &mut Document, scene: &Scene) {
    let Some((open, close)) = scene.comments.block else { return };
    let mut parts = Vec::new();
    for caret in document.carets() {
        let range = if caret.is_empty() { document.line_start(document.line_of(caret.head))..document.line_end(document.line_of(caret.head)) } else { caret.range() };
        let text = document.slice(range.clone()).into_owned();
        let inner = text.trim().strip_prefix(open).and_then(|t| t.strip_suffix(close));
        let text = match inner {
            Some(inner) => text.replacen(text.trim(), inner.strip_prefix(' ').unwrap_or(inner).strip_suffix(' ').unwrap_or(inner), 1),
            None => format!("{open} {text} {close}"),
        };
        if parts.last().is_none_or(|(last, _): &(Range<usize>, String)| last.end <= range.start) {
            parts.push((range, text));
        }
    }
    replace_selecting(document, parts);
}

/// Thay rồi chọn luôn phần mới.
fn replace_selecting(document: &mut Document, parts: Vec<(Range<usize>, String)>) {
    let mut shift = 0isize;
    let after = parts.iter().map(|(range, text)| {
        let start = range.start.saturating_add_signed(shift);
        let new = count(text);
        shift += new as isize - range.len() as isize;
        Caret { anchor: start, head: start + new, column: None }
    });
    let after = after.collect();
    document.replace(parts, Some(after), Manner::Other);
}

fn duplicate(document: &mut Document) {
    let mut parts = Vec::new();
    for caret in document.carets() {
        if caret.is_empty() {
            let line = document.line_of(caret.head);
            parts.push((document.line_start(line), format!("{}\n", document.line(line))));
        } else {
            parts.push((caret.range().start, document.slice(caret.range()).into_owned()));
        }
    }
    // Con trỏ đứng sau vùng chọn trên cùng một dòng chèn ở đầu dòng, tức là trước vùng chọn.
    parts.sort_by_key(|(at, _)| *at);
    parts.dedup_by_key(|(at, _)| *at);
    let moved = |place: usize| place + parts.iter().filter(|(at, _)| *at <= place).map(|(_, t)| count(t)).sum::<usize>();
    let after = document.carets().iter().map(|c| Caret { anchor: moved(c.anchor), head: moved(c.head), column: c.column }).collect();
    document.replace(parts.into_iter().map(|(at, text)| (at..at, text)).collect(), Some(after), Manner::Other);
}

fn delete_lines(document: &mut Document) {
    let blocks = touched(document);
    let parts = blocks.iter().map(|block| {
        let (start, end) = (document.line_start(block.start), document.line_start(block.end));
        // Dòng cuối không có dấu xuống dòng phía sau thì bỏ dấu phía trước.
        if block.end >= document.lines() { (start.saturating_sub(1)..document.len(), String::new()) } else { (start..end, String::new()) }
    });
    let parts = parts.collect();
    document.replace(parts, None, Manner::Other);
}

fn move_lines(document: &mut Document, down: bool) {
    let blocks = touched(document);
    let blocked = blocks.iter().any(|b| if down { b.end >= document.lines() } else { b.start == 0 });
    if blocked || blocks.is_empty() {
        return;
    }
    let mut parts: Vec<(Range<usize>, String)> = Vec::new();
    let mut moves = Vec::new();
    for block in &blocks {
        let whole = if down { block.start..block.end + 1 } else { block.start - 1..block.end };
        let text = |lines: Range<usize>| lines.map(|l| document.line(l).into_owned()).collect::<Vec<_>>().join("\n");
        let other = if down { block.end } else { block.start - 1 };
        let jump = count(&document.line(other)) as isize + 1;
        let range = document.line_start(whole.start)..document.line_end(whole.end - 1);
        // Hai khúc chỉ cách nhau một dòng thì dời lần lượt sẽ vướng nhau; bỏ qua khúc sau.
        if parts.last().is_some_and(|(last, _)| last.end >= range.start) {
            continue;
        }
        parts.push((range, if down { format!("{}\n{}", text(other..other + 1), text(block.clone())) } else { format!("{}\n{}", text(block.clone()), text(other..other + 1)) }));
        moves.push((document.line_start(block.start)..document.line_end(block.end - 1) + 1, if down { jump } else { -jump }));
    }
    let moved = |place: usize| moves.iter().find(|(range, _)| range.contains(&place)).map_or(place, |(_, jump)| place.saturating_add_signed(*jump));
    let after = document.carets().iter().map(|c| {
        // Vùng chọn kéo tới đầu dòng sau: giữ nó ở cuối khúc đã dời.
        let edge = |place: usize| moves.iter().find(|(range, _)| range.end == place && !c.is_empty()).map_or_else(|| moved(place), |(_, jump)| place.saturating_add_signed(*jump));
        Caret { anchor: edge(c.anchor), head: edge(c.head), column: c.column }
    });
    let after = after.collect();
    document.replace(parts, Some(after), Manner::Other);
}

/// Đổi phần đang chọn; không chọn gì thì đổi cả văn bản.
fn on_lines(document: &mut Document, scene: &Scene, job: LineJob) {
    let chosen = document.carets().iter().any(|c| !c.is_empty());
    if !chosen {
        let text = document.whole();
        // Dấu xuống dòng cuối file không phải một dòng trống để xếp lên đầu.
        let (body, end) = text.strip_suffix('\n').map_or((text.as_str(), ""), |b| (b, "\n"));
        let new = lines::run(job, body, scene.tab) + end;
        let line = document.line_of(document.caret().head);
        let column = document.caret().head - document.line_start(line);
        document.set_text(&new);
        // Các dòng đã đổi chỗ hết: đứng yên ở dòng và cột cũ trên màn hình.
        let line = line.min(document.lines() - 1);
        return document.set_carets(vec![Caret::at((document.line_start(line) + column).min(document.line_end(line)))]);
    }
    let parts = touched(document).into_iter().map(|block| {
        let range = document.line_start(block.start)..document.line_end(block.end - 1);
        let text = lines::run(job, &document.slice(range.clone()), scene.tab);
        (range, text)
    });
    let parts = parts.collect();
    replace_selecting(document, parts);
}

fn select_next(document: &mut Document) {
    let carets = document.carets().to_vec();
    if carets.iter().any(Caret::is_empty) {
        let words = carets.iter().map(|c| if c.is_empty() { document.word_at(c.head) } else { c.range() }).map(|r| Caret { anchor: r.start, head: r.end, column: None }).collect();
        return document.set_carets(words);
    }
    let wanted = document.slice(document.caret().range()).into_owned();
    let (text, last) = (document.whole(), document.caret().range().end);
    let from = document.rope().char_to_byte(last);
    let taken = |at: usize| carets.iter().any(|c| c.range().start == at);
    let found = text[from..].match_indices(&wanted).map(|(at, _)| at + from).chain(text[..from].match_indices(&wanted).map(|(at, _)| at)).map(|at| document.rope().byte_to_char(at)).find(|at| !taken(*at));
    if let Some(at) = found {
        document.set_carets([carets, vec![Caret { anchor: at, head: at + count(&wanted), column: None }]].concat());
    }
}

fn select_same(document: &mut Document) {
    let range = if document.caret().is_empty() { document.word_at(document.caret().head) } else { document.caret().range() };
    let wanted = document.slice(range).into_owned();
    if wanted.is_empty() {
        return;
    }
    let (text, length) = (document.whole(), count(&wanted));
    // Nhiều hơn mức này thì gõ vào sẽ rất chậm.
    let all: Vec<Caret> = text.match_indices(&wanted).take(20_000).map(|(at, _)| document.rope().byte_to_char(at)).map(|at| Caret { anchor: at, head: at + length, column: None }).collect();
    document.set_carets(all);
}

fn add_caret(document: &mut Document, scene: &Scene, down: bool) {
    let carets = document.carets().to_vec();
    let Some(edge) = (if down { carets.last() } else { carets.first() }) else { return };
    let line = document.line_of(edge.head);
    let next = if down { line + 1 } else { line.wrapping_sub(1) };
    if next >= document.lines() {
        return;
    }
    let column = edge.column.unwrap_or_else(|| document.slice(document.line_start(line)..edge.head).chars().fold(0, |at, c| at + crate::rows::cells(c, at, scene.tab)));
    let (mut at, mut place) = (0, document.line_start(next));
    for c in document.line(next).chars() {
        let wide = crate::rows::cells(c, at, scene.tab);
        if at + wide > column {
            break;
        }
        at += wide;
        place += 1;
    }
    let new = Caret { column: Some(column), ..Caret::at(place) };
    document.set_carets([carets, vec![new]].concat());
}

fn go(document: &mut Document, extend: bool, to: impl Fn(&Document, &Caret) -> usize) {
    let carets = document.carets().iter().map(|c| c.moved(to(document, c), extend)).collect();
    document.set_carets(carets);
}

impl Command {
    /// Việc này có đổi nội dung không.
    pub fn edits(&self) -> bool {
        use Command::*;
        !matches!(self, Left { .. } | Right { .. } | LineStart { .. } | LineEnd { .. } | Top { .. } | Bottom { .. } | SelectAll | SelectLine | SelectNext | SelectSame | AddCaret { .. } | OneCaret)
    }
}

pub fn perform(document: &mut Document, scene: &Scene, command: &Command) {
    match command {
        Command::Type(text) => type_text(document, scene, text),
        Command::Paste(text) => paste(document, text),
        Command::NewLine => new_line(document, scene),
        Command::Erase { back, word } => erase(document, scene, *back, *word),
        Command::Tab => tab(document, scene),
        Command::Untab => edit_starts(document, |line| {
            let take = if line.starts_with('\t') { 1 } else { line.chars().take(scene.tab).take_while(|c| *c == ' ').count() };
            (take > 0).then(|| (0, take, String::new()))
        }),
        Command::Left { word, extend } | Command::Right { word, extend } => {
            let back = matches!(command, Command::Left { .. });
            go(document, *extend, |d, c| match (c.is_empty() || *extend || *word, word) {
                // Đang chọn: phím mũi tên đưa về mép của vùng chọn.
                (false, _) => if back { c.range().start } else { c.range().end },
                (true, true) => d.word_edge(c.head, back),
                (true, false) => d.neighbour(c.head, back),
            });
        }
        // Lần đầu về chữ đầu tiên của dòng, lần nữa về cột 0.
        Command::LineStart { extend } => go(document, *extend, |d, c| {
            let start = d.line_start(d.line_of(c.head));
            let text = start + d.line(d.line_of(c.head)).chars().take_while(|c| c.is_whitespace()).count();
            if c.head == text { start } else { text }
        }),
        Command::LineEnd { extend } => go(document, *extend, |d, c| d.line_end(d.line_of(c.head))),
        Command::Top { extend } => go(document, *extend, |_, _| 0),
        Command::Bottom { extend } => go(document, *extend, |d, _| d.len()),
        Command::SelectAll => document.set_carets(vec![Caret { anchor: 0, head: document.len(), column: None }]),
        Command::SelectLine => {
            let carets = document.carets().iter().map(|c| Caret { anchor: document.line_start(document.line_of(c.range().start)), head: document.line_start(document.line_of(c.range().end) + 1), column: None }).collect();
            document.set_carets(carets);
        }
        Command::SelectNext => select_next(document),
        Command::SelectSame => select_same(document),
        Command::AddCaret { down } => add_caret(document, scene, *down),
        Command::OneCaret => {
            let caret = document.caret();
            document.set_carets(vec![if document.carets().len() > 1 { caret } else { Caret::at(caret.head) }]);
        }
        Command::Duplicate => duplicate(document),
        Command::DeleteLines => delete_lines(document),
        Command::MoveLines { down } => move_lines(document, *down),
        Command::EmptyLine { below } => {
            go(document, false, |d, c| if *below { d.line_end(d.line_of(c.head)) } else { d.line_start(d.line_of(c.head)) });
            if *below {
                new_line(document, scene);
            } else {
                let places: Vec<usize> = document.carets().iter().map(|c| c.head).collect();
                let after = places.iter().enumerate().map(|(i, p)| Caret::at(p + i)).collect();
                document.replace(places.iter().map(|p| (*p..*p, "\n".to_owned())).collect(), Some(after), Manner::Other);
            }
        }
        Command::Lines(job) => on_lines(document, scene, *job),
        Command::Case(case) => {
            let mut words: Vec<Range<usize>> = Vec::new();
            for range in document.carets().iter().map(|c| if c.is_empty() { document.word_at(c.head) } else { c.range() }).filter(|r| !r.is_empty()) {
                // Hai con trỏ trong cùng một từ chỉ đổi từ đó một lần.
                match words.last_mut() {
                    Some(last) if range.start < last.end => *last = last.start.min(range.start)..last.end.max(range.end),
                    _ => words.push(range),
                }
            }
            let parts = words.into_iter().map(|r| (r.clone(), lines::recase(&document.slice(r), *case))).collect();
            replace_selecting(document, parts);
        }
        Command::Comment => comment(document, scene),
        Command::BlockComment => block_comment(document, scene),
        Command::Numbers { from, step, digits } => {
            let parts = document.carets().iter().enumerate().map(|(i, c)| (c.range(), format!("{:0digits$}", from.saturating_add(step.saturating_mul(i as i64)), digits = *digits))).collect();
            document.replace(parts, None, Manner::Other);
        }
        Command::Undo => _ = document.undo(),
        Command::Redo => _ = document.redo(),
    }
}

impl Document {
    /// Đổi riêng từng vùng đang chọn. Một vùng hỏng thì không đổi gì.
    pub fn convert(&mut self, change: impl Fn(&str) -> anyhow::Result<String>) -> anyhow::Result<()> {
        let parts = self.carets().iter().filter(|c| !c.is_empty()).map(|c| Ok((c.range(), change(&self.slice(c.range()))?.replace("\r\n", "\n").replace('\r', "\n")))).collect::<anyhow::Result<_>>()?;
        replace_selecting(self, parts);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `|` là con trỏ, `[` `]` là mép vùng chọn; `<` `>` khi con trỏ ở đầu vùng.
    fn doc(text: &str) -> Document {
        let mut plain = String::new();
        let (mut carets, mut open) = (Vec::new(), 0);
        for c in text.chars() {
            let at = plain.chars().count();
            match c {
                '|' => carets.push(Caret::at(at)),
                '«' | '‹' => open = at,
                '»' => carets.push(Caret { anchor: open, head: at, column: None }),
                '›' => carets.push(Caret { anchor: at, head: open, column: None }),
                c => plain.push(c),
            }
        }
        let mut document = Document::from_text(&plain);
        document.set_carets(carets);
        document
    }

    fn show(document: &Document) -> String {
        let mut marks = Vec::new();
        for c in document.carets() {
            if c.is_empty() {
                marks.push((c.head, '|'));
            } else {
                let forward = c.head > c.anchor;
                marks.push((c.range().start, if forward { '«' } else { '‹' }));
                marks.push((c.range().end, if forward { '»' } else { '›' }));
            }
        }
        let mut text: Vec<char> = document.rope().chars().collect();
        for (at, mark) in marks.into_iter().rev() {
            text.insert(at, mark);
        }
        text.into_iter().collect()
    }

    fn check(given: &str, command: Command, wanted: &str) {
        let scene = Scene { pairs: true, comments: Comments { line: Some("//"), block: Some(("/*", "*/")) }, ..Scene::default() };
        let mut document = doc(given);
        let before = document.rope().to_string();
        perform(&mut document, &scene, &command);
        assert_eq!(show(&document), wanted, "{command:?}");
        // Việc nào cũng phải hoàn tác được về đúng như cũ.
        while document.undo() {}
        assert_eq!(document.rope().to_string(), before, "{command:?}");
    }

    #[test]
    fn typing() {
        check("a|b", Command::Type("x".into()), "ax|b");
        check("f|", Command::Type("(".into()), "f(|)");
        check("f|x", Command::Type("(".into()), "f(|x");
        check("(|)", Command::Type(")".into()), "()|");
        check("\"|\"", Command::Type("\"".into()), "\"\"|");
        check("don|", Command::Type("'".into()), "don'|");
        check("«một» «hai»", Command::Type("\"".into()), "\"«một»\" \"«hai»\"");
        check("(|)", Command::Erase { back: true, word: false }, "|");
        check("    |x", Command::Erase { back: true, word: false }, "|x");
        check("      |x", Command::Erase { back: true, word: false }, "    |x");
        check("một hai|", Command::Erase { back: true, word: true }, "một |");
        check("|một hai", Command::Erase { back: false, word: true }, "|hai");
        check("a\n|b", Command::Erase { back: true, word: false }, "a|b");
        check("ab|cd|", Command::Erase { back: true, word: true }, "|");
    }

    #[test]
    fn new_lines_keep_the_indent() {
        check("    x|", Command::NewLine, "    x\n    |");
        check("  if {|}", Command::NewLine, "  if {\n      |\n  }");
        check("a|\nb|", Command::NewLine, "a\n|\nb\n|");
        check("  a|b", Command::EmptyLine { below: true }, "  ab\n  |");
        check("x\n  a|b", Command::EmptyLine { below: false }, "x\n|\n  ab");
    }

    #[test]
    fn indenting() {
        check("ab|", Command::Tab, "ab  |");
        check("«a\n\nb»", Command::Tab, "«    a\n\n    b»");
        check("    a|\n", Command::Untab, "a|\n");
        check("  ‹  a\n b›", Command::Untab, "‹a\nb›");
    }

    #[test]
    fn moving() {
        check("  ab|", Command::LineStart { extend: false }, "  |ab");
        check("  |ab", Command::LineStart { extend: false }, "|  ab");
        check("a«bc»", Command::Left { word: false, extend: false }, "a|bc");
        check("a«bc»d", Command::Right { word: false, extend: false }, "abc|d");
        check("a|bc", Command::Right { word: false, extend: true }, "a«b»c");
        check("a|bc", Command::Left { word: false, extend: true }, "‹a›bc");
        check("x|\ny", Command::Bottom { extend: true }, "x«\ny»");
    }

    #[test]
    fn whole_lines() {
        check("a|b\nc", Command::Duplicate, "ab\na|b\nc");
        check("x«ab»y", Command::Duplicate, "xab«ab»y");
        check("x«ab»yz|t\nc", Command::Duplicate, "xabyzt\nxab«ab»yz|t\nc");
        check("a\nb|\nc", Command::DeleteLines, "a\n|c");
        check("a\nb|", Command::DeleteLines, "a|");
        check("a\nb|c\nd", Command::MoveLines { down: true }, "a\nd\nb|c");
        check("a\nb|c\nd", Command::MoveLines { down: false }, "b|c\na\nd");
        check("|a\nb", Command::MoveLines { down: false }, "|a\nb");
        check("x\n«a\nb\n»y\nz", Command::MoveLines { down: true }, "x\ny\n«a\nb\n»z");
        check("«b\na»\nc", Command::Lines(LineJob::SortUp), "«a\nb»\nc");
        check("c\n|b\na\n", Command::Lines(LineJob::SortUp), "a\n|b\nc\n");
        check("a«b\nc»", Command::SelectLine, "«ab\nc»");
    }

    #[test]
    fn many_carets() {
        check("ab c|d cd x cd", Command::SelectNext, "ab «cd» cd x cd");
        check("ab «cd» cd x cd", Command::SelectNext, "ab «cd» «cd» x cd");
        check("a|b ab xab", Command::SelectSame, "«ab» «ab» x«ab»");
        check("abc|\nd\nefgh", Command::AddCaret { down: true }, "abc|\nd|\nefgh");
        check("a|\nb|", Command::Paste("1\n2\n".into()), "a1|\nb2|");
        check("a|\nb|", Command::Paste("1\r\n2\r\n3".into()), "a1\n2\n3|\nb1\n2\n3|");
        check("x|\ny|\nz|", Command::Numbers { from: 8, step: 1, digits: 2 }, "x08|\ny09|\nz10|");
        check("a|b|", Command::OneCaret, "ab|");
    }

    #[test]
    fn comments_and_case() {
        check("«  a\n\n    b»", Command::Comment, "«  // a\n\n  //   b»");
        check("«  // a\n  //b»", Command::Comment, "«  a\n  b»");
        check("x «ab» y", Command::BlockComment, "x «/* ab */» y");
        check("x «/* ab */» y", Command::BlockComment, "x «ab» y");
        check("đ|ây", Command::Case(Case::Upper), "«ĐÂY»");
        check("«straße»", Command::Case(Case::Upper), "«STRASSE»");
        check("s|tra|ße x", Command::Case(Case::Upper), "«STRASSE» x");
    }

    #[test]
    fn each_selection_is_converted_on_its_own() {
        let mut d = doc("«a» b «c»");
        d.convert(|t| Ok(format!("[{t}]"))).unwrap();
        assert_eq!(show(&d), "«[a]» b «[c]»");
        assert!(d.convert(|t| if t == "[c]" { anyhow::bail!("x") } else { Ok(String::new()) }).is_err());
        assert_eq!(d.rope().to_string(), "[a] b [c]");
    }
}
