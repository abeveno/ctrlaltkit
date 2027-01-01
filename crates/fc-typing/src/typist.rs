//! Nhận từng phím, trả lời phải xoá bao nhiêu chữ và gõ thêm gì. Giữ từ đang gõ, gõ tắt, và bảng chọn chữ.

use std::sync::Arc;

use crate::charset::encode;
use crate::compose::Compose;
use crate::config::{Method, Typing};
use crate::convert::{Convert, Key, Panel};
use crate::dictionary::Dictionary;
use crate::sentence::Learned;
use crate::vietnamese::{self, Rules, Style};
use crate::{accents, chinese, hangul, japanese};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reply {
    /// Không cho phím gốc tới ứng dụng.
    pub swallow: bool,
    /// Số lần bấm xoá lùi trước khi gõ `text`.
    pub erase: usize,
    pub text: String,
    /// Gửi lại phím gốc sau khi đã sửa chữ.
    pub again: bool,
    /// Bảng chọn chữ vừa đổi; `Some(None)` là đóng lại.
    pub panel: Option<Option<Panel>>,
    /// Người dùng vừa dạy bộ gõ một lựa chọn mới.
    pub learned: bool,
}

/// Chữ gõ thẳng, chỉ theo dõi để gõ tắt.
#[derive(Default)]
struct Plain(String);

impl Compose for Plain {
    fn push(&mut self, c: char) -> bool {
        let word = c.is_alphanumeric();
        if word {
            self.0.push(c);
        }
        word
    }

    fn text(&self) -> String {
        self.0.clone()
    }

    fn backspace(&mut self) {
        self.0.pop();
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Default)]
pub struct Typist {
    settings: Typing,
    dictionary: Option<Arc<Dictionary>>,
    on: bool,
    word: Option<Box<dyn Compose>>,
    /// Từ đang gõ như ứng dụng đang thấy.
    shown: String,
    /// Từ trước và số dấu cách, dấu câu sau nó: xoá lùi về tới nơi thì sửa tiếp được.
    before: Option<(Box<dyn Compose>, String, usize)>,
    convert: Option<Box<dyn Convert>>,
    panel: Option<Panel>,
}

impl Typist {
    /// Áp dụng thiết lập. Chỉ đổi trạng thái bật tắt thì từ đang gõ còn nguyên.
    pub fn set(&mut self, settings: &Typing, dictionary: Option<Arc<Dictionary>>, learned: Option<Learned>) {
        let method = settings.method();
        let changed = method != self.settings.method() || dictionary.as_ref().map(Arc::as_ptr) != self.dictionary.as_ref().map(Arc::as_ptr);
        let rules = |s: &Typing| (s.spelling, s.modern, s.foreign, s.charset);
        if rules(settings) != rules(&self.settings) {
            self.forget();
        }
        self.settings = settings.clone();
        self.dictionary = dictionary;
        if changed || learned.is_some() {
            self.forget();
            self.convert = match (method, &self.dictionary) {
                (Some(Method::Romaji), Some(d)) => Some(Box::new(japanese::Japanese::new(Arc::clone(d)))),
                (Some(Method::Pinyin), Some(d)) => Some(Box::new(chinese::Pinyin::new(Arc::clone(d)))),
                (Some(Method::Zhuyin), Some(d)) => Some(Box::new(chinese::Zhuyin::new(Arc::clone(d)))),
                _ => None,
            };
            if let (Some(convert), Some(learned)) = (&mut self.convert, learned) {
                convert.learn(learned);
            }
        }
    }

    pub fn settings(&self) -> &Typing {
        &self.settings
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Bật hoặc tắt. Trả về `true` nếu có bảng phải đóng.
    pub fn turn(&mut self, on: bool) -> bool {
        self.on = on;
        self.forget()
    }

    pub fn learned(&self) -> Option<&Learned> {
        self.convert.as_ref().map(|c| c.learned())
    }

    /// Quên từ đang gõ: con trỏ đã đi chỗ khác. Trả về `true` nếu có bảng phải đóng.
    pub fn forget(&mut self) -> bool {
        self.leave_word();
        if let Some(convert) = &mut self.convert {
            convert.clear();
        }
        self.panel.take().is_some()
    }

    /// Như `forget`, nhưng phần trong bảng chọn chữ thì giữ: nó chưa nằm trong ứng dụng nên không lạc chỗ được.
    pub fn leave_word(&mut self) {
        self.word = None;
        self.shown.clear();
        self.before = None;
    }

    fn fresh(&self) -> Option<Box<dyn Compose>> {
        let rules = |style| Rules { style, spelling: self.settings.spelling, modern: self.settings.modern, foreign: self.settings.foreign };
        let method = self.settings.method().filter(|_| self.on);
        Some(match method {
            Some(Method::Telex) => Box::new(vietnamese::Word::new(rules(Style::Telex))),
            Some(Method::SimpleTelex) => Box::new(vietnamese::Word::new(rules(Style::SimpleTelex))),
            Some(Method::Vni) => Box::new(vietnamese::Word::new(rules(Style::Vni))),
            Some(Method::Viqr) => Box::new(vietnamese::Word::new(rules(Style::Viqr))),
            Some(Method::Hangul) => Box::new(hangul::Word::default()),
            Some(Method::Accents) => Box::new(accents::Word::default()),
            _ if !self.settings.macros.is_empty() && (self.on || self.settings.macros_when_off) => Box::new(Plain::default()),
            _ => return None,
        })
    }

    fn written(&self, text: &str) -> String {
        // Bảng mã cũ chỉ có nghĩa với tiếng Việt.
        if self.on && self.settings.method().is_some_and(Method::is_vietnamese) { encode(text, self.settings.charset) } else { text.to_owned() }
    }

    /// Đổi chữ ứng dụng đang thấy thành `text`.
    fn replace(&mut self, text: String) -> Reply {
        let same: usize = self.shown.chars().zip(text.chars()).take_while(|(a, b)| a == b).count();
        let reply = Reply { swallow: true, erase: self.shown.chars().count() - same, text: text.chars().skip(same).collect(), ..Reply::default() };
        self.shown = text;
        reply
    }

    fn expansion(&self, word: &str) -> Option<String> {
        let lower = word.to_lowercase();
        let found = &self.settings.macros.iter().find(|m| !m.to.is_empty() && m.from.to_lowercase() == lower)?;
        let (first, count) = (word.chars().next()?, word.chars().count());
        // Gõ hoa chữ đầu thì kết quả cũng hoa chữ đầu, gõ hoa hết thì hoa hết; trừ khi chính chữ gõ tắt được đặt như vậy.
        Some(if word == found.from || !first.is_uppercase() {
            found.to.clone()
        } else if count > 1 && !word.chars().any(char::is_lowercase) {
            found.to.to_uppercase()
        } else {
            found.to.chars().take(1).flat_map(char::to_uppercase).chain(found.to.chars().skip(1)).collect()
        })
    }

    /// Từ vừa kết thúc bằng một phím khác.
    fn finish(&mut self) -> Reply {
        let Some(word) = self.word.take().filter(|w| !w.is_empty()) else { return Reply::default() };
        let text = word.text();
        let better = self.expansion(&text).or_else(|| word.corrected());
        if let Some(better) = better.map(|b| self.written(&b)).filter(|b| *b != self.shown) {
            let reply = self.replace(better);
            self.shown.clear();
            self.before = None;
            return Reply { again: true, ..reply };
        }
        self.before = Some((word, std::mem::take(&mut self.shown), 0));
        Reply::default()
    }

    fn type_char(&mut self, c: char) -> Reply {
        let mut word = match self.word.take().or_else(|| self.fresh()) {
            Some(word) => word,
            None => return Reply::default(),
        };
        let started = !word.is_empty();
        let accepted = word.push(c);
        self.word = Some(word);
        if !accepted {
            let reply = self.finish();
            if !started || reply.again {
                self.word = None;
            }
            if let Some((_, _, gap)) = &mut self.before {
                *gap += 1;
            }
            return reply;
        }
        if !started {
            self.before = None;
        }
        let text = self.written(&self.word.as_ref().map(|w| w.text()).unwrap_or_default());
        if text.strip_prefix(self.shown.as_str()).is_some_and(|added| added.chars().eq([c])) {
            // Chỉ thêm đúng chữ vừa bấm: để phím thật đi thẳng.
            self.shown = text;
            return Reply::default();
        }
        self.replace(text)
    }

    fn backspace(&mut self) -> Reply {
        if let Some(mut word) = self.word.take().filter(|w| !w.is_empty()) {
            word.backspace();
            let text = self.written(&word.text());
            self.word = (!word.is_empty()).then_some(word);
            let usual: String = self.shown.chars().take(self.shown.chars().count().saturating_sub(1)).collect();
            if text == usual {
                self.shown = text;
                return Reply::default();
            }
            return self.replace(text);
        }
        if let Some((word, shown, gap)) = self.before.take() {
            if gap > 1 {
                self.before = Some((word, shown, gap - 1));
            } else {
                self.word = Some(word);
                self.shown = shown;
            }
        }
        Reply::default()
    }

    pub fn key(&mut self, key: Key, shift: bool) -> Reply {
        if let Some(convert) = self.convert.as_mut().filter(|_| self.on) {
            let changes = convert.learned().changes;
            let step = convert.key(key, shift);
            let panel = convert.panel();
            let learned = convert.learned().changes != changes;
            let panel = (panel != self.panel).then(|| {
                self.panel = panel.clone();
                panel
            });
            return Reply { swallow: step.taken, text: step.commit, panel, learned, ..Reply::default() };
        }
        match key {
            Key::Char(c) => self.type_char(c),
            Key::Backspace => self.backspace(),
            Key::Enter | Key::Tab => {
                let reply = self.finish();
                self.leave_word();
                reply
            }
            _ => {
                self.leave_word();
                Reply::default()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Charset, Macro};

    fn typist(change: impl FnOnce(&mut Typing)) -> Typist {
        let mut settings = Typing { enabled: true, method: Some(Method::Telex), ..Typing::default() };
        change(&mut settings);
        let mut typist = Typist::default();
        typist.set(&settings, None, None);
        typist.turn(true);
        typist
    }

    /// Chữ mà một ứng dụng nhận được; "<" là xoá lùi.
    fn screen(typist: &mut Typist, keys: &str) -> String {
        typist.forget();
        let mut text = Vec::new();
        for c in keys.chars() {
            let key = match c {
                '<' => Key::Backspace,
                '\n' => Key::Enter,
                c => Key::Char(c),
            };
            let reply = typist.key(key, false);
            text.truncate(text.len() - reply.erase);
            text.extend(reply.text.chars());
            if !reply.swallow || reply.again {
                if c == '<' {
                    text.pop();
                } else {
                    text.push(c);
                }
            }
        }
        text.into_iter().collect()
    }

    #[test]
    fn a_whole_sentence() {
        let mut typist = typist(|_| {});
        assert_eq!(screen(&mut typist, "Tooi dduwowcj nghir. Window owr nhaf, user data\n"), "Tôi được nghỉ. Window ở nhà, user data\n");
        // Xoá dấu cách rồi sửa tiếp từ trước.
        assert_eq!(screen(&mut typist, "viet  <<ej nam<<<<<<<<"), "");
        assert_eq!(screen(&mut typist, "viet <ej"), "việt");
        assert_eq!(screen(&mut typist, "viet <<<<<<<as"), "á");
        assert_eq!(screen(&mut typist, "toans<<i "), "tói ");
    }

    #[test]
    fn old_encodings() {
        for (charset, expected) in [(Charset::Tcvn3, "TiÕng ViÖt"), (Charset::VniWindows, "Tieáng Vieät"), (Charset::Combining, "Tiê\u{301}ng Viê\u{323}t")] {
            let mut typist = typist(|s| s.charset = charset);
            assert_eq!(screen(&mut typist, "Tieengs Vieetj"), expected);
        }
    }

    #[test]
    fn shortcuts_expand() {
        let macros = |s: &mut Typing| s.macros = [("vn", "Việt Nam"), ("ko", "không"), ("tphcm", "TP.HCM")].map(|(from, to)| Macro { from: from.into(), to: to.into() }).to_vec();
        let mut typist = typist(macros);
        assert_eq!(screen(&mut typist, "vn ko, Ko KO. TPHCM\n"), "Việt Nam không, Không KHÔNG. TP.HCM\n");
        typist.turn(false);
        assert_eq!(screen(&mut typist, "as vn "), "as Việt Nam ");
    }

    #[test]
    fn switched_off_means_untouched() {
        let mut typist = typist(|_| {});
        typist.turn(false);
        for c in "tieengs vieetj<< ".chars() {
            assert_eq!(typist.key(if c == '<' { Key::Backspace } else { Key::Char(c) }, false), Reply::default());
        }
    }

    #[test]
    fn korean_and_portuguese() {
        let mut korean = typist(|s| s.method = Some(Method::Hangul));
        assert_eq!(screen(&mut korean, "dkssudgktpdy. gksrnr<"), "안녕하세요. 한구");
        let mut portuguese = typist(|s| s.method = Some(Method::Accents));
        assert_eq!(screen(&mut portuguese, "voc^e n~ao, cora'c~ao"), "você não, coração");
    }

    #[test]
    fn the_panel_opens_and_closes() {
        let dictionary = Arc::new(crate::dictionary::built(&[("ni", "你", 100)]));
        let mut typist = typist(|s| s.method = Some(Method::Pinyin));
        let settings = typist.settings().clone();
        typist.set(&settings, Some(dictionary), None);
        assert!(typist.key(Key::Char('n'), false).panel.unwrap().is_some());
        typist.key(Key::Char('i'), false);
        let reply = typist.key(Key::Char(' '), false);
        assert_eq!((reply.text.as_str(), reply.panel, reply.swallow), ("你", Some(None), true));
        typist.key(Key::Char('n'), false);
        assert!(typist.turn(false) && !typist.turn(true));
    }
}
