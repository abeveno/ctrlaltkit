//! Chia văn bản thành câu, rồi gom câu thành những phần vừa sức mô hình.
//!
//! Theo cách làm của VieNeu-TTS: câu được tách trên chữ gốc để còn thấy dấu ngoặc, độ dài tính trên chữ đã đổi.

use super::Gap;

const OPEN: &str = "([{“‘«‹「『";
const CLOSE: &str = ")]}”’»›」』";
const END: &str = ".!?…。！？।";
/// Chữ viết tắt có dấu chấm mà không hết câu.
const SHORT: &[&str] = &["mr", "mrs", "ms", "dr", "prof", "st", "jr", "sr", "vs", "etc", "e.g", "i.e", "no", "fig", "vol", "tp", "ts", "ths", "gs", "pgs", "bs", "ks", "q", "p", "tx", "đ/c", "tr", "nxb", "sra", "dra", "mme"];

/// Tách câu, không cắt bên trong ngoặc hay lời trích. Ngoặc lệch thì tách lại mà bỏ qua ngoặc.
pub fn sentences(text: &str) -> Vec<String> {
    scan(text, true).unwrap_or_else(|| scan(text, false).unwrap_or_default())
}

fn scan(text: &str, quotes: bool) -> Option<Vec<String>> {
    let chars: Vec<char> = text.chars().collect();
    let mut sentences = Vec::new();
    let (mut start, mut at, mut depth, mut quoted) = (0, 0, 0usize, false);
    while at < chars.len() {
        let c = chars[at];
        if quotes && c == '"' {
            quoted = !quoted;
        } else if quotes && OPEN.contains(c) {
            depth += 1;
        } else if quotes && CLOSE.contains(c) {
            // ’ thường là dấu lược chứ không phải dấu đóng.
            depth = depth.saturating_sub(1);
        } else if END.contains(c) && depth == 0 && !quoted {
            let mut end = at + 1;
            while end < chars.len() && END.contains(chars[end]) {
                end += 1;
            }
            while end < chars.len() && (CLOSE.contains(chars[end]) || chars[end] == '"' || chars[end] == '\'') {
                end += 1;
            }
            // Chỉ hết câu khi sau đó là khoảng trắng, để không cắt "3.5 triệu". Chữ Hán, Nhật không có khoảng trắng giữa câu.
            let wide = "。！？।".contains(c);
            if wide || end >= chars.len() || (chars[end].is_whitespace() && !(c == '.' && end == at + 1 && is_short(&chars[start..at]))) {
                sentences.push(chars[start..end].iter().collect::<String>());
                start = end;
            }
            at = end;
            continue;
        }
        at += 1;
    }
    if start < chars.len() {
        sentences.push(chars[start..].iter().collect());
    }
    let sentences = sentences.iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
    (!quotes || (depth == 0 && !quoted)).then_some(sentences)
}

fn is_short(before: &[char]) -> bool {
    let word: String = before.rsplit(|c| c.is_whitespace() || OPEN.contains(*c) || *c == '"').next().unwrap_or_default().iter().collect();
    // Chữ cái viết hoa đứng một mình: tên viết tắt như "J. K. Rowling".
    let initial = word.chars().count() == 1 && word.chars().all(char::is_uppercase);
    let title = word.chars().next().is_some_and(char::is_uppercase) || word.contains('.');
    initial || (title && SHORT.contains(&word.to_lowercase().as_str()))
}

/// Bỏ dấu chấm sau chữ viết tắt để bộ đọc không nghỉ ở đó: "Dr. Smith", "TP. Huế".
pub fn without_dots(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let stays = |i: usize| chars[i] != '.' || chars.get(i + 1).is_none_or(|c| *c != ' ') || !is_short(&chars[..i]);
    chars.iter().enumerate().filter(|(i, _)| stays(*i)).map(|(_, c)| c).collect()
}

/// Phần dư ngắn hơn chừng này thì gộp luôn dù vượt trần, để không có mảnh vụn một từ.
fn slack(limit: usize) -> usize {
    (limit / 8).min(15)
}

fn count(text: &str) -> usize {
    text.chars().count()
}

fn fits(current: usize, add: usize, limit: usize) -> bool {
    let total = if current > 0 { current + 1 + add } else { add };
    total <= limit || (add <= slack(limit) && total <= limit + slack(limit))
}

/// Gom các câu thành những phần dài chừng `limit` ký tự. Câu quá dài thì cắt ở dấu phẩy, sau cùng mới cắt giữa các từ.
pub fn pack(sentences: &[String], limit: usize) -> Vec<String> {
    let mut packer = Packer { limit, done: Vec::new(), open: String::new() };
    for sentence in sentences.iter().map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if count(sentence) <= limit {
            packer.add(sentence);
        } else {
            // Câu dài đứng riêng, không nối vào phần trước.
            packer.close();
            for part in clauses(sentence) {
                packer.add(part);
            }
        }
    }
    packer.close();
    packer.done
}

struct Packer {
    limit: usize,
    done: Vec<String>,
    open: String,
}

impl Packer {
    fn close(&mut self) {
        if !self.open.is_empty() {
            self.done.push(std::mem::take(&mut self.open));
        }
    }

    fn add(&mut self, part: &str) {
        if !fits(count(&self.open), count(part), self.limit) {
            self.close();
        }
        if !self.open.is_empty() {
            self.open.push(' ');
        }
        self.open.push_str(part);
        if count(&self.open) > self.limit + slack(self.limit) {
            let mut pieces = split_words(&self.open, self.limit);
            self.open = pieces.pop().unwrap_or_default();
            self.done.append(&mut pieces);
        }
    }
}

/// Cắt sau dấu ngắt trong câu.
fn clauses(sentence: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut chars = sentence.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let end = at + c.len_utf8();
        let next_is_space = chars.peek().is_some_and(|(_, n)| n.is_whitespace());
        if "，、；：".contains(c) || (",;:-–—".contains(c) && next_is_space) {
            parts.push(sentence[start..end].trim());
            start = end;
        }
    }
    parts.push(sentence[start..].trim());
    parts.retain(|p| !p.is_empty());
    parts
}

/// Từ nối tiếng Việt: cắt trước những từ này nghe tự nhiên nhất.
const JOINING: &[&str] = &["và", "nhưng", "hoặc", "song", "rồi", "nên", "vì", "nếu", "khi", "để", "do", "bởi", "and", "but", "or", "so", "because", "that", "which", "when", "while"];
/// Hai từ đi liền nhau, không cắt vào giữa.
const PAIRS: &[(&str, &str)] = &[
    ("sau", "khi"), ("trước", "khi"), ("trong", "khi"), ("mỗi", "khi"), ("đến", "khi"), ("tới", "khi"), ("cho", "nên"), ("cho", "đến"), ("bởi", "vì"),
    ("nếu", "như"), ("tuy", "nhiên"), ("thế", "nhưng"), ("vì", "vậy"), ("vì", "thế"), ("do", "đó"), ("sau", "đó"),
];
/// Cắt giữa hai từ này là cắt ngang một con số.
const NUMBERS: &[&str] = &[
    "không", "một", "mốt", "hai", "ba", "bốn", "tư", "năm", "lăm", "sáu", "bảy", "tám", "chín", "mười", "mươi", "trăm", "nghìn", "ngàn", "triệu", "tỷ", "tỉ", "linh", "lẻ", "phẩy", "chấm",
];

/// Các từ; cụm `<en>…</en>` do bộ đọc chữ chèn vào được giữ nguyên.
fn words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    let mut inside = false;
    for word in text.split_whitespace() {
        if inside {
            let last = words.last_mut().expect("đang ở trong một cụm");
            last.push(' ');
            last.push_str(word);
        } else {
            words.push(word.to_owned());
        }
        inside = match (word.rfind("<en>"), word.rfind("</en>")) {
            (Some(open), close) => close.is_none_or(|c| c < open),
            (None, Some(_)) => false,
            (None, None) => inside,
        };
    }
    words
}

/// Cắt một mảnh dài thành các phần gần bằng nhau.
fn split_words(text: &str, limit: usize) -> Vec<String> {
    let words = words(text);
    let key = |i: usize| words.get(i).map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).unwrap_or_default();
    let length = |from: usize, to: usize| words[from..to].iter().map(|w| count(w)).sum::<usize>() + (to - from).saturating_sub(1);
    let mut pieces = Vec::new();
    let mut start = 0;
    while start < words.len() {
        let rest = length(start, words.len());
        if rest <= limit + slack(limit) {
            pieces.push(words[start..].join(" "));
            break;
        }
        let target = rest / rest.div_ceil(limit);
        let (mut natural, mut plain) = (None, None);
        let mut end = start + 1;
        for cut in start + 1..words.len() {
            let left = length(start, cut);
            if left > limit {
                break;
            }
            end = cut;
            let (before, here, after) = (key(cut - 1), key(cut), key(cut + 1));
            let distance = left.abs_diff(target);
            let split_pair = PAIRS.contains(&(before.as_str(), here.as_str()));
            let joins = JOINING.contains(&here.as_str()) || PAIRS.contains(&(here.as_str(), after.as_str()));
            if joins && !split_pair && left >= limit / 3 && natural.is_none_or(|(d, _)| distance < d) {
                natural = Some((distance, cut));
            }
            let number = |w: &str| NUMBERS.contains(&w) || (!w.is_empty() && w.chars().all(|c| c.is_ascii_digit()));
            if !(split_pair || number(&before) && number(&here)) && plain.is_none_or(|(d, _)| distance < d) {
                plain = Some((distance, cut));
            }
        }
        let end = natural.or(plain).map_or(end, |(_, cut)| cut);
        let piece = words[start..end].join(" ");
        // Chữ Hán, Nhật không có khoảng trắng: một "từ" có thể dài hơn cả giới hạn.
        if count(&piece) > limit {
            let chars: Vec<char> = piece.chars().collect();
            pieces.extend(chars.chunks(limit).map(|c| c.iter().collect::<String>()));
        } else {
            pieces.push(piece);
        }
        start = end;
    }
    pieces
}

/// Loại khoảng nghỉ sau một phần, theo dấu cuối của nó.
pub fn gap_after(chunk: &str) -> Gap {
    let last = chunk.trim_end().trim_end_matches(|c| CLOSE.contains(c) || c == '"').chars().next_back();
    if last.is_some_and(|c| END.contains(c)) { Gap::Sentence } else { Gap::Clause }
}

/// Gộp phần ngắn hơn `shortest` ký tự vào phần bên cạnh: mô hình hay bịa thêm lời khi chỉ có một, hai từ.
pub fn merge_short(chunks: &mut Vec<String>, shortest: usize) {
    while chunks.len() > 1 {
        let Some(index) = (0..chunks.len()).filter(|i| count(&chunks[*i]) < shortest).min_by_key(|i| count(&chunks[*i])) else { break };
        let right = chunks.get(index + 1).map(|c| count(c));
        let left = index.checked_sub(1).map(|i| count(&chunks[i]));
        let first = if right.is_some_and(|r| left.is_none_or(|l| r <= l)) { index } else { index - 1 };
        let next = chunks.remove(first + 1);
        chunks[first].push(' ');
        chunks[first].push_str(&next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_keep_quotes_and_numbers() {
        let text = "Có phải kiểu như: \"Rồi sao nữa? Mình phải làm gì?\", đúng không anh? Giá 3.5 triệu. Ông J. K. Rowling gặp Dr. Smith lúc 8.30 sáng. Thế à?! Ừ…";
        assert_eq!(
            sentences(text),
            ["Có phải kiểu như: \"Rồi sao nữa? Mình phải làm gì?\", đúng không anh?", "Giá 3.5 triệu.", "Ông J. K. Rowling gặp Dr. Smith lúc 8.30 sáng.", "Thế à?!", "Ừ…"]
        );
        // Dấu ngoặc lệch không được nuốt cả phần còn lại.
        assert_eq!(sentences("Anh nói: \"Đi thôi. Rồi anh đi. Hết.").len(), 3);
        assert_eq!(sentences("今天天气很好。我们去公园吧！好吗？"), ["今天天气很好。", "我们去公园吧！", "好吗？"]);
        assert!(sentences("  ").is_empty());
        assert_eq!(without_dots("Ông J. K. Rowling ở TP. Huế. Hết."), "Ông J K Rowling ở TP Huế. Hết.");
    }

    #[test]
    fn chunks_fit_and_lose_nothing() {
        let long = "một hai ba bốn năm sáu bảy tám chín mười ".repeat(12) + "và rồi hết, sau khi đọc xong.";
        let text = format!("Câu ngắn. {long} Câu cuối cùng ở đây! 今天天气很好我们去公园吧");
        for limit in [40, 80, 140, 256] {
            let chunks = pack(&sentences(&text), limit);
            assert!(chunks.iter().all(|c| count(c) <= limit + slack(limit)), "{limit}: {chunks:?}");
            let letters = |t: &str| t.chars().filter(|c| c.is_alphanumeric()).collect::<String>();
            assert_eq!(letters(&chunks.concat()), letters(&text));
        }
        let wide = "今天天气很好".repeat(30);
        assert!(pack(&[wide], 50).iter().all(|c| count(c) <= 50));
        let mut short = vec!["Vâng.".to_owned(), "Câu này dài hơn hai mươi ký tự.".to_owned(), "Ừ.".to_owned()];
        merge_short(&mut short, 20);
        assert_eq!(short, ["Vâng. Câu này dài hơn hai mươi ký tự. Ừ."]);
        assert_eq!(words("giá <en>u s d</en>, xong"), ["giá", "<en>u s d</en>,", "xong"]);
        assert_eq!((gap_after("Xong.”"), gap_after("rồi,")), (Gap::Sentence, Gap::Clause));
    }
}
