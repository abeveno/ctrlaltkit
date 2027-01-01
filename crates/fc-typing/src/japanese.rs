//! Tiếng Nhật: romaji thành kana, phím cách đổi sang kanji theo cụm từ.

use std::sync::Arc;

use crate::convert::{Convert, Key, PAGE, Panel, Step, add_new, numbered};
use crate::dictionary::Dictionary;
use crate::romaji::{self, katakana};
use crate::sentence::{Learned, Piece, best};

/// Từ dài hơn thế này không có trong từ điển.
const LONGEST: usize = 16;
/// Chữ kana không có trong từ điển vẫn phải đi qua được, nhưng chỉ khi không còn cách nào khác.
const UNKNOWN: i32 = 9000;
const CHOICES: usize = 60;
/// Loại từ dùng cho chữ lạ: danh từ chung trong bảng của Mozc.
const NOUN: u16 = 1851;

#[derive(Clone, Debug)]
struct Segment {
    start: usize,
    end: usize,
    choices: Vec<(String, u16, u16)>,
    chosen: usize,
}

pub struct Japanese {
    dictionary: Arc<Dictionary>,
    learned: Learned,
    kana: Vec<char>,
    pending: String,
    segments: Vec<Segment>,
    focus: usize,
}

impl Japanese {
    pub fn new(dictionary: Arc<Dictionary>) -> Japanese {
        Japanese { dictionary, learned: Learned::default(), kana: Vec::new(), pending: String::new(), segments: Vec::new(), focus: 0 }
    }

    fn reading(&self, start: usize, end: usize) -> String {
        self.kana[start..end].iter().collect()
    }

    /// Mọi từ có thể đứng trong phần kana này.
    fn pieces(&self) -> Vec<Piece> {
        let mut pieces = Vec::new();
        for start in 0..self.kana.len() {
            let mut reading = String::new();
            for end in start + 1..=self.kana.len().min(start + LONGEST) {
                reading.push(self.kana[end - 1]);
                for (text, left, right) in self.learned.of(&reading) {
                    pieces.push(Piece { start, end, text: text.clone(), left: *left, right: *right, cost: Learned::cost(&self.dictionary, &reading, 1500) });
                }
                if !self.dictionary.starts(&reading) {
                    continue;
                }
                pieces.extend(self.dictionary.find(&reading).map(|e| Piece { start, end, text: e.text.to_owned(), left: e.left, right: e.right, cost: e.cost }));
            }
            pieces.push(Piece { start, end: start + 1, text: self.kana[start].to_string(), left: NOUN, right: NOUN, cost: UNKNOWN });
        }
        pieces
    }

    /// Các cách viết của một đoạn, hợp với đoạn đứng trước.
    fn segment(&self, pieces: &[Piece], start: usize, end: usize, before: u16) -> Segment {
        let reading = self.reading(start, end);
        let mut choices: Vec<(String, u16, u16)> = self.learned.of(&reading).to_vec();
        let mut add = |text: String, left: u16, right: u16| {
            if !choices.iter().any(|c| c.0 == text) {
                choices.push((text, left, right));
            }
        };
        for path in best(&self.dictionary, pieces, start, end, before, 20) {
            add(path.text(), path.pieces[0].left, path.pieces.last().map_or(0, |p| p.right));
        }
        self.dictionary.find(&reading).take(CHOICES).for_each(|e| add(e.text.to_owned(), e.left, e.right));
        add(reading.clone(), NOUN, NOUN);
        add(katakana(&reading), NOUN, NOUN);
        Segment { start, end, choices, chosen: 0 }
    }

    /// Chia câu thành cụm: từ mới, kèm trợ từ và đuôi đi sau nó.
    fn convert(&mut self) {
        let rest = romaji::finish(&mut self.pending);
        self.kana.extend(rest.chars());
        let pieces = self.pieces();
        let Some(path) = best(&self.dictionary, &pieces, 0, self.kana.len(), 0, 1).pop() else { return };
        let mut cuts: Vec<usize> = Vec::new();
        for (index, piece) in path.pieces.iter().enumerate() {
            let mark = |p: &Piece| p.text.chars().all(|c| "、。「」・！？（）：".contains(c));
            if index > 0 && (!self.dictionary.is_functional(piece.left) || mark(piece) || mark(&path.pieces[index - 1])) {
                cuts.push(piece.start);
            }
        }
        cuts.push(self.kana.len());
        self.segments.clear();
        let (mut start, mut before) = (0, 0);
        for end in cuts {
            let mut segment = self.segment(&pieces, start, end, before);
            // Cả câu đã chọn cách viết nào thì bắt đầu từ cách đó.
            let text: String = path.pieces.iter().filter(|p| p.start >= start && p.end <= end).map(|p| p.text.as_str()).collect();
            if let Some(index) = segment.choices.iter().position(|c| c.0 == text) {
                let choice = segment.choices.remove(index);
                segment.choices.insert(0, choice);
            }
            before = segment.choices[0].2;
            self.segments.push(segment);
            start = end;
        }
        self.focus = 0;
    }

    /// Nới hoặc thu đoạn đang sửa; phần còn lại của câu được chia lại.
    fn resize(&mut self, longer: bool) {
        let current = &self.segments[self.focus];
        let (start, end) = (current.start, if longer { current.end + 1 } else { current.end - 1 });
        if end <= start || end > self.kana.len() {
            return;
        }
        let pieces = self.pieces();
        let before = if self.focus == 0 { 0 } else { self.right_of(self.focus - 1) };
        self.segments.truncate(self.focus);
        let segment = self.segment(&pieces, start, end, before);
        let right = segment.choices[0].2;
        self.segments.push(segment);
        if end < self.kana.len() {
            let rest = self.segment(&pieces, end, self.kana.len(), right);
            self.segments.push(rest);
        }
    }

    fn right_of(&self, index: usize) -> u16 {
        let segment = &self.segments[index];
        segment.choices[segment.chosen].2
    }

    fn take(&mut self) -> String {
        let text = if self.segments.is_empty() {
            let rest = romaji::finish(&mut self.pending);
            self.kana.iter().collect::<String>() + &rest
        } else {
            for segment in &self.segments {
                if segment.chosen > 0 {
                    let (text, left, right) = &segment.choices[segment.chosen];
                    self.learned.add(&self.kana[segment.start..segment.end].iter().collect::<String>(), text, *left, *right);
                }
            }
            self.segments.iter().map(|s| s.choices[s.chosen].0.as_str()).collect()
        };
        self.clear();
        text
    }

    fn is_idle(&self) -> bool {
        self.kana.is_empty() && self.pending.is_empty()
    }

    fn move_choice(&mut self, by: isize) {
        if let Some(segment) = self.segments.get_mut(self.focus) {
            segment.chosen = (segment.chosen as isize + by).rem_euclid(segment.choices.len() as isize) as usize;
        }
    }

    /// Đổi đoạn đang sửa, hoặc cả phần đang gõ, sang một kiểu chữ cố định.
    fn force(&mut self, change: impl Fn(&str) -> String) {
        if self.segments.is_empty() {
            let rest = romaji::finish(&mut self.pending);
            self.kana.extend(rest.chars());
            let text = change(&self.reading(0, self.kana.len()));
            self.segments = vec![Segment { start: 0, end: self.kana.len(), choices: vec![(text, NOUN, NOUN)], chosen: 0 }];
            self.focus = 0;
            return;
        }
        let (start, end) = (self.segments[self.focus].start, self.segments[self.focus].end);
        let text = change(&self.reading(start, end));
        let segment = &mut self.segments[self.focus];
        segment.chosen = segment.choices.iter().position(|c| c.0 == text).unwrap_or_else(|| {
            segment.choices.push((text, NOUN, NOUN));
            segment.choices.len() - 1
        });
    }
}

impl Convert for Japanese {
    fn key(&mut self, key: Key, shift: bool) -> Step {
        let converting = !self.segments.is_empty();
        match key {
            Key::Char(' ') if self.is_idle() => return Step::pass(),
            Key::Char(' ') if converting => self.move_choice(if shift { -1 } else { 1 }),
            Key::Char(' ') => self.convert(),
            Key::Char(digit @ '1'..='9') if converting => {
                let segment = &mut self.segments[self.focus];
                if let Some(index) = numbered(digit, segment.chosen, segment.choices.len()) {
                    segment.chosen = index;
                    if self.focus + 1 < self.segments.len() {
                        self.focus += 1;
                    }
                }
            }
            Key::Char(c) => {
                let literal = !c.is_ascii_lowercase() && !(c == '\'' && self.pending == "n") && romaji::mark(c).is_none();
                if self.is_idle() && literal {
                    return Step::pass();
                }
                let commit = if converting { self.take() } else { String::new() };
                if literal {
                    let rest = romaji::finish(&mut self.pending);
                    self.kana.extend(rest.chars().chain([c]));
                } else if let Some(mark) = romaji::mark(c) {
                    let rest = romaji::finish(&mut self.pending);
                    self.kana.extend(rest.chars().chain([mark]));
                } else {
                    self.kana.extend(romaji::push(&mut self.pending, c).chars());
                }
                return Step::commit(commit);
            }
            _ if self.is_idle() => return Step::pass(),
            Key::Backspace if converting => self.segments.clear(),
            Key::Backspace => {
                if self.pending.pop().is_none() {
                    self.kana.pop();
                }
            }
            Key::Escape if converting => self.segments.clear(),
            Key::Escape => self.clear(),
            Key::Enter => return Step::commit(self.take()),
            Key::Tab | Key::Down if !converting => self.convert(),
            Key::Down | Key::Tab => self.move_choice(if shift { -1 } else { 1 }),
            Key::Up if converting => self.move_choice(-1),
            Key::PageDown if converting => self.move_choice(PAGE as isize),
            Key::PageUp if converting => self.move_choice(-(PAGE as isize)),
            Key::Left | Key::Right if converting && shift => self.resize(key == Key::Right),
            Key::Left if converting => self.focus = self.focus.saturating_sub(1),
            Key::Right if converting => self.focus = (self.focus + 1).min(self.segments.len() - 1),
            Key::Function(6) => self.force(str::to_owned),
            Key::Function(7) => self.force(katakana),
            // Các phím khác không được làm con trỏ chạy trong khi chữ còn ở trong bảng.
            _ => {}
        }
        Step::taken()
    }

    fn panel(&self) -> Option<Panel> {
        if self.is_idle() {
            return None;
        }
        if self.segments.is_empty() {
            return Some(Panel::new(vec![(self.kana.iter().collect::<String>() + &self.pending, false)], &[], 0));
        }
        let line = self.segments.iter().enumerate().map(|(i, s)| (s.choices[s.chosen].0.clone(), i == self.focus)).collect();
        let current = &self.segments[self.focus];
        let mut choices = Vec::new();
        current.choices.iter().for_each(|c| add_new(&mut choices, c.0.as_str()));
        Some(Panel::new(line, &choices, current.chosen))
    }

    fn clear(&mut self) {
        self.kana.clear();
        self.pending.clear();
        self.segments.clear();
        self.focus = 0;
    }

    fn learned(&self) -> &Learned {
        &self.learned
    }

    fn learn(&mut self, learned: Learned) {
        self.learned = learned;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dictionary::built;

    fn typed(japanese: &mut Japanese, keys: &str) -> String {
        keys.chars().map(|c| japanese.key(if c == '\n' { Key::Enter } else { Key::Char(c) }, false).commit).collect()
    }

    fn japanese() -> Japanese {
        Japanese::new(Arc::new(built(&[("きょう", "今日", 100), ("きょう", "京", 300), ("はれ", "晴れ", 100), ("は", "は", 50), ("わ", "輪", 500), ("きょうは", "教派", 900)])))
    }

    #[test]
    fn converts_and_learns() {
        let mut japanese = japanese();
        assert_eq!(typed(&mut japanese, "kyouhahare\n"), "きょうははれ");
        assert_eq!(typed(&mut japanese, "kyouhahare \n"), "今日は晴れ");
        typed(&mut japanese, "kyou ");
        assert_eq!(japanese.panel().unwrap().choices, ["今日", "京", "きょう", "キョウ"]);
        assert_eq!(typed(&mut japanese, " \n"), "京");
        assert_eq!(typed(&mut japanese, "kyou \n"), "京");
        // Gõ tiếp khi đang chọn thì phần trước vào ứng dụng luôn.
        assert_eq!(typed(&mut japanese, "hare h"), "晴れ");
        assert_eq!(japanese.panel().unwrap().line, [("h".to_owned(), false)]);
        japanese.key(Key::Escape, false);
        assert!(japanese.panel().is_none() && !japanese.key(Key::Enter, false).taken && !japanese.key(Key::Char('1'), false).taken);
    }

    #[test]
    fn segments_can_be_changed() {
        let mut japanese = japanese();
        typed(&mut japanese, "kyouhahare ");
        assert_eq!(japanese.panel().unwrap().line.len(), 3);
        japanese.key(Key::Right, true);
        assert_eq!(japanese.panel().unwrap().line[0].0, "今日は");
        japanese.key(Key::Right, false);
        japanese.key(Key::Function(7), false);
        assert_eq!(typed(&mut japanese, "\n"), "今日はハレ");
        typed(&mut japanese, "hare");
        japanese.key(Key::Backspace, false);
        assert_eq!(typed(&mut japanese, "\n"), "は");
    }
}
