//! Chữ La-tinh thành kana.

/// Hàng phụ âm và năm chữ a, i, u, e, o; "." là không có phụ âm, hoặc không có chữ đó.
const ROWS: &str = "\
. あ い う え お
k か き く け こ
g が ぎ ぐ げ ご
s さ し す せ そ
z ざ じ ず ぜ ぞ
t た ち つ て と
d だ ぢ づ で ど
n な に ぬ ね の
h は ひ ふ へ ほ
b ば び ぶ べ ぼ
p ぱ ぴ ぷ ぺ ぽ
m ま み む め も
y や . ゆ いぇ よ
r ら り る れ ろ
w わ うぃ う うぇ を
v ゔぁ ゔぃ ゔ ゔぇ ゔぉ
f ふぁ ふぃ ふ ふぇ ふぉ
j じゃ じ じゅ じぇ じょ
c か し く せ こ
q くぁ くぃ く くぇ くぉ
ky きゃ きぃ きゅ きぇ きょ
gy ぎゃ ぎぃ ぎゅ ぎぇ ぎょ
sy しゃ しぃ しゅ しぇ しょ
sh しゃ し しゅ しぇ しょ
zy じゃ じぃ じゅ じぇ じょ
jy じゃ じぃ じゅ じぇ じょ
ty ちゃ ちぃ ちゅ ちぇ ちょ
ch ちゃ ち ちゅ ちぇ ちょ
cy ちゃ ちぃ ちゅ ちぇ ちょ
dy ぢゃ ぢぃ ぢゅ ぢぇ ぢょ
ny にゃ にぃ にゅ にぇ にょ
hy ひゃ ひぃ ひゅ ひぇ ひょ
by びゃ びぃ びゅ びぇ びょ
py ぴゃ ぴぃ ぴゅ ぴぇ ぴょ
my みゃ みぃ みゅ みぇ みょ
ry りゃ りぃ りゅ りぇ りょ
ts つぁ つぃ つ つぇ つぉ
th てゃ てぃ てゅ てぇ てょ
dh でゃ でぃ でゅ でぇ でょ
tw とぁ とぃ とぅ とぇ とぉ
dw どぁ どぃ どぅ どぇ どぉ
x ぁ ぃ ぅ ぇ ぉ
l ぁ ぃ ぅ ぇ ぉ
xy ゃ ぃ ゅ ぇ ょ
ly ゃ ぃ ゅ ぇ ょ
xts . . っ . .
lts . . っ . .
xt . . っ . .
lt . . っ . .
xw ゎ . . . .
xk ヵ . . ヶ .";

const MARKS: [(char, char); 12] = [('-', 'ー'), (',', '、'), ('.', '。'), ('[', '「'), (']', '」'), ('/', '・'), ('~', '〜'), ('!', '！'), ('?', '？'), ('(', '（'), (')', '）'), (':', '：')];

/// Dấu câu kiểu Nhật của một phím.
pub fn mark(key: char) -> Option<char> {
    MARKS.iter().find(|(k, _)| *k == key).map(|(_, m)| *m)
}

fn whole(roman: &str) -> Option<&'static str> {
    let vowel = "aiueo".find(roman.chars().last()?)?;
    let consonants = Some(&roman[..roman.len() - 1]).filter(|c| !c.is_empty()).unwrap_or(".");
    ROWS.lines().find_map(|line| {
        let mut parts = line.split(' ');
        (parts.next() == Some(consonants)).then(|| parts.nth(vowel)).flatten().filter(|k| *k != ".")
    })
}

fn may_grow(roman: &str) -> bool {
    !roman.is_empty() && ROWS.lines().any(|line| line.split(' ').next().is_some_and(|c| c.starts_with(roman)))
}

/// Thêm một phím vào `pending`; trả về kana vừa hoàn thành.
pub fn push(pending: &mut String, key: char) -> String {
    let mut done = String::new();
    pending.push(key);
    loop {
        if let Some(kana) = whole(pending) {
            done += kana;
            pending.clear();
        } else if pending == "nn" || pending == "n'" {
            done.push('ん');
            pending.clear();
        } else if !pending.is_empty() && !may_grow(pending) {
            let first = pending.remove(0);
            match pending.chars().next() {
                // Phụ âm gấp đôi là っ.
                Some(next) if next == first && first.is_ascii_alphabetic() => done.push('っ'),
                Some('c') if first == 't' => done.push('っ'),
                Some(_) if first == 'n' => done.push('ん'),
                _ => done.push(first),
            }
            continue;
        }
        return done;
    }
}

/// Phần còn dở khi kết thúc: "n" một mình là ん.
pub fn finish(pending: &mut String) -> String {
    let rest = std::mem::take(pending);
    if rest == "n" { "ん".into() } else { rest }
}

pub fn katakana(text: &str) -> String {
    text.chars().map(|c| if ('ぁ'..='ゖ').contains(&c) { char::from_u32(c as u32 + 0x60).unwrap_or(c) } else { c }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kana(roman: &str) -> String {
        let (mut pending, mut done) = (String::new(), String::new());
        roman.chars().for_each(|c| done += &push(&mut pending, c));
        done + &finish(&mut pending)
    }

    #[test]
    fn words() {
        for (roman, expected) in [
            ("konnnichiha", "こんにちは"), ("arigatougozaimasu", "ありがとうございます"), ("nippon", "にっぽん"), ("toukyou", "とうきょう"), ("kippu", "きっぷ"), ("matcha", "まっちゃ"), ("shinbun", "しんぶん"),
            ("hon", "ほん"), ("kin'en", "きんえん"), ("tsukue", "つくえ"), ("fairu", "ふぁいる"), ("pa-thi-", "ぱ-てぃ-"), ("xtu", "っ"), ("ltsu", "っ"), ("jisho", "じしょ"), ("zyuusho", "じゅうしょ"), ("vaiorin", "ゔぁいおりん"),
            ("sannin", "さんいん"), ("sannnin", "さんにん"), ("kanpai", "かんぱい"), ("q", "q"), ("sx", "sx"),
        ] {
            assert_eq!(kana(roman), expected, "{roman}");
        }
        assert_eq!(katakana("ふぁいるー"), "ファイルー");
    }
}
