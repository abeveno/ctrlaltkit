//! Gợi ý từ đã có trong văn bản.

use std::collections::HashMap;

use crate::document::{Document, Kind, kind};

/// Các từ bắt đầu bằng phần đang gõ, từ hay dùng đứng trước. Trống khi chưa gõ đủ `least` chữ.
pub fn words(document: &Document, least: usize, most: usize) -> (usize, Vec<String>) {
    let at = document.caret().head;
    let is_word = |c: char| kind(c) == Kind::Word;
    let typed = document.rope().chars_at(at).reversed().take_while(|c| is_word(*c)).count();
    let start = at - typed;
    let prefix = document.slice(start..at).to_lowercase();
    if typed < least.max(1) || document.char_at(at).is_some_and(is_word) || prefix.starts_with(|c: char| c.is_ascii_digit()) {
        return (start, Vec::new());
    }
    // Chỉ đọc quanh con trỏ với file lớn, để gõ không khựng.
    let line = document.line_of(at);
    let range = document.line_start(line.saturating_sub(5000))..document.line_start((line + 5000).min(document.lines()));
    let text = document.slice(range.start..range.end.min(range.start + 2_000_000));
    let mut found: HashMap<&str, usize> = HashMap::new();
    for word in text.split(|c| !is_word(c)) {
        if word.len() > prefix.len() && word.chars().count() > typed && word.to_lowercase().starts_with(&prefix) {
            *found.entry(word).or_default() += 1;
        }
    }
    let mut list: Vec<(&str, usize)> = found.into_iter().collect();
    list.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    (start, list.into_iter().take(most).map(|(word, _)| word.to_owned()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Caret;

    #[test]
    fn words_already_written_come_first() {
        let mut d = Document::from_text("nghiên cứu nghiệm thu nghiệm ng");
        d.set_carets(vec![Caret::at(d.len())]);
        assert_eq!(words(&d, 2, 9), (d.len() - 2, vec!["nghiệm".to_owned(), "nghiên".to_owned()]));
        assert!(words(&d, 3, 9).1.is_empty());
        d.set_carets(vec![Caret::at(1)]);
        assert!(words(&d, 1, 9).1.is_empty());
    }
}
