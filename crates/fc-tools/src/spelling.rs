//! Soi chính tả: âm tiết tiếng Việt theo quy tắc ghép vần, các cụm hay viết sai, và từ tiếng Anh bằng bộ kiểm tra của Windows.

use std::collections::{BTreeMap, HashMap};

use anyhow::{Context, Result};
use fc_capture::tr;
use fc_model::lang::{self, Language};


const TONES: [&str; 12] = ["aàảãáạ", "ăằẳẵắặ", "âầẩẫấậ", "eèẻẽéẹ", "êềểễếệ", "iìỉĩíị", "oòỏõóọ", "ôồổỗốộ", "ơờởỡớợ", "uùủũúụ", "ưừửữứự", "yỳỷỹýỵ"];

const INITIALS: [&str; 27] = [
    "ngh", "ng", "nh", "ch", "gh", "gi", "kh", "ph", "qu", "th", "tr", "b", "c", "d", "đ", "g", "h", "k", "l", "m", "n", "p", "r", "s", "t", "v", "x",
];

/// Mọi vần viết đúng, bỏ dấu thanh.
const RHYMES: &str = "a ac ach ai am an ang anh ao ap at au ay ăc ăm ăn ăng ăp ăt âc âm ân âng âp ât âu ây e ec em en eng eo ep et ê êch êm ên ênh êp êt êu \
i ia ich iêc iêm iên iêng iêp iêt iêu im in inh ip it iu o oa oac oach oai oam oan oang oanh oao oap oat oay oăc oăm oăn oăng oăt oc oe oem oen oeo oet oi om on ong ooc oong op ot \
ô ôc ôi ôm ôn ông ôp ôt ơ ơi ơm ơn ơp ơt u ua uân uâng uât uây uc uê uêch uênh ui um un ung uơ uôc uôi uôm uôn uông uôt up ut uy uya uych uyên uyêt uynh uyt uyn uyu uyp \
ư ưa ưc ưi ưm ưn ưng ươc ươi ươm ươn ương ươp ươt ươu ưt ưu y yêm yên yêng yêt yêu ym yt yp yn ynh ych";

/// Cụm hay viết sai và cách viết đúng.
const PHRASES: &[(&str, &str)] = &[
    ("sử lý", "xử lý"),
    ("sử lí", "xử lí"),
    ("xử dụng", "sử dụng"),
    ("bổ xung", "bổ sung"),
    ("xuất xắc", "xuất sắc"),
    ("suất sắc", "xuất sắc"),
    ("sáng lạng", "xán lạn"),
    ("sáng lạn", "xán lạn"),
    ("chia sẽ", "chia sẻ"),
    ("đỗi trả", "đổi trả"),
    ("trao đỗi", "trao đổi"),
    ("thay đỗi", "thay đổi"),
    ("vô hình chung", "vô hình trung"),
    ("tựu chung", "tựu trung"),
    ("cọ sát", "cọ xát"),
    ("thăm quan", "tham quan"),
    ("đọc giả", "độc giả"),
    ("dành giật", "giành giật"),
    ("xúi dục", "xúi giục"),
    ("trao chuốt", "trau chuốt"),
    ("chau chuốt", "trau chuốt"),
    ("trao dồi", "trau dồi"),
    ("chuẩn đoán", "chẩn đoán"),
    ("kiễm tra", "kiểm tra"),
    ("lãng mạng", "lãng mạn"),
    ("sát nhập", "sáp nhập"),
    ("cổ súy", "cổ xúy"),
    ("chín mùi", "chín muồi"),
    ("bàng quang", "bàng quan (nếu nói về thái độ)"),
    ("dấu diếm", "giấu giếm"),
    ("giấu diếm", "giấu giếm"),
    ("câu chuyên", "câu chuyện"),
    ("nổ lực", "nỗ lực"),
    ("nổi tiến", "nổi tiếng"),
    ("sẳn sàng", "sẵn sàng"),
    ("sẵn sàn", "sẵn sàng"),
    ("sữa chữa", "sửa chữa"),
    ("sửa chửa", "sửa chữa"),
    ("hổ trợ", "hỗ trợ"),
    ("hổ chợ", "hỗ trợ"),
    ("đãm bảo", "đảm bảo"),
    ("bảo đãm", "bảo đảm"),
    ("mãnh đất", "mảnh đất"),
    ("mạnh mẻ", "mạnh mẽ"),
    ("vui vẽ", "vui vẻ"),
    ("khoẽ mạnh", "khoẻ mạnh"),
    ("khỏe khoắng", "khỏe khoắn"),
    ("suông sẻ", "suôn sẻ"),
    ("suôn sẽ", "suôn sẻ"),
    ("sơ xuất", "sơ suất"),
    ("sơ xài", "sơ sài"),
    ("xơ xài", "sơ sài"),
    ("năng xuất", "năng suất"),
    ("công xuất", "công suất"),
    ("lãi xuất", "lãi suất"),
    ("hiệu xuất", "hiệu suất"),
    ("đề suất", "đề xuất"),
    ("sản suất", "sản xuất"),
    ("xắp xếp", "sắp xếp"),
    ("sắp sếp", "sắp xếp"),
    ("xắp tới", "sắp tới"),
    ("sâu sa", "sâu xa"),
    ("đột suất", "đột xuất"),
    ("di chúc lại", "di chúc"),
    ("chuyền thống", "truyền thống"),
    ("truyền hình trực tiến", "truyền hình trực tiếp"),
    ("quản trị kính doanh", "quản trị kinh doanh"),
    ("rốt cục", "rốt cuộc"),
    ("tháo dở", "tháo dỡ"),
    ("giúp đở", "giúp đỡ"),
    ("nghĩ ngơi", "nghỉ ngơi"),
    ("suy nghỉ", "suy nghĩ"),
    ("nghĩ phép", "nghỉ phép"),
    ("nghĩ lễ", "nghỉ lễ"),
    ("ngày nghĩ", "ngày nghỉ"),
    ("lổi", "lỗi"),
    ("củ kỹ", "cũ kỹ"),
    ("cũng cố", "củng cố"),
    ("mua xắm", "mua sắm"),
    ("tiết kiệp", "tiết kiệm"),
    ("miển phí", "miễn phí"),
    ("miễn phý", "miễn phí"),
    ("khuyến mải", "khuyến mãi"),
    ("chất lượn", "chất lượng"),
    ("giãm giá", "giảm giá"),
    ("trãi nghiệm", "trải nghiệm"),
    ("trải nghiêm", "trải nghiệm"),
    ("dể dàng", "dễ dàng"),
    ("dễ dàn", "dễ dàng"),
    ("bỡi vì", "bởi vì"),
    ("những phải", "nhưng phải"),
    ("đả được", "đã được"),
    ("củng như", "cũng như"),
    ("củng có", "cũng có"),
    ("củng là", "cũng là"),
    ("điễm", "điểm"),
    ("cẩm nan", "cẩm nang"),
    ("giới thiêu", "giới thiệu"),
    ("sãn phẩm", "sản phẩm"),
    ("sản phẫm", "sản phẩm"),
    ("thành phẫm", "thành phẩm"),
    ("dịch vu", "dịch vụ"),
];

/// Từ mượn và viết tắt hay gặp trong văn bản tiếng Việt.
const KNOWN: &[&str] = &[
    "ok", "tv", "wifi", "video", "clip", "email", "website", "web", "app", "facebook", "zalo", "youtube", "tiktok", "online", "offline", "km", "kg", "cm", "mm", "gb", "tb", "mb", "ram", "ssd",
    "tp", "hcm", "ubnd", "tphcm", "vnđ", "vnd", "vn", "kpi", "ceo", "seo", "mv", "vs", "gmail", "google", "internet", "đăk", "đắk", "lắk", "kôn", "pleiku", "quoắt", "ko", "karaoke", "pin", "gas", "ga", "xe",
];

/// Số byte của từ dài nhất được xét.
const LONGEST: usize = 100;

fn untone(c: char) -> (char, usize) {
    for vowels in TONES {
        if let Some(tone) = vowels.chars().position(|v| v == c) {
            return (vowels.chars().next().unwrap_or(c), tone);
        }
    }
    (c, 0)
}

/// Chữ có dấu chỉ gặp trong tiếng Việt.
pub fn is_marked(c: char) -> bool {
    let c = c.to_lowercase().next().unwrap_or(c);
    !c.is_ascii() && (c == 'đ' || TONES.iter().any(|v| v.contains(c)))
}

fn split_initial(letters: &str) -> (&str, String) {
    let initial = INITIALS.iter().find(|i| letters.starts_with(*i)).copied().unwrap_or("");
    let mut rhyme = letters[initial.len()..].to_owned();
    // "gì", "giếng": chữ i vừa thuộc phụ âm vừa thuộc vần.
    if initial == "gi" && (rhyme.is_empty() || rhyme.starts_with('ê') || !rhyme.starts_with(|c: char| "aăâeoôơuưi".contains(c))) {
        rhyme.insert(0, 'i');
    }
    (initial, rhyme)
}

/// Âm tiết viết đúng quy tắc tiếng Việt hay không. `word` là chữ thường.
pub fn is_syllable(word: &str) -> bool {
    let (mut tone, mut toned) = (0, ' ');
    let mut letters = String::new();
    for c in word.chars() {
        let (letter, mark) = untone(c);
        if mark != 0 {
            if tone != 0 {
                return false;
            }
            (tone, toned) = (mark, letter);
        }
        letters.push(letter);
    }
    // Dấu thanh nằm trên chữ có mũ hoặc móc: "được" chứ không phải "đựơc".
    let marked = ["ăâêôơ", "ư"].iter().find(|group| letters.contains(|c| group.contains(c)));
    if tone != 0 && marked.is_some_and(|group| !group.contains(toned)) {
        return false;
    }
    let (initial, rhyme) = split_initial(&letters);
    if !RHYMES.split_whitespace().any(|r| r == rhyme) {
        // "qu" đã mang âm đệm: "quyên" là qu + yên, "quốc" là qu + ôc.
        return false;
    }
    let front = rhyme.starts_with(['i', 'e', 'ê', 'y']);
    let spelled = match initial {
        "ngh" | "gh" => rhyme.starts_with(['i', 'e', 'ê']),
        "k" => front || word == "kaly",
        "c" | "g" | "ng" => !front || (initial == "g" && rhyme.starts_with('i')),
        "" => true,
        // Sau phụ âm, vần iê viết bằng i chứ không phải yê.
        "qu" => !rhyme.starts_with(['u', 'ư']) || rhyme == "ui",
        _ => !rhyme.starts_with("yê"),
    };
    // Vần tắc (c, ch, p, t) chỉ đi với sắc và nặng.
    let stopped = rhyme.ends_with(['c', 'p', 't']) || rhyme.ends_with("ch");
    spelled && (!stopped || matches!(tone, 4 | 5) || (tone == 0 && word.is_ascii()))
}

/// Các âm tiết đúng chỉ khác một dấu hoặc một chữ, gần nhất trước.
fn suggest(word: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let letters: Vec<char> = word.chars().collect();
    let mut consider = |candidate: String| {
        if found.len() < 3 && candidate != word && !found.contains(&candidate) && is_syllable(&candidate) {
            found.push(candidate);
        }
    };
    for (a, b) in [("ngh", "ng"), ("ng", "ngh"), ("gh", "g"), ("g", "gh"), ("k", "c"), ("c", "k")] {
        if let Some(rest) = word.strip_prefix(a) {
            consider(format!("{b}{rest}"));
        }
    }
    let toneless = letters.iter().all(|c| untone(*c).1 == 0);
    let replace = |index: usize, with: &str| letters[..index].iter().collect::<String>() + with + &letters[index + 1..].iter().collect::<String>();
    // Lẫn dấu hỏi, ngã và lẫn mũ là lỗi thường gặp nhất.
    for (index, letter) in letters.iter().enumerate() {
        let (base, tone) = untone(*letter);
        let with_tone = |base: char, tone: usize| TONES.iter().find(|v| v.starts_with(base)).and_then(|v| v.chars().nth(tone)).map(String::from);
        for other in [3usize, 2, 4, 5, 1, 0] {
            // Chữ chưa có dấu thanh, như "hoăc", chỉ thử hai dấu của vần tắc.
            if other != tone && (tone != 0 || (toneless && matches!(other, 4 | 5) && word.ends_with(['c', 'p', 't', 'h']))) {
                with_tone(base, other).into_iter().for_each(|c| consider(replace(index, &c)));
            }
        }
        for family in ["aăâ", "eê", "oôơ", "uư", "iy"] {
            if family.contains(base) {
                family.chars().filter(|c| *c != base).filter_map(|c| with_tone(c, tone)).for_each(|c| consider(replace(index, &c)));
            }
        }
    }
    for index in 0..letters.len() {
        consider(replace(index, ""));
    }
    for index in 1..letters.len() {
        let mut swapped = letters.clone();
        swapped.swap(index - 1, index);
        consider(swapped.into_iter().collect());
    }
    for end in ["g", "h", "n", "c", "t"] {
        consider(format!("{word}{end}"));
    }
    found
}

/// Bộ kiểm lỗi của hệ điều hành.
#[cfg(windows)]
mod system {
    use windows::Win32::Globalization::{ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory};
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
    use windows::core::{HSTRING, PWSTR};

    pub struct Checker(ISpellChecker);

    impl Checker {
        /// `None` khi Windows chưa có từ điển của tiếng này.
        pub fn open(language: &str) -> Option<Checker> {
            unsafe {
                let factory: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()?;
                Some(Checker(factory.CreateSpellChecker(&HSTRING::from(language)).ok()?))
            }
        }

        pub fn is_correct(&self, word: &str) -> bool {
            unsafe {
                let Ok(errors) = self.0.Check(&HSTRING::from(word)) else { return true };
                let mut error = None;
                errors.Next(&mut error).is_err() || error.is_none()
            }
        }

        pub fn suggest(&self, word: &str) -> Vec<String> {
            let mut found = Vec::new();
            unsafe {
                let Ok(list) = self.0.Suggest(&HSTRING::from(word)) else { return found };
                let mut item = [PWSTR::null()];
                while found.len() < 3 && list.Next(&mut item, None).is_ok() && !item[0].is_null() {
                    found.push(item[0].to_string().unwrap_or_default());
                    windows::Win32::System::Com::CoTaskMemFree(Some(item[0].as_ptr().cast()));
                    item[0] = PWSTR::null();
                }
            }
            found
        }
    }
}

/// Từ điển Hunspell của máy, thứ LibreOffice và Firefox cũng dùng.
#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use std::path::Path;

    use spellbook::Dictionary;

    pub struct Checker(Dictionary);

    impl Checker {
        /// `None` khi máy chưa có từ điển của tiếng này.
        pub fn open(language: &str) -> Option<Checker> {
            let name = language.replace('-', "_");
            ["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts"].iter().find_map(|folder| {
                // Từ điển cũ có thể dùng bảng mã khác; chỉ nhận loại UTF-8.
                let read = |extension: &str| std::fs::read_to_string(Path::new(folder).join(format!("{name}.{extension}"))).ok();
                Dictionary::new(&read("aff")?, &read("dic")?).ok().map(Checker)
            })
        }

        pub fn is_correct(&self, word: &str) -> bool {
            self.0.check(word)
        }

        pub fn suggest(&self, word: &str) -> Vec<String> {
            let mut found = Vec::new();
            self.0.suggest(word, &mut found);
            found.truncate(3);
            found
        }
    }
}

/// Bộ kiểm lỗi của macOS, dùng chung với TextEdit hay Mail.
#[cfg(target_os = "macos")]
mod system {
    use fc_engine::platform::{is_english_word, similar_english_words};

    pub struct Checker(());

    impl Checker {
        pub fn open(language: &str) -> Option<Checker> {
            (language == "en-US").then_some(Checker(()))
        }

        pub fn is_correct(&self, word: &str) -> bool {
            is_english_word(word)
        }

        pub fn suggest(&self, word: &str) -> Vec<String> {
            let mut found = similar_english_words(word);
            found.truncate(3);
            found
        }
    }
}

use system::Checker;

#[derive(Clone, Debug, PartialEq)]
pub struct Mistake {
    pub line: usize,
    pub word: String,
    pub suggestion: String,
    pub context: String,
    pub count: usize,
}

/// Các chỗ nghi sai, mỗi cách viết sai ghi một lần kèm số lần gặp. Gọi trên luồng đã khởi tạo COM.
pub fn check(text: &str) -> Result<Vec<Mistake>> {
    let language = crate::text::language_of(text);
    let vietnamese = language == "vi";
    let english = Checker::open("en-US");
    // Tiếng khác thì theo từ điển của Windows; từ tiếng Anh xen vào vẫn được coi là đúng.
    let own = match language {
        "vi" | "en" => None,
        code => {
            let tag = match code {
                "id" => "id-ID",
                "pt" => "pt-BR",
                "ko" => "ko-KR",
                "es" => "es-ES",
                "fr" => "fr-FR",
                "it" => "it-IT",
                "de" => "de-DE",
                other => other,
            };
            let missing = tr(
                "Windows has no spelling dictionary for this language yet ({language}). Add the language in Settings > Time & language > Language, then try again.",
                "Windows chưa có từ điển chính tả của thứ tiếng này ({language}). Hãy thêm ngôn ngữ trong Cài đặt > Thời gian và ngôn ngữ > Ngôn ngữ, rồi thử lại.",
            );
            Some(Checker::open(tag).with_context(|| missing.replace("{language}", &crate::language_name(code)))?)
        }
    };
    // Chữ có dấu trong văn bản tiếng Anh: người Việt viết xen tiếng Việt, người khác thì là từ mượn như "café".
    let may_mix = vietnamese || lang::current() == Language::Vietnamese;
    let mut judged: HashMap<String, Option<String>> = HashMap::new();
    let mut mistakes: BTreeMap<String, Mistake> = BTreeMap::new();
    let mut add = |line: usize, word: &str, suggestion: String, source: &str, at: usize| {
        let key = format!("{}|{suggestion}", word.to_lowercase());
        mistakes
            .entry(key)
            .or_insert_with(|| Mistake { line, word: word.to_owned(), suggestion, context: context(source, at, word.len()), count: 0 })
            .count += 1;
    };
    for (number, line) in text.lines().enumerate() {
        let lower = line.to_lowercase();
        // Chữ thường và chữ hoa tiếng Việt cùng số byte, nên vị trí trong hai chuỗi trùng nhau; khác thì bỏ qua dòng.
        let same = lower.len() == line.len() && lower.char_indices().zip(line.char_indices()).all(|(a, b)| a.0 == b.0);
        if vietnamese && same {
            for (wrong, right) in PHRASES {
                for (at, _) in lower.match_indices(wrong) {
                    let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphabetic());
                    if edge(lower[..at].chars().next_back()) && edge(lower[at + wrong.len()..].chars().next()) {
                        add(number + 1, &line[at..at + wrong.len()], (*right).to_owned(), line, at);
                    }
                }
            }
        }
        let mut previous: Option<(usize, &str)> = None;
        for (at, word) in words(line) {
            // Từ lặp liền nhau; láy như "xa xa", "dần dần" là đúng nên chỉ xét từ nối.
            if let Some((end, before)) = previous {
                let lower = word.to_lowercase();
                if before.to_lowercase() == lower && line[end..at].trim().is_empty() && ["là", "và", "của", "thì", "mà", "các", "những", "được", "với", "the", "and", "of", "to", "is"].contains(&lower.as_str()) {
                    add(number + 1, &line[end - before.len()..at + word.len()], word.to_owned(), line, end - before.len());
                }
            }
            previous = Some((at + word.len(), word));
            let lower = word.to_lowercase();
            // Chuỗi dài hơn hẳn mọi từ thật là mã hoặc dữ liệu; gợi ý cho nó thì mất hàng giờ.
            if word.chars().count() < 2 || word.len() > LONGEST || word.chars().any(|c| c.is_ascii_digit()) || KNOWN.contains(&lower.as_str()) {
                continue;
            }
            let marked = lower.chars().any(is_marked);
            // Viết tắt, mã hàng và tên riêng nước ngoài.
            if (!marked || own.is_some()) && (word.chars().filter(|c| c.is_uppercase()).count() > 1 || ((vietnamese || own.is_some()) && word.starts_with(char::is_uppercase))) {
                continue;
            }
            let verdict = judged.entry(lower.clone()).or_insert_with(|| {
                if let Some(own) = &own {
                    let right = own.is_correct(word) || english.as_ref().is_some_and(|e| e.is_correct(word));
                    return (!right).then(|| own.suggest(word).join(", "));
                }
                if marked && !may_mix {
                    return None;
                }
                if (vietnamese || marked) && is_syllable(&lower) {
                    return None;
                }
                if !marked {
                    let english = english.as_ref()?;
                    return (!english.is_correct(word)).then(|| english.suggest(word).join(", "));
                }
                Some(suggest(&lower).join(", "))
            });
            if let Some(suggestion) = verdict {
                // Cụm đã báo ở trên thì không báo lại từng từ.
                if !PHRASES.iter().any(|(wrong, _)| *wrong == lower) {
                    add(number + 1, word, suggestion.clone(), line, at);
                }
            }
        }
        for (index, pair) in line.char_indices().zip(line.chars().skip(1)).filter(|((_, a), b)| *a == ' ' && matches!(b, ',' | '.' | ';' | ':' | '!' | '?')) {
            let after = line[index.0 + 2..].chars().next();
            if index.0 > 0 && after.is_none_or(|c| c == ' ') {
                add(number + 1, &format!(" {pair}"), pair.to_string(), line, index.0);
            }
        }
    }
    let mut list: Vec<Mistake> = mistakes.into_values().collect();
    list.sort_by_key(|m| m.line);
    Ok(list)
}

/// Các từ trong dòng kèm vị trí, bỏ qua địa chỉ web, email và đường dẫn.
fn words(line: &str) -> Vec<(usize, &str)> {
    let mut found = Vec::new();
    let mut position = 0;
    for token in line.split_inclusive(char::is_whitespace) {
        let start = position;
        position += token.len();
        if token.contains("://") || token.contains('@') || token.contains('\\') || token.contains('_') || token.contains("www.") || token.trim_end_matches(['.', ',', ' ', '\t']).contains('.') {
            continue;
        }
        let mut from = None;
        for (index, c) in token.char_indices().chain([(token.len(), ' ')]) {
            let inside = c.is_alphanumeric() || (c == '\'' || c == '’') && from.is_some();
            match (inside, from) {
                (true, None) => from = Some(index),
                (false, Some(begin)) => {
                    let word = token[begin..index].trim_end_matches(['\'', '’']);
                    found.push((start + begin, word));
                    from = None;
                }
                _ => {}
            }
        }
    }
    found
}

fn context(line: &str, at: usize, length: usize) -> String {
    let from = line[..at].char_indices().rev().nth(24).map_or(0, |(i, _)| i);
    let end = at + length;
    let to = line[end..].char_indices().nth(24).map_or(line.len(), |(i, _)| end + i);
    format!("{}{}{}", if from > 0 { "…" } else { "" }, line[from..to].trim(), if to < line.len() { "…" } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn right_syllables() {
        let text = "hôm nay trời đẹp quá nghiêng ngả khuya khoắt quốc gia giếng gì giữ gìn quyển quyền quỳnh thuở huỷ hủy khoẻ khỏe xoong boong ngoằn ngoèo \
            chuếch choáng khuỷu tay rượu hươu yêu yếu uống nước lịch sử kỷ kỉ niệm ghế ghi ngành nghề nghĩ khuếch đại huênh hoang tuýp loắt choắt quýt quẹo quây \
            quần quật quăng quét quê quên quơ quả giặt giũ giêng giường gieo gió ngoáy thoả thuận người đường được những cũng của và là một hai ba bốn năm sáu bảy tám chín mười \
            điện thoại ngoại hoa hoà hòa toàn quyết đoán chuyện trạng thái ưa thích lưỡi ưỡn ẹo oán trách uyên bác ý kiến y tế gìn mua tuần luật khuynh hoạch xoáy quyển tiếng việt";
        for word in text.split_whitespace() {
            assert!(is_syllable(word), "{word}");
        }
    }

    #[test]
    fn wrong_syllables() {
        for word in ["nghành", "ngề", "gế", "ghà", "kông", "cế", "ngiêng", "tiêng1", "đượch", "trườnng", "hoăc", "cảc", "đựơc", "thưòng", "tyến", "phươg", "đuờng", "nguời", "ngừơi1", "bìêt", "quyêt"] {
            assert!(!is_syllable(word), "{word}");
        }
        assert_eq!(suggest("nghành")[0], "ngành");
        assert!(suggest("nguời").contains(&"người".to_owned()), "{:?}", suggest("nguời"));
        assert!(suggest("hoăc").contains(&"hoặc".to_owned()) || suggest("hoăc").contains(&"hoắc".to_owned()));
    }

    #[test]
    fn data_is_not_spelled() {
        let _com = fc_engine::platform::ComGuard::multithreaded();
        assert!(check(&format!("Dữ liệu của tôi: {}ế", "ab".repeat(100_000))).unwrap().is_empty());
    }

    #[test]
    fn whole_text() {
        let _com = fc_engine::platform::ComGuard::multithreaded();
        let text = "Công ty đã sử lý xong hồ sơ của của khách.\nNghành điện tử rất Phát triển , bạn hãy chia sẽ.\nXem https://fptshop.com.vn/nghành và gửi a@b.vn, iPhone 15 Pro, TPHCM, laptop, softwere.\nNghành này.";
        let found = check(text).unwrap();
        let list: Vec<(&str, &str, usize)> = found.iter().map(|m| (m.word.as_str(), m.suggestion.as_str(), m.line)).collect();
        assert!(list.contains(&("sử lý", "xử lý", 1)), "{list:?}");
        assert!(list.contains(&("của của", "của", 1)));
        assert!(list.contains(&("chia sẽ", "chia sẻ", 2)));
        assert!(list.contains(&(" ,", ",", 2)));
        let wrong = found.iter().find(|m| m.word == "Nghành").unwrap();
        assert!(wrong.suggestion.starts_with("ngành") && wrong.count == 2);
        assert!(found.iter().any(|m| m.word == "softwere" && m.suggestion.contains("software")));
        assert_eq!(found.len(), 6, "{list:?}");
    }
}
