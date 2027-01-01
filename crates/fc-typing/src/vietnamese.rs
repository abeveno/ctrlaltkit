//! Gõ tiếng Việt theo cách của UniKey và EVKey: bỏ dấu tự do, kiểm tra chính tả, gõ lặp phím dấu để huỷ, trả lại phím gốc với từ sai.
//!
//! Một từ là dãy chữ cái, mỗi chữ có thể mang mũ, móc, trăng hay gạch, cộng một thanh điệu chung. Vị trí đặt thanh chỉ được tính lúc viết ra.

use crate::compose::Compose;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Telex,
    /// Như Telex, nhưng `w` đứng một mình và `[` `]` giữ nguyên.
    SimpleTelex,
    Vni,
    Viqr,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rules {
    pub style: Style,
    /// Chỉ bỏ dấu khi từ còn có thể là tiếng Việt, và trả lại phím gốc khi gõ xong một từ sai.
    pub spelling: bool,
    /// "hoà, thuý" thay vì "hòa, thúy".
    pub modern: bool,
    /// f, j, w, z được làm phụ âm đầu.
    pub foreign: bool,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules { style: Style::Telex, spelling: true, modern: false, foreign: false }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Plain,
    Hat,
    /// Móc của ơ, ư và trăng của ă: cùng một phím trong Telex, và mỗi chữ chỉ nhận một trong hai.
    Hook,
    Bar,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Letter {
    base: char,
    mark: Mark,
    upper: bool,
    /// "ư" sinh ra từ một phím `w` hoặc ngoặc vuông; gõ lại phím đó thì trả về chính nó.
    from: Option<char>,
}

/// Mỗi dòng: chữ không thanh, rồi sắc, huyền, hỏi, ngã, nặng.
const VOWELS: [[char; 6]; 12] = [
    ['a', 'á', 'à', 'ả', 'ã', 'ạ'],
    ['ă', 'ắ', 'ằ', 'ẳ', 'ẵ', 'ặ'],
    ['â', 'ấ', 'ầ', 'ẩ', 'ẫ', 'ậ'],
    ['e', 'é', 'è', 'ẻ', 'ẽ', 'ẹ'],
    ['ê', 'ế', 'ề', 'ể', 'ễ', 'ệ'],
    ['i', 'í', 'ì', 'ỉ', 'ĩ', 'ị'],
    ['o', 'ó', 'ò', 'ỏ', 'õ', 'ọ'],
    ['ô', 'ố', 'ồ', 'ổ', 'ỗ', 'ộ'],
    ['ơ', 'ớ', 'ờ', 'ở', 'ỡ', 'ợ'],
    ['u', 'ú', 'ù', 'ủ', 'ũ', 'ụ'],
    ['ư', 'ứ', 'ừ', 'ử', 'ữ', 'ự'],
    ['y', 'ý', 'ỳ', 'ỷ', 'ỹ', 'ỵ'],
];

const INITIALS: &[&str] = &[
    "", "b", "c", "ch", "d", "đ", "g", "gh", "gi", "h", "k", "kh", "l", "m", "n", "ng", "ngh", "nh", "p", "ph", "qu", "r", "s", "t", "th", "tr", "v", "x",
];
const FOREIGN: &[&str] = &["f", "j", "w", "z"];

/// Vần: nguyên âm và các phụ âm cuối đi được với nó. "-" là đứng không có phụ âm cuối.
const RHYMES: &[(&str, &str)] = &[
    ("a", "- c ch m n ng nh p t"), ("ă", "c m n ng p t"), ("â", "c m n ng p t"), ("e", "- c m n ng p t"), ("ê", "- ch m n nh p t"), ("i", "- ch m n nh p t"),
    ("o", "- c m n ng p t"), ("ô", "- c m n ng p t"), ("ơ", "- m n p t"), ("u", "- c m n ng p t"), ("ư", "- c m ng t"), ("y", "-"),
    ("ai", "-"), ("ao", "-"), ("au", "-"), ("ay", "-"), ("âu", "-"), ("ây", "-"), ("eo", "-"), ("êu", "-"), ("ia", "-"), ("iu", "-"), ("oi", "-"), ("ôi", "-"), ("ơi", "-"),
    ("ua", "-"), ("ui", "-"), ("ưa", "-"), ("ưi", "-"), ("ưu", "-"),
    ("iê", "c m n ng p t"), ("yê", "m n ng t"), ("oa", "- c ch m n ng nh p t"), ("oă", "c m n ng p t"), ("oe", "- m n ng t"), ("oo", "c n ng"), ("ôô", "c ng"),
    ("uâ", "n ng t"), ("uê", "- ch n nh"), ("uô", "c m n ng p t"), ("uơ", "-"), ("ươ", "c m n ng p t"), ("uy", "- ch n nh p t"), ("uyê", "n t"),
    ("iêu", "-"), ("yêu", "-"), ("oai", "-"), ("oao", "-"), ("oay", "-"), ("oeo", "-"), ("uây", "-"), ("uôi", "-"), ("ươi", "-"), ("ươu", "-"), ("uya", "-"), ("uyu", "-"), ("uêu", "-"),
];
/// Sau "qu", chữ u đã thuộc phụ âm đầu.
const AFTER_QU: &[(&str, &str)] = &[
    ("a", "- c ch m n ng nh p t"), ("ă", "c m n ng p t"), ("â", "c m n ng t"), ("e", "- m n ng t"), ("ê", "- ch n nh"), ("o", "- c m n ng t"), ("ô", "- c m n ng"), ("ơ", "- n t"),
    ("y", "- ch n nh p t"), ("i", "- ch n nh t"), ("ai", "-"), ("ao", "-"), ("au", "-"), ("ay", "-"), ("âu", "-"), ("ây", "-"), ("eo", "-"), ("êu", "-"), ("yê", "n t"), ("ya", "-"), ("yu", "-"), ("iu", "-"),
];

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
}

fn marked(base: char, mark: Mark) -> char {
    match (base, mark) {
        ('a', Mark::Hat) => 'â',
        ('e', Mark::Hat) => 'ê',
        ('o', Mark::Hat) => 'ô',
        ('a', Mark::Hook) => 'ă',
        ('o', Mark::Hook) => 'ơ',
        ('u', Mark::Hook) => 'ư',
        ('d', Mark::Bar) => 'đ',
        _ => base,
    }
}

fn plain(c: char) -> char {
    match c {
        'â' | 'ă' => 'a',
        'ê' => 'e',
        'ô' | 'ơ' => 'o',
        'ư' => 'u',
        'đ' => 'd',
        c => c,
    }
}

/// Chữ đã gõ còn có thể trở thành chữ này, khi chưa bỏ đủ dấu.
fn may_become(typed: &str, full: &str) -> bool {
    typed.chars().count() == full.chars().count() && typed.chars().zip(full.chars()).all(|(t, f)| t == f || t == plain(f))
}

enum Effect {
    Tone(usize),
    Mark(Mark),
}

#[derive(Clone, Debug, Default)]
pub struct Word {
    rules: Rules,
    letters: Vec<Letter>,
    tone: usize,
    keys: Vec<char>,
    /// Người dùng đã gõ lặp để huỷ dấu: từ này họ muốn đúng như đang thấy.
    undone_mark: bool,
    undone_tone: bool,
}

impl Word {
    pub fn new(rules: Rules) -> Word {
        Word { rules, ..Word::default() }
    }

    /// Phụ âm đầu dài bao nhiêu chữ, và cụm nguyên âm kết thúc ở đâu.
    fn parts(&self) -> (usize, usize) {
        let base = |i: usize| self.letters.get(i).map(|l| l.base);
        let mut start = self.letters.iter().take_while(|l| !is_vowel(l.base)).count();
        // "qu" luôn là phụ âm đầu; "gi" chỉ khi còn nguyên âm phía sau.
        if start == 1 && (base(0) == Some('q') && base(1) == Some('u') || base(0) == Some('g') && base(1) == Some('i') && base(2).is_some_and(is_vowel)) {
            start = 2;
        }
        let end = start + self.letters[start..].iter().take_while(|l| is_vowel(l.base)).count();
        (start, end)
    }

    fn lower(&self, range: std::ops::Range<usize>) -> String {
        self.letters[range].iter().map(|l| marked(l.base, l.mark)).collect()
    }

    /// Từ này là tiếng Việt (`complete`), hoặc gõ tiếp thì còn có thể thành tiếng Việt.
    fn fits(&self, complete: bool) -> bool {
        let (start, end) = self.parts();
        let initial = self.lower(0..start);
        let (vowels, last) = (self.lower(start..end), self.lower(end..self.letters.len()));
        let initials = || INITIALS.iter().chain(if self.rules.foreign { FOREIGN } else { &[] });
        if vowels.is_empty() {
            return !complete && last.is_empty() && initials().any(|i| i.starts_with(initial.as_str()) || i.starts_with('đ') && initial == "d");
        }
        if !initials().any(|i| *i == initial) {
            return false;
        }
        if last.starts_with(['c', 'p', 't']) && matches!(self.tone, 2..=4) {
            return false;
        }
        if complete && last.starts_with(['c', 'p', 't']) && self.tone == 0 {
            return false;
        }
        let rhymes = if initial == "qu" { AFTER_QU } else { RHYMES };
        let found = |vowels: &str| {
            rhymes.iter().any(|(vowel, finals)| {
                let mut finals = finals.split(' ').map(|f| f.trim_matches('-'));
                if complete { *vowel == vowels && finals.any(|f| f == last) } else { may_become(vowels, vowel) && finals.any(|f| f.starts_with(last.as_str())) }
            })
        };
        // "giếng", "giết" là viết gọn của "gi" + "iêng", "iêt".
        found(&vowels) || initial == "gi" && vowels.starts_with(['e', 'ê']) && found(&format!("i{vowels}"))
    }

    fn allowed(&self) -> bool {
        !self.rules.spelling || self.fits(false)
    }

    /// Thử một thay đổi; từ không còn hợp thì giữ nguyên như cũ.
    fn attempt(&mut self, change: impl FnOnce(&mut Word)) -> bool {
        let mut next = self.clone();
        change(&mut next);
        let good = next.allowed();
        if good {
            *self = next;
        }
        good
    }

    fn append(&mut self, c: char) {
        let base = c.to_lowercase().next().unwrap_or(c);
        self.letters.push(Letter { base, mark: Mark::Plain, upper: c != base, from: None });
        // "ưo" hay "uơ" có thêm chữ phía sau thì chỉ có thể là "ươ".
        let (start, end) = self.parts();
        let last = self.letters.len() - 1;
        if last >= start + 2 && end >= last && !self.undone_mark {
            let [u, o] = [self.letters[last - 2], self.letters[last - 1]];
            if (u.base, o.base) == ('u', 'o') && (u.mark == Mark::Hook) != (o.mark == Mark::Hook) && o.mark != Mark::Hat {
                self.attempt(|w| {
                    w.letters[last - 2].mark = Mark::Hook;
                    w.letters[last - 1].mark = Mark::Hook;
                });
            }
        }
    }

    fn tone_key(&self, key: char) -> Option<usize> {
        let keys = match self.rules.style {
            Style::Telex | Style::SimpleTelex => "zsfrxj",
            Style::Vni => "012345",
            Style::Viqr => "-'`?~.",
        };
        keys.find(key)
    }

    /// Phím này bỏ dấu gì. Trả về cả những chữ được nhận dấu.
    fn effect(&self, key: char) -> Option<(Effect, &'static str)> {
        if let Some(tone) = self.tone_key(key) {
            return Some((Effect::Tone(tone), ""));
        }
        Some(match (self.rules.style, key) {
            (Style::Telex | Style::SimpleTelex, 'a') => (Effect::Mark(Mark::Hat), "a"),
            (Style::Telex | Style::SimpleTelex, 'e') => (Effect::Mark(Mark::Hat), "e"),
            (Style::Telex | Style::SimpleTelex, 'o') => (Effect::Mark(Mark::Hat), "o"),
            (Style::Telex | Style::SimpleTelex, 'w') => (Effect::Mark(Mark::Hook), "uoa"),
            (Style::Telex | Style::SimpleTelex | Style::Viqr, 'd') | (Style::Vni, '9') => (Effect::Mark(Mark::Bar), "d"),
            (Style::Vni, '6') | (Style::Viqr, '^') => (Effect::Mark(Mark::Hat), "aeo"),
            (Style::Vni, '7') | (Style::Viqr, '+' | '*') => (Effect::Mark(Mark::Hook), "uo"),
            (Style::Vni, '8') | (Style::Viqr, '(') => (Effect::Mark(Mark::Hook), "a"),
            _ => return None,
        })
    }

    /// Đặt thanh. `false`: phím này chỉ là một chữ thường.
    fn set_tone(&mut self, tone: usize, key: char) -> bool {
        let (start, end) = self.parts();
        // Từ đã sai thì mọi phím chỉ còn là chữ thường.
        if start == end || self.undone_tone || !self.allowed() {
            return false;
        }
        if tone == self.tone {
            if tone == 0 {
                return false;
            }
            self.tone = 0;
            self.undone_tone = true;
            self.append(key);
            return true;
        }
        self.attempt(|w| w.tone = tone)
    }

    fn set_mark(&mut self, mark: Mark, bases: &str, key: char) -> bool {
        if self.undone_mark || !self.allowed() {
            return false;
        }
        if mark == Mark::Bar {
            let Some(first) = self.letters.first().filter(|l| l.base == 'd').copied() else { return false };
            if first.mark == Mark::Bar {
                self.letters[0].mark = Mark::Plain;
                self.undone_mark = true;
                self.append(key);
                return true;
            }
            return self.attempt(|w| w.letters[0].mark = Mark::Bar);
        }
        let (start, end) = self.parts();
        let found: Vec<usize> = (start..end).filter(|i| bases.contains(self.letters[*i].base)).collect();
        if mark == Mark::Hook && bases.contains('u') {
            // "uo": một phím đủ cho cả hai chữ. Riêng "huơ", "thuở" khi chưa có gì phía sau thì chỉ chữ o.
            let pair = found.windows(2).map(|p| (p[0], p[1])).find(|(u, o)| o - u == 1 && self.letters[*u].base == 'u' && self.letters[*o].base == 'o');
            if let Some((u, o)) = pair.filter(|(u, o)| self.letters[*u].mark != Mark::Hook || self.letters[*o].mark != Mark::Hook) {
                let only_o = o + 1 == self.letters.len() && self.letters[u].mark == Mark::Plain && ["h", "th", "kh"].contains(&self.lower(0..start).as_str());
                if !(only_o && self.letters[o].mark == Mark::Hook) && self.attempt(|w| {
                    w.letters[o].mark = mark;
                    if !only_o {
                        w.letters[u].mark = mark;
                    }
                }) {
                    return true;
                }
            }
        }
        // Đã có đúng dấu này rồi: gõ lặp là huỷ.
        if let Some(done) = found.iter().rev().find(|i| self.letters[**i].mark == mark).copied() {
            let letter = self.letters[done];
            if let Some(original) = letter.from {
                self.letters[done] = Letter { base: original, mark: Mark::Plain, upper: letter.upper && original.is_alphabetic(), from: None };
                if done + 1 < self.letters.len() {
                    self.append(key);
                }
            } else {
                for i in &found {
                    if self.letters[*i].mark == mark {
                        self.letters[*i].mark = Mark::Plain;
                    }
                }
                self.append(key);
            }
            self.undone_mark = true;
            return true;
        }
        // Chữ nào nhận dấu mà từ vẫn hợp thì chọn; ưu tiên chữ vừa gõ, trừ "ưa", "ưu".
        let mut order: Vec<usize> = found.into_iter().rev().collect();
        if mark == Mark::Hook {
            order.sort_by_key(|i| self.letters[*i].base != 'u');
            if !self.rules.spelling && order.iter().any(|i| self.letters[*i].base == 'a') && order.iter().any(|i| self.letters[*i].base == 'o') {
                order.sort_by_key(|i| self.letters[*i].base != 'a');
            }
        }
        order.into_iter().any(|i| self.attempt(|w| w.letters[i].mark = mark))
    }

    /// Một phím sinh ra cả chữ: `w` thành ư, `[` thành ơ, `]` thành ư.
    fn whole_letter(&mut self, key: char) -> bool {
        let lower = key.to_ascii_lowercase();
        let base = match lower {
            'w' | ']' | '}' => 'u',
            '[' | '{' => 'o',
            _ => return false,
        };
        if self.rules.style != Style::Telex {
            return false;
        }
        if let Some(last) = self.letters.last_mut().filter(|l| lower != 'w' && l.from == Some(key)) {
            *last = Letter { base: key, mark: Mark::Plain, upper: false, from: None };
            self.undone_mark = true;
            return true;
        }
        if self.undone_mark {
            return false;
        }
        let upper = key.is_ascii_uppercase() || "{}".contains(key);
        self.attempt(|w| w.letters.push(Letter { base, mark: Mark::Hook, upper, from: Some(if lower == 'w' { lower } else { key }) }))
    }

    /// Thanh nằm trên chữ nào.
    fn tone_position(&self) -> Option<usize> {
        let (start, end) = self.parts();
        if start == end {
            return None;
        }
        // Chữ có mũ, móc, trăng luôn nhận thanh; "ươ" thì là ơ.
        if let Some(marked) = (start..end).rev().find(|i| self.letters[*i].mark != Mark::Plain) {
            return Some(marked);
        }
        let closed = end < self.letters.len();
        Some(match end - start {
            1 => start,
            2 if closed => start + 1,
            2 => {
                let pair = self.lower(start..end);
                let second = self.rules.modern && ["oa", "oe", "uy"].contains(&pair.as_str()) || pair == "oo" || pair == "uo" || pair == "ie" || pair == "ye" || pair == "ue";
                start + usize::from(second)
            }
            _ => start + 1,
        })
    }

    fn is_changed(&self) -> bool {
        self.tone != 0 || self.letters.iter().any(|l| l.mark != Mark::Plain)
    }

    /// Phím cần gõ để có lại từ đang thấy, sau khi vài chữ đã bị xoá.
    fn retype(&mut self) {
        let style = self.rules.style;
        let mut keys = Vec::new();
        for letter in &self.letters {
            let case = |c: char| if letter.upper { c.to_ascii_uppercase() } else { c };
            if let Some(from) = letter.from {
                keys.push(case(from));
                continue;
            }
            keys.push(case(letter.base));
            let telex = matches!(style, Style::Telex | Style::SimpleTelex);
            keys.extend(match letter.mark {
                Mark::Plain => None,
                Mark::Hat => Some(if telex { letter.base } else if style == Style::Vni { '6' } else { '^' }),
                Mark::Hook => Some(if telex { 'w' } else if style == Style::Viqr { if letter.base == 'a' { '(' } else { '+' } } else if letter.base == 'a' { '8' } else { '7' }),
                Mark::Bar => Some(if style == Style::Vni { '9' } else { 'd' }),
            });
        }
        if self.tone > 0 {
            keys.extend(match style {
                Style::Telex | Style::SimpleTelex => "zsfrxj",
                Style::Vni => "012345",
                Style::Viqr => "-'`?~.",
            }.chars().nth(self.tone));
        }
        self.keys = keys;
    }
}

impl Compose for Word {
    fn push(&mut self, c: char) -> bool {
        let key = c.to_ascii_lowercase();
        let special = match self.rules.style {
            Style::Telex => "[]{}".contains(c),
            // Các dấu này chỉ có nghĩa khi đang gõ dở một từ.
            Style::Viqr => !self.letters.is_empty() && "'`?~.^(+*-".contains(c),
            _ => false,
        };
        if !c.is_ascii_alphanumeric() && !special {
            return false;
        }
        let before = self.clone();
        let handled = match self.effect(key) {
            Some((Effect::Tone(tone), _)) => self.set_tone(tone, c),
            Some((Effect::Mark(mark), bases)) => self.set_mark(mark, bases, c),
            None => false,
        } || self.whole_letter(c);
        if !handled {
            if !c.is_ascii_alphanumeric() && !(special && self.undone_mark) {
                // Dấu câu không bỏ được vào từ nào thì là dấu câu.
                *self = before;
                return false;
            }
            self.append(c);
        }
        self.keys.push(c);
        true
    }

    fn text(&self) -> String {
        let position = self.tone_position();
        let write = |(i, letter): (usize, &Letter)| {
            let c = marked(letter.base, letter.mark);
            let c = if position == Some(i) { VOWELS.iter().find(|v| v[0] == c).map_or(c, |v| v[self.tone]) } else { c };
            if letter.upper { c.to_uppercase().next().unwrap_or(c) } else { c }
        };
        self.letters.iter().enumerate().map(write).collect()
    }

    fn backspace(&mut self) {
        self.letters.pop();
        let (start, end) = self.parts();
        if start == end {
            self.tone = 0;
        }
        self.undone_mark = false;
        self.undone_tone = false;
        self.retype();
    }

    fn is_empty(&self) -> bool {
        self.letters.is_empty()
    }

    fn corrected(&self) -> Option<String> {
        let (start, end) = self.parts();
        // "đt", "đc", "đk": viết tắt quen dùng, không phải gõ nhầm.
        let short = start == end && self.letters.first().is_some_and(|l| l.mark == Mark::Bar);
        let wrong = self.rules.spelling && self.is_changed() && !self.undone_mark && !self.undone_tone && !short && !self.fits(true);
        wrong.then(|| self.keys.iter().collect())
    }

    fn is_word(&self) -> bool {
        self.fits(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(style: Style, keys: &str) -> Word {
        let mut word = Word::new(Rules { style, ..Rules::default() });
        keys.chars().for_each(|c| assert!(word.push(c), "{keys}: {c}"));
        word
    }

    fn finished(style: Style, keys: &str) -> String {
        let word = word(style, keys);
        word.corrected().unwrap_or_else(|| word.text())
    }

    #[test]
    fn telex() {
        for (keys, expected) in [
            ("tieengs", "tiếng"), ("vieejt", "việt"), ("Vietej", "Việt"), ("tuowng", "tương"), ("thuowr", "thuở"), ("thuowngf", "thường"), ("huow", "huơ"), ("quowr", "quở"),
            ("dduwowcj", "được"), ("dduocwj", "được"), ("duocdjw", "được"), ("nguowif", "người"), ("nguoiwf", "người"), ("hoaf", "hòa"), ("thuys", "thúy"), ("toans", "toán"),
            ("giuwowngf", "giường"), ("giuongwf", "giường"), ("gif", "gì"), ("gias", "giá"), ("gieengs", "giếng"), ("ginf", "gìn"), ("quaans", "quấn"), ("quys", "quý"), ("quyeenr", "quyển"),
            ("ngoeof", "ngoèo"), ("khuyur", "khuỷu"), ("khuya", "khuya"), ("nghieeng", "nghiêng"), ("yeeus", "yếu"), ("uyeens", "uyến"), ("luwu", "lưu"), ("luuw", "lưu"), ("muaw", "mưa"),
            ("hoawcj", "hoặc"), ("hoacwj", "hoặc"), ("DDAF", "ĐÀ"), ("Ddaf", "Đà"), ("awn", "ăn"), ("wng", "ưng"), ("tw", "tư"), ("nhw", "như"), ("ruwowuj", "rượu"), ("ruouwj", "rượu"),
            ("ddt", "đt"), ("ddc", "đc"), ("ddk", "đk"), ("xooong", "xoong"), ("gooongf", "goòng"), ("t[", "tơ"), ("]ng", "ưng"), ("[[", "["), ("T}", "TƯ"), ("casch", "cách"), ("huynhf", "huỳnh"),
            ("thueer", "thuể"), ("thuees", "thuế"), ("queej", "quệ"), ("quoocs", "quốc"), ("nguyeenx", "nguyễn"), ("nguyenex", "nguyễn"), ("loanj", "loạn"), ("cuar", "của"), ("mias", "mía"),
        ] {
            assert_eq!(finished(Style::Telex, keys), expected, "{keys}");
        }
    }

    #[test]
    fn doubled_keys_undo() {
        for (keys, expected) in [("aaa", "aa"), ("ass", "as"), ("ddd", "dd"), ("ww", "w"), ("www", "ww"), ("uww", "uw"), ("class", "class"), ("tesst", "test"), ("offf", "off"), ("aww", "aw"), ("uoww", "uow"), ("asss", "ass"), ("sees", "sế")] {
            let typed = word(Style::Telex, keys);
            let text = typed.corrected().unwrap_or_else(|| typed.text());
            assert_eq!(text, expected, "{keys}");
        }
        assert_eq!(finished(Style::Vni, "a11"), "a1");
        assert_eq!(finished(Style::Vni, "a66"), "a6");
        assert_eq!(finished(Style::Viqr, "a''"), "a'");
    }

    #[test]
    fn other_languages_come_back() {
        for keys in ["user", "case", "window", "windows", "data", "banana", "google", "fix", "export", "server", "website", "files", "software", "drive", "Facebook", "YouTube", "js", "CEO", "video", "photo", "word", "excel", "zoom", "code", "view", "release", "browser", "x86", "mp3", "4k"] {
            assert_eq!(finished(Style::Telex, keys), keys);
        }
        for keys in ["mp3", "h2o", "a4x", "2026", "f5", "abc123"] {
            assert_eq!(finished(Style::Vni, keys), keys);
        }
    }

    #[test]
    fn other_styles() {
        for (keys, expected) in [("tie6ng1", "tiếng"), ("tieng61", "tiếng"), ("d9uo7c5", "được"), ("duoc975", "được"), ("thuo73", "thuở"), ("an8", "ăn"), ("dua73", "dửa"), ("hoa2", "hòa"), ("nguoi72", "người")] {
            assert_eq!(finished(Style::Vni, keys), expected, "{keys}");
        }
        for (keys, expected) in [("tie^'ng", "tiếng"), ("ddu+o+.c", "được"), ("ddu+o+c.", "được"), ("a(n", "ăn"), ("ho?i", "hỏi")] {
            assert_eq!(finished(Style::Viqr, keys), expected, "{keys}");
        }
        for (keys, expected) in [("tuw", "tư"), ("w", "w"), ("tw", "tw")] {
            assert_eq!(finished(Style::SimpleTelex, keys), expected);
        }
        let mut viqr = Word::new(Rules { style: Style::Viqr, ..Rules::default() });
        assert!(!viqr.push('.'));
        assert!(viqr.push('b') && !viqr.push('.'));
        let mut modern = Word::new(Rules { modern: true, ..Rules::default() });
        "hoaf".chars().for_each(|c| _ = modern.push(c));
        assert_eq!(modern.text(), "hoà");
        modern.push('n');
        assert_eq!(modern.text(), "hoàn");
        let mut foreign = Word::new(Rules { foreign: true, ..Rules::default() });
        "zoos".chars().for_each(|c| _ = foreign.push(c));
        assert_eq!((foreign.text(), foreign.corrected()), ("zố".into(), None));
    }

    #[test]
    fn backspace_moves_the_tone_back() {
        let mut word = word(Style::Telex, "toans");
        word.backspace();
        assert_eq!(word.text(), "tóa");
        word.backspace();
        assert_eq!(word.text(), "tó");
        word.push('i');
        assert_eq!(word.text(), "tói");
        (0..3).for_each(|_| word.backspace());
        assert!(word.is_empty() && word.text().is_empty());
    }

    /// Mọi từ tiếng Việt trong tài liệu của dự án, gõ bằng mọi kiểu, dấu đặt ngay hay đặt cuối từ, đều ra đúng từ đó.
    #[test]
    fn every_word_of_real_text() {
        let text = [include_str!("../../../CHANGELOG.vi.md"), include_str!("../../../README.vi.md")].concat();
        let letters: std::collections::HashMap<char, (Letter, usize)> = "aăâeêioôơuưydđ".chars().chain('a'..='z').flat_map(|c| {
            let mark = match c { 'â' | 'ê' | 'ô' => Mark::Hat, 'ă' | 'ơ' | 'ư' => Mark::Hook, 'đ' => Mark::Bar, _ => Mark::Plain };
            let forms = VOWELS.iter().find(|v| v[0] == c).map_or(vec![c], |v| v.to_vec());
            forms.into_iter().enumerate().flat_map(move |(tone, form)| {
                [false, true].map(|upper| (if upper { form.to_uppercase().next().unwrap() } else { form }, (Letter { base: plain(c), mark, upper, from: None }, tone)))
            })
        }).collect();
        let mut words: Vec<&str> = text.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty() && !w.is_ascii()).collect();
        words.sort();
        words.dedup();
        let (mut checked, mut strange) = (0, Vec::new());
        for original in words {
            let Some(parsed) = original.chars().map(|c| letters.get(&c).copied()).collect::<Option<Vec<_>>>() else { continue };
            for style in [Style::Telex, Style::SimpleTelex, Style::Vni, Style::Viqr] {
                let mut model = Word::new(Rules { style, ..Rules::default() });
                model.letters = parsed.iter().map(|p| Letter { upper: false, ..p.0 }).collect();
                model.tone = parsed.iter().map(|p| p.1).max().unwrap();
                let (start, end) = model.parts();
                if start != end && !model.fits(true) {
                    strange.push(original);
                    continue;
                }
                model.retype();
                let expected = model.text();
                assert_eq!(finished(style, &model.keys.iter().collect::<String>()), expected, "{original} {style:?}");
                // Gõ hết chữ trước rồi mới bỏ dấu. Dấu móc của "ươ" chỉ cần một phím.
                let mut base: Vec<char> = model.letters.iter().map(|l| l.base).collect();
                let typed: String = base.iter().collect();
                let mut marks: String = model.keys.iter().filter(|k| base.iter().position(|b| b == *k).map(|i| base.remove(i)).is_none()).collect();
                if model.lower(start..end).contains("ươ") {
                    marks = ["ww", "77", "++"].into_iter().fold(marks, |m, twice| m.replacen(twice, &twice[1..], 1));
                }
                assert_eq!(finished(style, &(typed.clone() + &marks)), expected, "{original} {style:?} {typed}{marks}");
                checked += 1;
            }
        }
        strange.dedup();
        println!("{checked} lượt; không phải tiếng Việt: {strange:?}");
        assert!(checked > 2000, "{checked}");
    }

    /// Mọi âm tiết tiếng Việt có thể có.
    #[test]
    fn every_syllable() {
        let mut checked = 0;
        for initial in INITIALS {
            for (vowel, finals) in if *initial == "qu" { AFTER_QU } else { RHYMES } {
                // "gi" + "i..." viết chung một chữ i.
                // "uơ" chỉ có trong "huơ", "thuở", "khuơ"; chỗ khác thì một phím móc là "ươ".
                if *initial == "gi" && vowel.starts_with('i') || *vowel == "uơ" && !["h", "th", "kh"].contains(initial) {
                    continue;
                }
                for last in finals.split(' ').map(|f| f.trim_matches('-')) {
                    for tone in if last.starts_with(['c', 'p', 't']) { [1, 5, 1, 5, 1, 5] } else { [0, 1, 2, 3, 4, 5] } {
                        for style in [Style::Telex, Style::SimpleTelex, Style::Vni, Style::Viqr] {
                            let mut model = Word::new(Rules { style, ..Rules::default() });
                            let syllable = [initial, *vowel, last].concat();
                            model.letters = syllable.chars().map(|c| {
                                let mark = match c { 'â' | 'ê' | 'ô' => Mark::Hat, 'ă' | 'ơ' | 'ư' => Mark::Hook, 'đ' => Mark::Bar, _ => Mark::Plain };
                                Letter { base: plain(c), mark, upper: false, from: None }
                            }).collect();
                            model.tone = tone;
                            assert!(model.fits(true), "{syllable}");
                            model.retype();
                            let keys: String = model.keys.iter().collect();
                            // "oo", "ôô" phải gõ lặp để không thành "ô".
                            if vowel.contains("oo") || *vowel == "ôô" {
                                continue;
                            }
                            assert_eq!(finished(style, &keys), model.text(), "{keys}");
                            checked += 1;
                        }
                    }
                }
            }
        }
        assert!(checked > 50_000, "{checked}");
    }
}
