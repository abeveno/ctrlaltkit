//! Tiếng Hàn, bàn phím 2 bộ (두벌식): phím là tự mẫu, tự ghép thành âm tiết ngay tại chỗ.

use crate::compose::Compose;

const KEYS: &str = "qwertyuiopasdfghjklzxcvbnm";
const JAMO: &str = "ㅂㅈㄷㄱㅅㅛㅕㅑㅐㅔㅁㄴㅇㄹㅎㅗㅓㅏㅣㅋㅌㅊㅍㅠㅜㅡ";
/// Phím có Shift: chỉ vài phím khác phím thường.
const SHIFTED: [(char, char); 7] = [('q', 'ㅃ'), ('w', 'ㅉ'), ('e', 'ㄸ'), ('r', 'ㄲ'), ('t', 'ㅆ'), ('o', 'ㅒ'), ('p', 'ㅖ')];
const INITIALS: &str = "ㄱㄲㄴㄷㄸㄹㅁㅂㅃㅅㅆㅇㅈㅉㅊㅋㅌㅍㅎ";
const VOWELS: &str = "ㅏㅐㅑㅒㅓㅔㅕㅖㅗㅘㅙㅚㅛㅜㅝㅞㅟㅠㅡㅢㅣ";
/// Vị trí 0 là không có phụ âm cuối.
const FINALS: &str = " ㄱㄲㄳㄴㄵㄶㄷㄹㄺㄻㄼㄽㄾㄿㅀㅁㅂㅄㅅㅆㅇㅈㅊㅋㅌㅍㅎ";
const PAIRS: [(&str, char); 18] = [
    ("ㅗㅏ", 'ㅘ'), ("ㅗㅐ", 'ㅙ'), ("ㅗㅣ", 'ㅚ'), ("ㅜㅓ", 'ㅝ'), ("ㅜㅔ", 'ㅞ'), ("ㅜㅣ", 'ㅟ'), ("ㅡㅣ", 'ㅢ'), ("ㄱㅅ", 'ㄳ'), ("ㄴㅈ", 'ㄵ'), ("ㄴㅎ", 'ㄶ'), ("ㄹㄱ", 'ㄺ'), ("ㄹㅁ", 'ㄻ'),
    ("ㄹㅂ", 'ㄼ'), ("ㄹㅅ", 'ㄽ'), ("ㄹㅌ", 'ㄾ'), ("ㄹㅍ", 'ㄿ'), ("ㄹㅎ", 'ㅀ'), ("ㅂㅅ", 'ㅄ'),
];

fn place(list: &str, c: char) -> Option<u32> {
    list.chars().position(|x| x == c).map(|i| i as u32)
}

fn pair(a: char, b: char) -> Option<char> {
    PAIRS.iter().find(|(two, _)| two.chars().eq([a, b])).map(|(_, one)| *one)
}

fn jamo(key: char) -> Option<char> {
    let lower = key.to_ascii_lowercase();
    let shifted = if key.is_ascii_uppercase() { SHIFTED.iter().find(|(k, _)| *k == lower).map(|(_, j)| *j) } else { None };
    shifted.or_else(|| KEYS.find(lower).and_then(|i| JAMO.chars().nth(i)))
}

fn is_vowel(c: char) -> bool {
    place(VOWELS, c).is_some()
}

/// Một âm tiết, ghi bằng các phím đã gõ ra nó.
#[derive(Clone, Debug, Default)]
struct Syllable {
    initial: Option<char>,
    vowel: Vec<char>,
    last: Vec<char>,
}

fn joined(parts: &[char]) -> Option<char> {
    match parts {
        [one] => Some(*one),
        [a, b] => pair(*a, *b),
        _ => None,
    }
}

impl Syllable {
    fn text(&self) -> String {
        let vowel = joined(&self.vowel);
        if let (Some(initial), Some(vowel)) = (self.initial.and_then(|c| place(INITIALS, c)), vowel.and_then(|c| place(VOWELS, c))) {
            let last = joined(&self.last).and_then(|c| place(FINALS, c)).unwrap_or(0);
            return char::from_u32(0xac00 + (initial * 21 + vowel) * 28 + last).map(String::from).unwrap_or_default();
        }
        self.initial.into_iter().chain(vowel).collect()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Word {
    done: Vec<Syllable>,
    current: Syllable,
}

impl Word {
    fn close(&mut self) {
        if !self.current.text().is_empty() {
            self.done.push(std::mem::take(&mut self.current));
        }
    }

    fn consonant(&mut self, c: char) {
        if !self.current.vowel.is_empty() && self.current.initial.is_some() {
            let mut last = self.current.last.clone();
            last.push(c);
            if joined(&last).and_then(|c| place(FINALS, c)).is_some() {
                self.current.last = last;
                return;
            }
        }
        self.close();
        self.current.initial = Some(c);
    }

    fn vowel(&mut self, c: char) {
        // Phụ âm cuối vừa gõ hoá ra là phụ âm đầu của âm tiết sau.
        if let Some(moved) = self.current.last.pop() {
            self.close();
            self.current = Syllable { initial: Some(moved), vowel: vec![c], last: Vec::new() };
            return;
        }
        let mut vowel = self.current.vowel.clone();
        vowel.push(c);
        if joined(&vowel).is_none() {
            self.close();
            vowel = vec![c];
        }
        self.current.vowel = vowel;
    }
}

impl Compose for Word {
    fn push(&mut self, c: char) -> bool {
        let Some(jamo) = jamo(c).filter(|_| c.is_ascii_alphabetic()) else { return false };
        if is_vowel(jamo) { self.vowel(jamo) } else { self.consonant(jamo) }
        true
    }

    fn text(&self) -> String {
        self.done.iter().chain([&self.current]).map(Syllable::text).collect()
    }

    /// Âm tiết đang ghép thì gỡ từng tự mẫu, âm tiết đã xong thì xoá cả.
    fn backspace(&mut self) {
        let current = &mut self.current;
        if current.last.pop().is_none() && current.vowel.pop().is_none() && current.initial.take().is_none() {
            self.done.pop();
        }
    }

    fn is_empty(&self) -> bool {
        self.done.is_empty() && self.current.text().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(keys: &str) -> Word {
        let mut word = Word::default();
        keys.chars().for_each(|c| assert!(word.push(c)));
        word
    }

    #[test]
    fn syllables() {
        for (keys, expected) in [
            ("dkssudgktpdy", "안녕하세요"), ("gksrnr", "한국"), ("ekfr", "닭"), ("ekfrdl", "닭이"), ("ekfrl", "달기"), ("dkswek", "앉다"), ("dkswk", "안자"), ("Qkfrkd", "빨강"), ("dho", "왜"), ("rhkgkr", "과학"),
            ("dml", "의"), ("zz", "ㅋㅋ"), ("bb", "ㅠㅠ"), ("rkqt", "값"), ("rkqtdl", "값이"), ("dlTek", "있다"), ("Eh", "또"), ("dhksfy", "완료"), ("DKSSUD", "안녕"), ("anj", "뭐"),
        ] {
            assert_eq!(word(keys).text(), expected, "{keys}");
        }
        assert!(!Word::default().push('1') && !Word::default().push(' '));
    }

    #[test]
    fn backspace_takes_one_letter_then_whole_syllables() {
        let mut word = word("gksrmf");
        let mut seen = Vec::new();
        while !word.is_empty() {
            word.backspace();
            seen.push(word.text());
        }
        assert_eq!(seen, ["한그", "한ㄱ", "한", ""]);
    }

    /// Mọi âm tiết Hangul ghép được từ các phím.
    #[test]
    fn every_syllable() {
        let key = |j: char| SHIFTED.iter().find(|(_, s)| *s == j).map(|(k, _)| k.to_ascii_uppercase()).or_else(|| JAMO.chars().position(|x| x == j).map(|i| KEYS.as_bytes()[i] as char));
        let keys = |j: char| -> Option<String> {
            PAIRS.iter().find(|(_, one)| *one == j).map_or_else(|| key(j).map(String::from), |(two, _)| two.chars().map(key).collect())
        };
        for code in 0xac00..=0xd7a3u32 {
            let index = code - 0xac00;
            let parts = [INITIALS.chars().nth(index as usize / 588), VOWELS.chars().nth(index as usize / 28 % 21), FINALS.chars().nth(index as usize % 28).filter(|c| *c != ' ')];
            let typed: String = parts.into_iter().flatten().map(|j| keys(j).unwrap()).collect();
            assert_eq!(word(&typed).text(), char::from_u32(code).unwrap().to_string(), "{typed}");
        }
    }
}
