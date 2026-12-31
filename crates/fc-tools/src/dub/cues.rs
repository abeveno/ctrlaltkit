//! Chia một câu đã dịch thành các phụ đề ngắn, giờ chia theo độ dài chữ.

use crate::listen::{self, Line, is_unspaced, width};

/// Các đơn vị không được cắt đôi, kèm việc có dấu cách đứng trước hay không.
fn units(text: &str) -> Vec<(String, bool)> {
    let mut units: Vec<(String, bool)> = Vec::new();
    for word in text.split_whitespace() {
        let mut spaced = true;
        let mut open = false;
        for c in word.chars() {
            let wide = is_unspaced(c);
            // Dấu câu của tiếng Trung, tiếng Nhật đi liền với chữ trước nó.
            let mark = "，。、！？；：）」』…ー".contains(c);
            match units.last_mut().filter(|_| open && (!wide || mark) || !spaced && mark) {
                Some(last) => last.0.push(c),
                None => units.push((c.to_string(), spaced)),
            }
            open = !wide;
            spaced = false;
        }
    }
    units
}

fn joined(units: &[(String, bool)]) -> String {
    let mut text = String::new();
    for (unit, spaced) in units {
        if *spaced && !text.is_empty() {
            text.push(' ');
        }
        text.push_str(unit);
    }
    text
}

/// Chia thành đúng `count` phần gần bằng nhau, ưu tiên cắt sau dấu câu. Ít chữ quá thì các phần cuối để trống.
fn cut(text: &str, count: usize) -> Vec<String> {
    let units = units(text);
    let total = width(text) as f64;
    let mut parts = Vec::with_capacity(count);
    let mut from = 0;
    for part in 1..count {
        let target = total * part as f64 / count as f64;
        let mut best = (f64::MAX, from);
        let mut place: f64 = units[..from].iter().map(|(u, s)| (width(u) + usize::from(*s)) as f64).sum();
        for (index, (unit, spaced)) in units.iter().enumerate().skip(from) {
            place += (width(unit) + usize::from(*spaced)) as f64;
            let gain = if unit.ends_with(['，', '。', '、', '！', '？', '；', '：', ',', ';', ':', '.', '!', '?', '…']) { total / count as f64 * 0.2 } else { 0.0 };
            let cost = (place - target).abs() - gain;
            if cost < best.0 {
                best = (cost, index + 1);
            }
        }
        parts.push(joined(&units[from..best.1]));
        from = best.1;
    }
    parts.push(joined(&units[from..]));
    parts
}

/// Phụ đề của một câu, mỗi dòng rộng chừng `longest` chữ (0 là để cả câu). `original` hiện ở dòng trên khi làm phụ đề song ngữ.
pub fn cues(text: &str, original: Option<&str>, (start, end): (f64, f64), longest: usize) -> Vec<Line> {
    let texts: Vec<&str> = original.into_iter().chain([text]).filter(|t| !t.trim().is_empty()).collect();
    let Some(main) = texts.last() else { return Vec::new() };
    let widest = |count: usize| texts.iter().flat_map(|t| cut(t, count)).map(|p| width(&p)).max().unwrap_or(0);
    let most = texts.iter().map(|t| units(t).len()).min().unwrap_or(1);
    let count = if longest == 0 { 1 } else { (1..=most.max(1)).find(|n| widest(*n) <= longest).unwrap_or(most.max(1)) };
    let pieces: Vec<Vec<String>> = texts.iter().map(|t| cut(t, count)).collect();
    let total: usize = pieces.last().map_or(1, |p| p.iter().map(|t| width(t)).sum::<usize>().max(1));
    let mut at = start;
    (0..count)
        .map(|index| {
            let share = pieces.last().map_or(0, |p| width(&p[index])) as f64 / total as f64;
            let next = if index + 1 == count { end } else { at + (end - start) * share };
            let line = Line { start: at, end: next, text: pieces.iter().map(|p| p[index].as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n"), paragraph: false };
            at = next;
            line
        })
        .filter(|l| !l.text.is_empty() && !main.is_empty())
        .collect()
}

/// Chữ còn ở lại một chút cho kịp đọc, nhưng không đè lên câu sau.
pub fn linger(lines: &mut [Line]) {
    for index in 0..lines.len() {
        let next = lines.get(index + 1).map_or(f64::MAX, |l| l.start);
        let line = &mut lines[index];
        line.end = (line.end + 0.6).min(next).max(line.start + 0.1);
    }
}

pub fn write(path: &std::path::Path, lines: &[Line], format: &str) -> anyhow::Result<()> {
    let (text, extension) = listen::subtitle(lines, format);
    listen::write_text(path, &text, extension)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences_become_short_cues() {
        let text = "Nghe này, Celia, chúng ta phải theo đuổi đam mê của mình, còn anh chỉ muốn thật tuyệt vời trong không gian.";
        let found = cues(text, None, (10.0, 16.0), 45);
        assert!(found.iter().all(|l| width(&l.text) <= 45) && found.len() == 3, "{found:?}");
        assert_eq!(found.iter().map(|l| l.text.as_str()).collect::<Vec<_>>().join(" "), text);
        assert!(found[0].start == 10.0 && found[2].end == 16.0 && found.windows(2).all(|w| w[0].end == w[1].start && w[0].end > w[0].start));
        assert_eq!(cues(text, None, (0.0, 1.0), 0).len(), 1);
        assert!(cues("  ", None, (0.0, 1.0), 40).is_empty());
        assert_eq!(cues("Donaudampfschifffahrt", None, (0.0, 1.0), 5).len(), 1);

        let chinese = cues("今天天气很好，我们一起去公园散步吧。", None, (0.0, 4.0), 22);
        assert_eq!(chinese.iter().map(|l| l.text.as_str()).collect::<Vec<_>>(), ["今天天气很好，", "我们一起去公园散步吧。"]);
        assert_eq!(joined(&units("Hello 你好。world, ok")), "Hello 你好。world, ok");
    }

    #[test]
    fn two_languages_stay_together() {
        let found = cues("Anh có robot của anh, còn em thì chỉ muốn thật ngầu ngoài vũ trụ.", Some("You have your robotics and I just want to be awesome in space."), (0.0, 4.0), 40);
        assert!(found.len() == 2 && found.iter().all(|l| l.text.lines().count() == 2), "{found:?}");
        let mut lines = vec![Line { start: 0.0, end: 1.0, text: "a".into(), paragraph: false }, Line { start: 1.2, end: 2.0, text: "b".into(), paragraph: false }];
        linger(&mut lines);
        assert_eq!((lines[0].end, lines[1].end), (1.2, 2.6));
    }
}
