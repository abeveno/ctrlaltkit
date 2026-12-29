//! Chữ thành âm vị bằng eSpeak NG, theo đúng cách bộ `misaki` của Kokoro dùng nó.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{Context, Result, ensure};
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::GetProcAddress;
use windows::core::PCSTR;

use crate::neural::load_library;

type Initialize = unsafe extern "C" fn(c_int, c_int, *const c_char, c_int) -> c_int;
type SetVoice = unsafe extern "C" fn(*const c_char) -> c_int;
type ToPhonemes = unsafe extern "C" fn(*mut *const c_void, c_int, c_int) -> *const c_char;

/// Thư viện chỉ có một trạng thái chung cho cả chương trình.
static LOCK: Mutex<()> = Mutex::new(());

pub struct Espeak {
    folder: PathBuf,
    language: CString,
    set_voice: SetVoice,
    to_phonemes: ToPhonemes,
}

/// Dấu câu được giữ nguyên, không đưa qua eSpeak.
const MARKS: &str = ";:,.!?¡¿—…\"«»“”(){}[]";

fn function(library: HMODULE, name: &CStr) -> Result<unsafe extern "system" fn() -> isize> {
    unsafe { GetProcAddress(library, PCSTR(name.as_ptr().cast())) }.with_context(|| format!("espeak-ng.dll: {}", name.to_string_lossy()))
}

/// Thư viện C không mở được đường dẫn có dấu, nên khi cần thì tạm đứng trong thư mục dữ liệu và dùng đường dẫn tương đối.
fn inside<T>(folder: &Path, action: impl FnOnce(&CStr) -> T) -> Result<T> {
    let path = folder.to_string_lossy();
    if path.is_ascii() {
        return Ok(action(&CString::new(path.as_bytes())?));
    }
    let before = std::env::current_dir();
    std::env::set_current_dir(folder)?;
    let result = action(c".");
    if let Ok(before) = before {
        std::env::set_current_dir(before)?;
    }
    Ok(result)
}

impl Espeak {
    /// `language` là tên của eSpeak, ví dụ `en-us`.
    pub fn open(folder: &Path, language: &str) -> Result<Espeak> {
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let library = load_library(&folder.join("espeak-ng.dll"))?;
        let initialize: Initialize = unsafe { std::mem::transmute(function(library, c"espeak_Initialize")?) };
        // 2: chỉ lấy dữ liệu, không phát ra loa. 0x8000: lỗi thì báo về chứ đừng tắt chương trình.
        let rate = inside(folder, |path| unsafe { initialize(2, 0, path.as_ptr(), 0x8000) })?;
        ensure!(rate > 0, "eSpeak NG: {rate}");
        Ok(Espeak {
            folder: folder.to_owned(),
            language: CString::new(language)?,
            set_voice: unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, SetVoice>(function(library, c"espeak_SetVoiceByName")?) },
            to_phonemes: unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, ToPhonemes>(function(library, c"espeak_TextToPhonemes")?) },
        })
    }

    /// Âm vị thô, các chữ cùng một âm nối bằng `^`.
    pub fn phonemize(&self, text: &str) -> Result<String> {
        let _lock = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        inside(&self.folder, |_| {
            let status = unsafe { (self.set_voice)(self.language.as_ptr()) };
            ensure!(status == 0, "eSpeak NG: {} ({status})", self.language.to_string_lossy());
            let mut output = String::new();
            for (part, is_mark) in split_marks(text) {
                if is_mark {
                    output.push_str(&part);
                } else {
                    output.push_str(&self.clause(&part)?);
                }
            }
            Ok(output)
        })?
    }

    fn clause(&self, text: &str) -> Result<String> {
        let text = CString::new(text.replace('\0', " "))?;
        let mut next = text.as_ptr().cast::<c_void>();
        let mut parts = Vec::new();
        while !next.is_null() {
            // 1: UTF-8. 0x02: ký hiệu IPA; 0x80 và ký tự ở byte thứ hai: nối các chữ của một âm bằng ký tự đó.
            let sounds = unsafe { (self.to_phonemes)(&mut next, 1, 0x02 | 0x80 | (c_int::from(b'^') << 8)) };
            if !sounds.is_null() {
                parts.push(unsafe { CStr::from_ptr(sounds) }.to_string_lossy().trim().to_owned());
            }
        }
        // Từ nước ngoài được đánh dấu như "(en)…(fr)".
        let mut joined = parts.join(" ");
        while let Some(open) = joined.find('(') {
            let Some(close) = joined[open..].find(')') else { break };
            joined.replace_range(open..=open + close, "");
        }
        Ok(joined)
    }
}

/// Tách phần chữ và phần dấu câu (kèm khoảng trắng quanh nó). Dấu nằm giữa các chữ số thuộc về con số.
fn split_marks(text: &str) -> Vec<(String, bool)> {
    let chars: Vec<char> = text.chars().collect();
    let digit = |i: Option<usize>| i.and_then(|i| chars.get(i)).is_some_and(char::is_ascii_digit);
    let mark = |i: usize| MARKS.contains(chars[i]) && !(".,:".contains(chars[i]) && digit(i.checked_sub(1)) && digit(Some(i + 1)));
    let mut parts: Vec<(String, bool)> = Vec::new();
    for (index, c) in chars.iter().enumerate() {
        // Khoảng trắng thuộc về dấu câu nằm cạnh nó.
        let is_mark = if c.is_whitespace() {
            let before = chars[..index].iter().rposition(|c| !c.is_whitespace());
            let after = chars[index..].iter().position(|c| !c.is_whitespace()).map(|i| i + index);
            before.is_none_or(mark) || after.is_none_or(mark)
        } else {
            mark(index)
        };
        match parts.last_mut() {
            Some(last) if last.1 == is_mark => last.0.push(*c),
            _ => parts.push((c.to_string(), is_mark)),
        }
    }
    parts
}

/// eSpeak đọc "$45.50" là "dollar forty-five point five zero"; viết ra lời trước cho đúng cách nói.
pub fn spell_english(text: &str) -> String {
    let mut output = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['$', '£', '€']) {
        let sign = rest[at..].chars().next().unwrap_or_default();
        output.push_str(&rest[..at]);
        rest = &rest[at + sign.len_utf8()..];
        let length = rest.char_indices().take_while(|(i, c)| c.is_ascii_digit() || (matches!(c, ',' | '.') && rest[i + 1..].starts_with(|n: char| n.is_ascii_digit()))).count();
        let (number, after) = rest.split_at(length);
        if number.is_empty() {
            output.push(sign);
            continue;
        }
        let (one, many, cent) = match sign {
            '$' => ("dollar", "dollars", "cents"),
            '£' => ("pound", "pounds", "pence"),
            _ => ("euro", "euros", "cents"),
        };
        let scale = ["thousand", "million", "billion", "trillion"].into_iter().find(|s| after.strip_prefix(' ').is_some_and(|a| a.starts_with(s)));
        rest = after;
        let (whole, fraction) = number.split_once('.').unwrap_or((number, ""));
        if let Some(scale) = scale {
            output.push_str(&format!("{number} {scale} {many}"));
            rest = &after[scale.len() + 1..];
        } else if fraction.len() == 2 {
            output.push_str(&format!("{whole} {}", if whole == "1" { one } else { many }));
            if fraction != "00" {
                output.push_str(&format!(" and {} {cent}", fraction.trim_start_matches('0')));
            }
        } else {
            output.push_str(&format!("{number} {}", if number == "1" { one } else { many }));
        }
    }
    output.push_str(rest);
    output
}

/// Âm vị của eSpeak thành bộ ký hiệu của Kokoro cho tiếng Anh.
pub fn english(sounds: &str, british: bool) -> String {
    const TABLE: &[(&str, &str)] = &[
        ("ʔˌn\u{329}", "ʔn"), ("ʔn\u{329}", "ʔn"), ("a^ɪ", "I"), ("a^ʊ", "W"), ("d^ʒ", "ʤ"), ("e^ɪ", "A"), ("t^ʃ", "ʧ"), ("ɔ^ɪ", "Y"), ("ə^l", "ᵊl"), ("ʲo", "jo"), ("ʲə", "jə"),
        ("e", "A"), ("ʲ", ""), ("ɚ", "əɹ"), ("r", "ɹ"), ("x", "k"), ("ç", "k"), ("ɐ", "ə"), ("ɬ", "l"), ("\u{303}", ""),
    ];
    let mut sounds = replace_all(sounds, TABLE);
    // Phụ âm tự làm thành tiếng: thêm một âm lướt trước nó.
    let mut result = String::new();
    for c in sounds.chars() {
        if c == '\u{329}' {
            if let Some(last) = result.pop() {
                result.push_str(if last.is_whitespace() { "" } else { "ᵊ" });
                result.push(last);
            }
        } else {
            result.push(c);
        }
    }
    sounds = if british {
        replace_all(&result, &[("e^ə", "ɛː"), ("iə", "ɪə"), ("ə^ʊ", "Q")])
    } else {
        replace_all(&result, &[("o^ʊ", "O"), ("ɜːɹ", "ɜɹ"), ("ɜː", "ɜɹ"), ("ɪə", "iə"), ("ː", "")])
    };
    // Kokoro học đại từ "I" (I, I'm, I'll) có dấu nhấn phụ; thiếu dấu ấy thì nó nuốt mất chữ. eSpeak còn dính "I shall" thành một từ.
    let words: Vec<String> = sounds.split(' ').map(|word| {
        let start = word.find(|c| !MARKS.contains(c)).unwrap_or(0);
        let (marks, word) = word.split_at(start);
        match word.strip_prefix('I') {
            Some(rest) if rest.starts_with("ʃˌ") => format!("{marks}ˌI {rest}"),
            Some(rest) if !rest.contains(['ˈ', 'ˌ']) => format!("{marks}ˌI{rest}"),
            _ => format!("{marks}{word}"),
        }
    }).collect();
    sounds = words.join(" ");
    // "1950s" ra "fifty" và "z" rời nhau.
    let words: Vec<&str> = sounds.split(' ').collect();
    sounds = words.iter().enumerate().map(|(i, w)| if i > 0 && w.trim_end_matches(|c| MARKS.contains(c)) != "z" { format!(" {w}") } else { (*w).to_owned() }).collect();
    replace_all(&sounds, &[("o", "ɔ"), ("ɾ", "T"), ("ʔ", "t"), ("^", "")])
}

/// Như trên cho các tiếng Tây Ban Nha, Pháp, Hindi, Ý, Bồ Đào Nha.
pub fn other(sounds: &str) -> String {
    const TABLE: &[(&str, &str)] = &[
        ("a^ɪ", "I"), ("a^ʊ", "W"), ("d^z", "ʣ"), ("d^ʒ", "ʤ"), ("e^ɪ", "A"), ("o^ʊ", "O"), ("ə^ʊ", "Q"), ("s^s", "S"), ("t^s", "ʦ"), ("t^ʃ", "ʧ"), ("ɔ^ɪ", "Y"), ("^", ""), ("-", ""),
        ("«", "“"), ("»", "”"),
    ];
    replace_all(sounds, TABLE)
}

fn replace_all(text: &str, table: &[(&str, &str)]) -> String {
    table.iter().fold(text.to_owned(), |text, (from, to)| if text.contains(from) { text.replace(from, to) } else { text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_kept_apart() {
        let parts = split_marks("Hi, it costs 1,234.50 at 5:30 (now)!");
        let shown: Vec<String> = parts.iter().map(|p| if p.1 { format!("<{}>", p.0) } else { p.0.clone() }).collect();
        assert_eq!(shown, ["Hi", "<, >", "it costs 1,234.50 at 5:30", "< (>", "now", "<)!>"]);
    }

    #[test]
    fn symbols_become_kokoro_symbols() {
        assert_eq!(english("həlˈo^ʊ wˈɜːld, bˈʌʔn\u{329}", false), "həlˈO wˈɜɹld, bˈʌtn");
        assert_eq!(english("lˈɪtə^l fˈa^ɪɚ", true), "lˈɪtᵊl fˈIəɹ");
        assert_eq!(english("a^ɪ θˈɪŋk, \"a^ɪm hˈɪɹ, a^ɪʃˌəl a^ɪdˈiə ˈa^ɪ", false), "ˌI θˈɪŋk, \"ˌIm hˈɪɹ, ˌI ʃˌəl Idˈiə ˈI");
        assert_eq!(english("fˈɪfti z, ɪz", false), "fˈɪftiz, ɪz");
        assert_eq!(spell_english("$45.50, £1 and €3.5 million; $1,200.00 ($)"), "45 dollars and 50 cents, 1 pound and 3.5 million euros; 1,200 dollars ($)");
        assert_eq!(other("ˈa^ɪ-t^ʃe"), "ˈIʧe");
    }
}
