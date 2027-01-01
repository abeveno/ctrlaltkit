//! Chữ Hán thành âm vị của Kokoro: tra phiên âm theo cụm từ dài nhất, rồi đổi sang ký hiệu IPA kèm thanh điệu.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result};

pub struct Chinese {
    letters: HashMap<char, String>,
    phrases: HashMap<String, String>,
    longest: usize,
}

const INITIALS: &[(&str, &str)] = &[
    ("zh", "ꭧ"), ("ch", "ꭧʰ"), ("sh", "ʂ"), ("b", "p"), ("c", "ʦʰ"), ("d", "t"), ("f", "f"), ("g", "k"), ("h", "x"), ("j", "ʨ"), ("k", "kʰ"), ("l", "l"), ("m", "m"), ("n", "n"), ("p", "pʰ"), ("q", "ʨʰ"),
    ("r", "ɻ"), ("s", "s"), ("t", "tʰ"), ("x", "ɕ"), ("z", "ʦ"),
];
/// `0` là chỗ của thanh điệu.
const FINALS: &[(&str, &str)] = &[
    ("a", "a0"), ("ai", "ai0"), ("an", "a0n"), ("ang", "a0ŋ"), ("ao", "au0"), ("e", "ɤ0"), ("ei", "ei0"), ("en", "ə0n"), ("eng", "ə0ŋ"), ("i", "i0"), ("ia", "ja0"), ("ian", "jɛ0n"), ("iang", "ja0ŋ"),
    ("iao", "jau0"), ("ie", "je0"), ("in", "i0n"), ("iou", "jou0"), ("ing", "i0ŋ"), ("iong", "jʊ0ŋ"), ("ong", "ʊ0ŋ"), ("ou", "ou0"), ("u", "u0"), ("uei", "wei0"), ("ua", "wa0"), ("uai", "wai0"),
    ("uan", "wa0n"), ("uen", "wə0n"), ("uang", "wa0ŋ"), ("ueng", "wə0ŋ"), ("uo", "wo0"), ("o", "wo0"), ("ü", "y0"), ("üe", "ɥe0"), ("üan", "ɥɛ0n"), ("ün", "y0n"),
];
/// Tiếng đứng một mình, không theo bảng trên.
const ALONE: &[(&str, &str)] = &[("er", "ɚ0"), ("o", "ɔ0"), ("ê", "ɛ0"), ("yo", "jɔ0"), ("m", "m0"), ("n", "n0"), ("ng", "ŋ0"), ("hm", "hm0"), ("hng", "hŋ0")];
const TONES: [&str; 5] = ["→", "↗", "↓", "↘", ""];

/// Bỏ dấu thanh: `hǎo` thành (`hao`, 3).
fn plain(pinyin: &str) -> (String, usize) {
    const MARKED: &[(&str, char)] = &[("āáǎà", 'a'), ("ēéěè", 'e'), ("īíǐì", 'i'), ("ōóǒò", 'o'), ("ūúǔù", 'u'), ("ǖǘǚǜ", 'ü'), ("\u{0}ńňǹ", 'n'), ("\u{0}ḿ\u{0}\u{0}", 'm')];
    let mut tone = 5;
    let letters = pinyin
        .chars()
        .filter_map(|c| {
            if let Some((index, letter)) = MARKED.iter().find_map(|(row, letter)| Some((row.chars().position(|m| m == c)?, *letter))) {
                tone = index + 1;
                return Some(letter);
            }
            // Dấu rời, như trong "ê̄" hoặc "m̀".
            match c {
                '\u{304}' => tone = 1,
                '\u{301}' => tone = 2,
                '\u{30c}' => tone = 3,
                '\u{300}' => tone = 4,
                _ => return Some(c),
            }
            None
        })
        .collect();
    (letters, tone)
}

/// Một tiếng pinyin có dấu thành âm vị.
fn sound(pinyin: &str) -> Option<String> {
    let (letters, tone) = plain(&pinyin.to_lowercase());
    let find = |table: &[(&str, &'static str)], key: &str| table.iter().find(|(k, _)| *k == key).map(|(_, v)| *v);
    let tone = TONES[tone - 1];
    if let Some(sounds) = find(ALONE, &letters) {
        return Some(sounds.replace('0', tone));
    }
    // Viết đủ: "yi" là "i", "wu" là "u", "yu" là "ü", "you" là "iou", "wei" là "uei".
    let (initial, last) = match letters.strip_prefix('y').map(|r| ('y', r)).or_else(|| letters.strip_prefix('w').map(|r| ('w', r))) {
        Some(('y', rest)) if rest.starts_with('i') => ("", rest.to_owned()),
        Some(('y', rest)) if rest.starts_with(['u', 'ü']) => ("", format!("ü{}", &rest[rest.chars().next()?.len_utf8()..])),
        Some(('y', rest)) => ("", format!("i{rest}")),
        Some((_, "u")) => ("", "u".to_owned()),
        Some((_, rest)) => ("", format!("u{rest}")),
        None => {
            let initial = INITIALS.iter().map(|(k, _)| *k).find(|k| letters.starts_with(k)).unwrap_or("");
            let rest = &letters[initial.len()..];
            let rest = match (initial, rest) {
                ("j" | "q" | "x", _) if rest.starts_with('u') => format!("ü{}", &rest[1..]),
                (_, "iu") => "iou".to_owned(),
                (_, "ui") => "uei".to_owned(),
                (_, "un") => "uen".to_owned(),
                _ => rest.to_owned(),
            };
            (initial, rest)
        }
    };
    let last = match (initial, last.as_str()) {
        ("zh" | "ch" | "sh" | "r" | "z" | "c" | "s", "i") => "ɨ0",
        _ => find(FINALS, &last)?,
    };
    Some(format!("{}{}", find(INITIALS, initial).unwrap_or_default(), last.replace('0', tone)))
}

fn is_chinese(c: char) -> bool {
    matches!(c, '\u{3007}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{20000}'..='\u{323af}')
}

fn mark(c: char) -> &'static str {
    match c {
        '、' | '，' | ',' => ", ",
        '。' | '．' | '.' => ". ",
        '！' | '!' => "! ",
        '？' | '?' => "? ",
        '：' | ':' => ": ",
        '；' | ';' => "; ",
        '《' | '「' | '『' | '【' | '〈' | '“' => " “",
        '》' | '」' | '』' | '】' | '〉' | '”' => "” ",
        '（' | '(' => " (",
        '）' | ')' => ") ",
        '…' => "… ",
        '—' => "— ",
        _ => " ",
    }
}

impl Chinese {
    pub fn open(folder: &Path) -> Result<Chinese> {
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).with_context(|| name.to_owned());
        let letters = read("pinyin.txt")?
            .lines()
            .filter_map(|line| {
                let (code, rest) = line.strip_prefix("U+")?.split_once(':')?;
                let first = rest.split('#').next()?.split(',').next()?.trim();
                Some((char::from_u32(u32::from_str_radix(code, 16).ok()?)?, first.to_owned()))
            })
            .collect();
        let phrases: HashMap<String, String> = read("phrases.txt")?.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned())).collect();
        let longest = phrases.keys().map(|k| k.chars().count()).max().unwrap_or(1);
        Ok(Chinese { letters, phrases, longest })
    }

    pub fn phonemize(&self, text: &str) -> String {
        // Bảng phiên âm viết bằng chữ giản thể: 銀行 phải tra như 银行 mới ra đúng âm "háng".
        let chars: Vec<char> = spell_numbers(&crate::system::simplified(text)).chars().collect();
        let mut output = String::new();
        let mut at = 0;
        while at < chars.len() {
            if !is_chinese(chars[at]) {
                if chars[at].is_ascii_alphabetic() {
                    output.push(chars[at].to_ascii_lowercase());
                } else {
                    output.push_str(mark(chars[at]));
                }
                at += 1;
                continue;
            }
            let found = (2..=self.longest.min(chars.len() - at)).rev().find_map(|n| {
                let word: String = chars[at..at + n].iter().collect();
                Some((n, self.phrases.get(&word)?.clone()))
            });
            let (length, pinyin) = found.unwrap_or_else(|| (1, self.letters.get(&chars[at]).cloned().unwrap_or_default()));
            let mut syllables: Vec<String> = pinyin.split_whitespace().map(str::to_owned).collect();
            if length == 1 {
                soften(chars[at], chars.get(at + 1).and_then(|c| self.letters.get(c)), &mut syllables);
            }
            // Trợ từ dính vào từ đứng trước.
            if !"的了着过们吗呢吧啊".contains(chars[at]) || length > 1 {
                output.push(' ');
            }
            output.extend(syllables.iter().filter_map(|s| sound(s)));
            at += length;
        }
        super::kokoro::tidy(&output)
    }
}

/// 不 và 一 đổi thanh theo tiếng đứng sau.
fn soften(letter: char, next: Option<&String>, syllables: &mut Vec<String>) {
    let next = next.map_or(5, |p| plain(p).1);
    let changed = match (letter, next) {
        ('不', 4) => "bú",
        ('一', 4) => "yí",
        ('一', 1..=3) => "yì",
        // Cách đọc thường gặp của những chữ nhiều âm.
        ('的', _) => "de",
        ('了', _) => "le",
        ('着', _) => "zhe",
        ('地', _) => "dì",
        ('得', _) => "de",
        _ => return,
    };
    *syllables = vec![changed.to_owned()];
}

/// Đổi số viết bằng chữ số thành chữ Hán: 2024年 đọc từng số, 3.5 đọc cả phần lẻ, 12% thêm 百分之.
fn spell_numbers(text: &str) -> String {
    let chars: Vec<char> = text.chars().map(|c| if ('０'..='９').contains(&c) { char::from_u32(c as u32 - 0xfee0).unwrap_or(c) } else { c }).collect();
    let mut output = String::new();
    let mut at = 0;
    while at < chars.len() {
        if !chars[at].is_ascii_digit() {
            output.push(chars[at]);
            at += 1;
            continue;
        }
        let start = at;
        while at < chars.len() && (chars[at].is_ascii_digit() || (chars[at] == ',' && chars.get(at + 1..at + 4).is_some_and(|d| d.iter().all(char::is_ascii_digit)))) {
            at += 1;
        }
        let whole: String = chars[start..at].iter().filter(|c| **c != ',').collect();
        let mut fraction = String::new();
        if chars.get(at) == Some(&'.') && chars.get(at + 1).is_some_and(char::is_ascii_digit) {
            at += 1;
            while at < chars.len() && chars[at].is_ascii_digit() {
                fraction.push(chars[at]);
                at += 1;
            }
        }
        let year = chars.get(at) == Some(&'年') && whole.len() == 4;
        let mut spoken = if year || (whole.len() > 1 && whole.starts_with('0')) { one_by_one(&whole) } else { number(&whole) };
        if !fraction.is_empty() {
            spoken.push('点');
            spoken.push_str(&one_by_one(&fraction));
        }
        if matches!(chars.get(at), Some('%' | '％')) {
            at += 1;
            spoken = format!("百分之{spoken}");
        }
        output.push_str(&spoken);
    }
    output
}

const NAMES: [char; 10] = ['零', '一', '二', '三', '四', '五', '六', '七', '八', '九'];

fn one_by_one(digits: &str) -> String {
    digits.chars().filter_map(|c| NAMES.get(c.to_digit(10)? as usize)).collect()
}

fn number(digits: &str) -> String {
    let digits = digits.trim_start_matches('0');
    if digits.is_empty() {
        return "零".into();
    }
    if digits.len() > 16 {
        return one_by_one(digits);
    }
    let values: Vec<usize> = digits.chars().filter_map(|c| c.to_digit(10)).map(|d| d as usize).collect();
    let mut output = String::new();
    let mut zero = false;
    let mut group = false;
    for (index, value) in values.iter().enumerate() {
        let place = values.len() - 1 - index;
        if *value == 0 {
            zero = true;
        } else {
            if std::mem::take(&mut zero) && !output.is_empty() {
                output.push('零');
            }
            // Từ 10 tới 19 nói 十, không nói 一十.
            if *value != 1 || place % 4 != 1 || !output.is_empty() {
                output.push(NAMES[*value]);
            }
            output.push_str(["", "十", "百", "千"][place % 4]);
            group = true;
        }
        if place % 4 == 0 && std::mem::take(&mut group) {
            output.push_str(["", "万", "亿", "万亿"][place / 4]);
        }
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinyin_becomes_sounds() {
        for (pinyin, sounds) in [("nǐ", "ni↓"), ("hǎo", "xau↓"), ("zhōng", "ꭧʊ→ŋ"), ("guó", "kwo↗"), ("yuè", "ɥe↘"), ("xué", "ɕɥe↗"), ("shì", "ʂɨ↘"), ("wǒ", "wo↓"), ("yǒu", "jou↓"), ("wèi", "wei↘"), ("jiǔ", "ʨjou↓"), ("de", "tɤ"), ("èr", "ɚ↘"), ("lǜ", "ly↘"), ("yīng", "i→ŋ"), ("wú", "u↗"), ("yuán", "ɥɛ↗n"), ("bō", "pwo→"), ("cūn", "ʦʰwə→n"), ("yòng", "jʊ↘ŋ")] {
            assert_eq!(sound(pinyin).as_deref(), Some(sounds), "{pinyin}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn traditional_letters_are_looked_up_as_simplified() {
        assert_eq!(crate::system::simplified("銀行與圖書館 PDF"), "银行与图书馆 PDF");
    }

    #[test]
    fn numbers_are_spelled() {
        assert_eq!(spell_numbers("2024年3月15日"), "二零二四年三月十五日");
        assert_eq!(spell_numbers("12.5%，1,205元，10086"), "百分之十二点五，一千二百零五元，一万零八十六");
        assert_eq!(spell_numbers("20000和110000000"), "二万和一亿一千万");
    }
}
