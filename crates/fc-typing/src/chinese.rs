//! Tiếng Trung: bính âm cho chữ giản thể, chú âm cho chữ phồn thể.

use std::sync::Arc;

use crate::convert::{Convert, Key, PAGE, Panel, Step, add_new, numbered};
use crate::dictionary::Dictionary;
use crate::sentence::{Learned, Piece, best};

/// Từ dài nhất, tính bằng âm tiết.
const LONGEST: usize = 8;
const UNKNOWN: i32 = 12000;
/// Mỗi từ thêm vào câu phải trả giá, để từ dài thắng nhiều từ ngắn.
const PER_WORD: i32 = 1500;
const LEARNED: i32 = 500;
/// Gõ tắt chỉ bằng chữ đầu thì kém chắc chắn hơn gõ đủ.
const SHORTENED: i32 = 4000;

/// Dấu câu một phím, kiểu Trung Quốc.
fn mark(key: char, traditional: bool) -> Option<&'static str> {
    Some(match key {
        ',' => "，",
        '.' => "。",
        '?' => "？",
        '!' => "！",
        ':' => "：",
        ';' => "；",
        '(' => "（",
        ')' => "）",
        '\\' => "、",
        '<' => if traditional { "〈" } else { "《" },
        '>' => if traditional { "〉" } else { "》" },
        '[' => if traditional { "「" } else { "【" },
        ']' => if traditional { "」" } else { "】" },
        '^' => "……",
        '_' => "——",
        '$' if !traditional => "￥",
        _ => return None,
    })
}

const STARTS: [&str; 23] = ["zh", "ch", "sh", "b", "p", "m", "f", "d", "t", "n", "l", "g", "k", "h", "j", "q", "x", "r", "z", "c", "s", "y", "w"];

/// Phụ âm đầu của một âm tiết bính âm, hoặc nguyên âm đầu khi không có.
pub fn start_of(syllable: &str) -> &str {
    STARTS.into_iter().find(|s| syllable.starts_with(s)).unwrap_or(&syllable[..syllable.chars().next().map_or(0, char::len_utf8)])
}

/// Cách gõ của một từ: đủ âm tiết, chỉ phụ âm đầu, và đủ trừ âm tiết cuối. Các âm tiết cách nhau bằng dấu cách.
pub fn spellings(syllables: &[&str]) -> Vec<String> {
    let mut list = vec![syllables.join(" ")];
    if (2..=LONGEST).contains(&syllables.len()) {
        let starts: Vec<&str> = syllables.iter().map(|s| start_of(s)).collect();
        add_new(&mut list, starts.join(" "));
        // zg cũng là zhong guo.
        add_new(&mut list, starts.iter().map(|s| &s[..1]).collect::<Vec<_>>().join(" "));
        let last = starts.len() - 1;
        add_new(&mut list, [&syllables[..last], &starts[last..]].concat().join(" "));
    } else if syllables.len() == 1 {
        add_new(&mut list, start_of(syllables[0]));
    }
    list
}

pub struct Pinyin {
    dictionary: Arc<Dictionary>,
    learned: Learned,
    letters: String,
    /// Chữ đã chọn cho phần đầu, kèm số chữ cái nó dùng và cách đọc.
    fixed: Vec<(String, usize, String)>,
    /// Lựa chọn cho phần còn lại: chữ, số chữ cái dùng hết, cách đọc.
    choices: Vec<(String, usize, String)>,
    chosen: usize,
}

impl Pinyin {
    pub fn new(dictionary: Arc<Dictionary>) -> Pinyin {
        Pinyin { dictionary, learned: Learned::default(), letters: String::new(), fixed: Vec::new(), choices: Vec::new(), chosen: 0 }
    }

    fn used(&self) -> usize {
        self.fixed.iter().map(|f| f.1).sum()
    }

    /// Các từ bắt đầu ở một chỗ, kèm cách đọc.
    fn words_at(&self, letters: &str, start: usize, found: &mut Vec<(Piece, String)>) {
        // (vị trí đã tới, cách đọc, số âm tiết, số âm tiết chỉ gõ phụ âm đầu)
        let mut waiting = vec![(start, String::new(), 0usize, 0usize)];
        while let Some((place, reading, count, short)) = waiting.pop() {
            if count > 0 {
                let penalty = if short > 0 { SHORTENED + 1500 * short as i32 } else { 0 };
                let learned = self.learned.of(&reading).iter().map(|(t, _, _)| (t.as_str(), Learned::cost(&self.dictionary, &reading, LEARNED)));
                let words = learned.chain(self.dictionary.find(&reading).map(|e| (e.text, e.cost)));
                found.extend(words.map(|(text, cost)| (Piece { start, end: place, text: text.to_owned(), left: 0, right: 0, cost: cost + PER_WORD + penalty }, reading.clone())));
            }
            if count == LONGEST {
                continue;
            }
            // Dấu nháy tách âm tiết: xi'an.
            let begin = place + letters[place..].len() - letters[place..].trim_start_matches('\'').len();
            for length in 1..=6.min(letters.len() - begin) {
                let part = &letters[begin..begin + length];
                if part.contains('\'') {
                    break;
                }
                let end = begin + length;
                let shortened = STARTS.contains(&part);
                // Gõ tắt thì hoặc mọi âm tiết đều tắt, hoặc chỉ âm tiết cuối cùng của cả phần đang gõ.
                if shortened && short != count && end != letters.len() || !shortened && short > 0 {
                    continue;
                }
                let next = if count == 0 { part.to_owned() } else { format!("{reading} {part}") };
                let exact = |r: &str| self.dictionary.find(r).next().is_some() || !self.learned.of(r).is_empty();
                // Một mảnh chỉ đáng đi tiếp khi tự nó là âm tiết hay phụ âm đầu.
                if (shortened || exact(part)) && (self.dictionary.starts(&next) || exact(&next)) {
                    waiting.push((end, next, count + 1, short + usize::from(shortened)));
                }
            }
        }
    }

    fn refresh(&mut self) {
        self.chosen = 0;
        self.choices.clear();
        let letters = self.letters[self.used()..].to_owned();
        if letters.is_empty() {
            return;
        }
        let mut words = Vec::new();
        for start in 0..letters.len() {
            self.words_at(&letters, start, &mut words);
            words.push((Piece { start, end: start + 1, text: letters[start..start + 1].replace('\'', ""), left: 0, right: 0, cost: if letters[start..].starts_with('\'') { 0 } else { UNKNOWN } }, String::new()));
        }
        let pieces: Vec<Piece> = words.iter().map(|w| w.0.clone()).collect();
        let mut choices: Vec<(String, usize, String)> = Vec::new();
        let mut add = |text: String, used: usize, reading: String| {
            if !choices.iter().any(|c| c.0 == text) {
                choices.push((text, used, reading));
            }
        };
        for path in best(&self.dictionary, &pieces, 0, letters.len(), 0, 1) {
            let reading = |p: &Piece| words.iter().find(|w| w.0 == *p).map(|w| w.1.clone()).unwrap_or_default();
            let readings: Vec<String> = path.pieces.iter().map(reading).filter(|r| !r.is_empty()).collect();
            add(path.text(), letters.len(), readings.join(" "));
        }
        let mut first: Vec<(Piece, String)> = words.into_iter().filter(|w| w.0.start == 0 && !w.1.is_empty()).collect();
        // Từ dùng hết nhiều chữ cái nhất đứng trước; cùng độ dài thì từ hay gặp trước.
        first.sort_by_key(|(p, _)| (std::cmp::Reverse(p.end), p.cost));
        first.into_iter().take(400).for_each(|(p, reading)| add(p.text, p.end, reading));
        self.choices = choices;
    }

    /// Chọn một chữ. Hết phần đang gõ thì cả câu vào ứng dụng.
    fn choose(&mut self, index: usize) -> Step {
        let Some(choice) = self.choices.get(index).cloned() else { return Step::taken() };
        self.fixed.push(choice);
        if self.used() < self.letters.len() {
            self.refresh();
            return Step::taken();
        }
        // Nhớ từ vừa chọn khác với gợi ý đầu, và cả cụm phải chọn nhiều lần mới xong.
        if index > 0 || self.fixed.len() > 1 {
            let whole: Vec<&str> = self.fixed.iter().map(|f| f.2.as_str()).collect();
            let text: String = self.fixed.iter().map(|f| f.0.as_str()).collect();
            if whole.iter().all(|r| !r.is_empty()) && whole.join(" ").split(' ').count() <= LONGEST {
                self.learned.add(&whole.join(" "), &text, 0, 0);
            }
        }
        let text = self.fixed.iter().map(|f| f.0.as_str()).collect();
        self.clear();
        Step::commit(text)
    }

    fn move_choice(&mut self, by: isize) {
        if !self.choices.is_empty() {
            self.chosen = (self.chosen as isize + by).clamp(0, self.choices.len() as isize - 1) as usize;
        }
    }
}

impl Convert for Pinyin {
    fn key(&mut self, key: Key, shift: bool) -> Step {
        let idle = self.letters.is_empty();
        match key {
            Key::Char(c) if c.is_ascii_lowercase() || c == '\'' && !idle => {
                self.letters.push(c);
                self.refresh();
            }
            Key::Char(c) if idle => return mark(c, false).map_or(Step::pass(), |m| Step::commit(m.into())),
            Key::Char(' ') => return self.choose(self.chosen),
            Key::Char(digit @ '1'..='9') => {
                if let Some(index) = numbered(digit, self.chosen, self.choices.len()) {
                    return self.choose(index);
                }
            }
            Key::Char('-') => self.move_choice(-(PAGE as isize)),
            Key::Char('=') => self.move_choice(PAGE as isize),
            Key::Char(c) => {
                // Dấu câu kết thúc câu đang gõ.
                let mut text: String = self.fixed.iter().map(|f| f.0.as_str()).collect();
                text += self.choices.get(self.chosen).map_or("", |c| c.0.as_str());
                let rest = &self.letters[(self.used() + self.choices.get(self.chosen).map_or(0, |c| c.1)).min(self.letters.len())..];
                text += rest;
                text += &mark(c, false).map_or(c.to_string(), str::to_owned);
                self.clear();
                return Step::commit(text);
            }
            _ if idle => return Step::pass(),
            Key::Backspace => {
                // Bỏ lựa chọn trước, rồi mới tới chữ cái.
                if self.fixed.pop().is_none() {
                    self.letters.pop();
                }
                self.refresh();
            }
            Key::Escape => self.clear(),
            Key::Enter => {
                let text = self.fixed.iter().map(|f| f.0.as_str()).collect::<String>() + &self.letters[self.used()..];
                self.clear();
                return Step::commit(text);
            }
            Key::Down | Key::Right => self.move_choice(1),
            Key::Up | Key::Left => self.move_choice(-1),
            Key::Tab => self.move_choice(if shift { -1 } else { 1 }),
            Key::PageDown => self.move_choice(PAGE as isize),
            Key::PageUp => self.move_choice(-(PAGE as isize)),
            _ => {}
        }
        Step::taken()
    }

    fn panel(&self) -> Option<Panel> {
        if self.letters.is_empty() {
            return None;
        }
        let mut line: Vec<(String, bool)> = self.fixed.iter().map(|f| (f.0.clone(), false)).collect();
        line.push((self.letters[self.used()..].to_owned(), false));
        let texts: Vec<String> = self.choices.iter().map(|c| c.0.clone()).collect();
        Some(Panel::new(line, &texts, self.chosen))
    }

    fn clear(&mut self) {
        self.letters.clear();
        self.fixed.clear();
        self.choices.clear();
        self.chosen = 0;
    }

    fn learned(&self) -> &Learned {
        &self.learned
    }

    fn learn(&mut self, learned: Learned) {
        self.learned = learned;
    }
}

/// Bàn phím chú âm chuẩn (大千).
const ZHUYIN_KEYS: &str = "1qaz2wsxedcrfv5tgbyhnujm8ik,9ol.0p;/-";
const ZHUYIN: &str = "ㄅㄆㄇㄈㄉㄊㄋㄌㄍㄎㄏㄐㄑㄒㄓㄔㄕㄖㄗㄘㄙㄧㄨㄩㄚㄛㄜㄝㄞㄟㄠㄡㄢㄣㄤㄥㄦ";
const TONES: [(char, char); 4] = [('6', 'ˊ'), ('3', 'ˇ'), ('4', 'ˋ'), ('7', '˙')];

/// Phụ âm đầu, âm đệm, vần: mỗi loại một ô.
fn slot(c: char) -> usize {
    match ZHUYIN.chars().position(|z| z == c) {
        Some(0..=20) => 0,
        Some(21..=23) => 1,
        _ => 2,
    }
}

#[derive(Clone, Debug)]
struct Segment {
    start: usize,
    end: usize,
    text: String,
}

pub struct Zhuyin {
    dictionary: Arc<Dictionary>,
    learned: Learned,
    syllables: Vec<String>,
    pending: [Option<char>; 3],
    segments: Vec<Segment>,
    focus: usize,
    /// Danh sách chữ của đoạn đang sửa, mở bằng phím mũi tên xuống.
    choices: Option<(Vec<Segment>, usize)>,
}

impl Zhuyin {
    pub fn new(dictionary: Arc<Dictionary>) -> Zhuyin {
        Zhuyin { dictionary, learned: Learned::default(), syllables: Vec::new(), pending: [None; 3], segments: Vec::new(), focus: 0, choices: None }
    }

    fn words(&self, start: usize) -> Vec<Piece> {
        let mut pieces = Vec::new();
        for end in start + 1..=self.syllables.len().min(start + LONGEST) {
            let reading = self.syllables[start..end].join(" ");
            let learned = self.learned.of(&reading).iter().map(|(t, _, _)| (t.as_str(), Learned::cost(&self.dictionary, &reading, LEARNED)));
            for (text, cost) in learned.chain(self.dictionary.find(&reading).map(|e| (e.text, e.cost))) {
                pieces.push(Piece { start, end, text: text.to_owned(), left: 0, right: 0, cost: cost + PER_WORD });
            }
        }
        pieces
    }

    fn refresh(&mut self) {
        let mut pieces: Vec<Piece> = (0..self.syllables.len()).flat_map(|start| self.words(start)).collect();
        pieces.extend(self.syllables.iter().enumerate().map(|(i, s)| Piece { start: i, end: i + 1, text: s.clone(), left: 0, right: 0, cost: UNKNOWN }));
        let path = best(&self.dictionary, &pieces, 0, self.syllables.len(), 0, 1).pop();
        self.segments = path.map(|p| p.pieces).unwrap_or_default().into_iter().map(|p| Segment { start: p.start, end: p.end, text: p.text }).collect();
        self.focus = self.segments.len().saturating_sub(1);
        self.choices = None;
    }

    fn close_syllable(&mut self, tone: Option<char>) {
        let mut syllable: String = self.pending.iter().flatten().collect();
        syllable.extend(tone);
        self.pending = [None; 3];
        if !syllable.is_empty() {
            self.syllables.push(syllable);
            self.refresh();
        }
    }

    fn open_choices(&mut self) {
        let Some(segment) = self.segments.get(self.focus) else { return };
        let mut words: Vec<Piece> = self.words(segment.start).into_iter().filter(|p| p.end <= segment.end).collect();
        words.sort_by_key(|p| (std::cmp::Reverse(p.end), p.cost));
        let mut list: Vec<Segment> = Vec::new();
        for word in words {
            if !list.iter().any(|s| s.text == word.text) {
                list.push(Segment { start: word.start, end: word.end, text: word.text });
            }
        }
        if !list.is_empty() {
            self.choices = Some((list, 0));
        }
    }

    fn choose(&mut self, index: usize) {
        let Some((list, _)) = self.choices.take() else { return };
        let Some(choice) = list.get(index).cloned() else { return };
        self.learned.add(&self.syllables[choice.start..choice.end].join(" "), &choice.text, 0, 0);
        let old = self.segments.remove(self.focus);
        self.segments.insert(self.focus, choice.clone());
        // Chọn từ ngắn hơn đoạn cũ: các âm tiết còn lại thành từng chữ.
        for (place, start) in (choice.end..old.end).enumerate() {
            let text = self.words(start).into_iter().filter(|p| p.end == start + 1).min_by_key(|p| p.cost).map_or(self.syllables[start].clone(), |p| p.text);
            self.segments.insert(self.focus + 1 + place, Segment { start, end: start + 1, text });
        }
        self.focus = (self.focus + 1).min(self.segments.len() - 1);
    }

    fn take(&mut self) -> String {
        let text: String = self.segments.iter().map(|s| s.text.as_str()).chain([self.pending.iter().flatten().collect::<String>().as_str()]).collect();
        self.clear();
        text
    }

    fn move_choice(&mut self, by: isize) {
        if let Some((list, chosen)) = &mut self.choices {
            *chosen = (*chosen as isize + by).clamp(0, list.len() as isize - 1) as usize;
        }
    }
}

impl Convert for Zhuyin {
    fn key(&mut self, key: Key, shift: bool) -> Step {
        let typing = self.pending.iter().any(Option::is_some);
        let idle = !typing && self.syllables.is_empty();
        if let (Some((list, chosen)), Key::Char(c)) = (&self.choices, key) {
            let (count, chosen) = (list.len(), *chosen);
            match numbered(c, chosen, count) {
                Some(index) => self.choose(index),
                None if c == ' ' => self.choose(chosen),
                None => {}
            }
            return Step::taken();
        }
        match key {
            Key::Char(' ') if typing => self.close_syllable(None),
            Key::Char(' ') if idle => return Step::pass(),
            Key::Char(' ') => self.open_choices(),
            Key::Char(c) if shift || !c.is_ascii() || c.is_ascii_uppercase() => {
                // Giữ Shift để gõ dấu câu hoặc chữ La-tinh.
                let text = self.take();
                return if text.is_empty() && mark(c, true).is_none() { Step::pass() } else { Step::commit(text + &mark(c, true).map_or(c.to_string(), str::to_owned)) };
            }
            Key::Char(c) if TONES.iter().any(|t| t.0 == c) => {
                if !typing {
                    return if idle { Step::pass() } else { Step::taken() };
                }
                self.close_syllable(TONES.iter().find(|t| t.0 == c).map(|t| t.1));
            }
            Key::Char(c) => match ZHUYIN_KEYS.find(c).and_then(|i| ZHUYIN.chars().nth(i)) {
                Some(part) => self.pending[slot(part)] = Some(part),
                None => {
                    let text = self.take();
                    return if text.is_empty() && mark(c, true).is_none() { Step::pass() } else { Step::commit(text + &mark(c, true).map_or(c.to_string(), str::to_owned)) };
                }
            },
            _ if idle => return Step::pass(),
            Key::Escape if self.choices.is_some() => self.choices = None,
            Key::Enter if self.choices.is_some() => {
                let chosen = self.choices.as_ref().map_or(0, |c| c.1);
                self.choose(chosen);
            }
            Key::Escape => self.clear(),
            Key::Enter => return Step::commit(self.take()),
            Key::Backspace if typing => {
                let last = self.pending.iter().rposition(Option::is_some).unwrap_or(0);
                self.pending[last] = None;
            }
            Key::Backspace => {
                self.syllables.pop();
                self.refresh();
            }
            Key::Down if self.choices.is_some() => self.move_choice(1),
            Key::Down | Key::Tab if !typing => self.open_choices(),
            Key::Up => self.move_choice(-1),
            Key::PageDown => self.move_choice(PAGE as isize),
            Key::PageUp => self.move_choice(-(PAGE as isize)),
            Key::Left | Key::Right if !typing => {
                let last = self.segments.len().saturating_sub(1);
                self.focus = if key == Key::Left { self.focus.saturating_sub(1) } else { (self.focus + 1).min(last) };
                if self.choices.is_some() {
                    self.open_choices();
                }
            }
            _ => {}
        }
        Step::taken()
    }

    fn panel(&self) -> Option<Panel> {
        let pending: String = self.pending.iter().flatten().collect();
        if pending.is_empty() && self.syllables.is_empty() {
            return None;
        }
        let mut line: Vec<(String, bool)> = self.segments.iter().enumerate().map(|(i, s)| (s.text.clone(), i == self.focus && pending.is_empty())).collect();
        if !pending.is_empty() {
            line.push((pending, false));
        }
        let (choices, chosen) = self.choices.as_ref().map_or((Vec::new(), 0), |(list, chosen)| (list.iter().map(|s| s.text.clone()).collect(), *chosen));
        Some(Panel::new(line, &choices, chosen))
    }

    fn clear(&mut self) {
        self.syllables.clear();
        self.pending = [None; 3];
        self.segments.clear();
        self.focus = 0;
        self.choices = None;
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

    fn typed(engine: &mut dyn Convert, keys: &str) -> String {
        keys.chars().map(|c| engine.key(if c == '\n' { Key::Enter } else { Key::Char(c) }, false).commit).collect()
    }

    fn pinyin() -> Pinyin {
        let words = [("ni hao", "你好", 300), ("ni", "你", 200), ("ni", "尼", 900), ("hao", "好", 200), ("shi jie", "世界", 300), ("xi an", "西安", 400), ("xian", "先", 300), ("shi", "是", 100), ("jie", "接", 500), ("an", "安", 400), ("xi", "西", 400)];
        let list: Vec<(String, &str, i32)> = words.iter().flat_map(|(r, t, c)| spellings(&r.split(' ').collect::<Vec<_>>()).into_iter().map(move |s| (s, *t, *c))).collect();
        Pinyin::new(Arc::new(built(&list.iter().map(|(r, t, c)| (r.as_str(), *t, *c)).collect::<Vec<_>>())))
    }

    #[test]
    fn pinyin_sentences() {
        let mut pinyin = pinyin();
        assert_eq!(typed(&mut pinyin, "nihaoshijie "), "你好世界");
        assert_eq!(typed(&mut pinyin, "nh "), "你好");
        assert_eq!(typed(&mut pinyin, "nih "), "你好");
        assert_eq!(typed(&mut pinyin, "xi'an "), "西安");
        assert_eq!(typed(&mut pinyin, "xian,"), "先，");
        assert_eq!(typed(&mut pinyin, "nihao\n"), "nihao");
        assert_eq!(typed(&mut pinyin, "."), "。");
        // Chọn từng phần: 尼 rồi 好, và lần sau cả cụm đứng đầu.
        typed(&mut pinyin, "nihao");
        let index = pinyin.choices.iter().position(|c| c.0 == "尼").unwrap();
        assert_eq!(pinyin.choose(index), Step::taken());
        assert_eq!(typed(&mut pinyin, " "), "尼好");
        assert_eq!(typed(&mut pinyin, "nihao "), "尼好");
        assert!(pinyin.panel().is_none() && !pinyin.key(Key::Char('5'), false).taken);
    }

    #[test]
    fn zhuyin_sentences() {
        let mut zhuyin = Zhuyin::new(Arc::new(built(&[("ㄋㄧˇ ㄏㄠˇ", "你好", 300), ("ㄋㄧˇ", "你", 200), ("ㄋㄧˇ", "妳", 400), ("ㄏㄠˇ", "好", 200), ("ㄊㄚ", "他", 200), ("ㄊㄚ", "她", 300)])));
        assert_eq!(typed(&mut zhuyin, "su3cl3\n"), "你好");
        assert_eq!(typed(&mut zhuyin, "w8 \n"), "他");
        typed(&mut zhuyin, "w8 ");
        zhuyin.key(Key::Down, false);
        assert_eq!(zhuyin.panel().unwrap().choices, ["他", "她"]);
        assert_eq!(typed(&mut zhuyin, "2\n"), "她");
        assert_eq!(typed(&mut zhuyin, "w8 \n"), "她");
        typed(&mut zhuyin, "su3cl3");
        zhuyin.key(Key::Down, false);
        let list = zhuyin.panel().unwrap().choices;
        assert_eq!(list, ["你好", "你", "妳"]);
        assert_eq!(typed(&mut zhuyin, "3\n"), "妳好");
        assert_eq!(zhuyin.key(Key::Char('?'), true).commit, "？");
    }
}
