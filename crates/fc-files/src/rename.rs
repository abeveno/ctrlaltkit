//! Đổi tên hàng loạt theo mẫu.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use fc_model::lang::tr;
use fc_tools::system::{local_time, natural_order, random};
use serde::{Deserialize, Serialize};

use crate::system::date_name;
use crate::transfer::{folds_case, is_good_name};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Case {
    #[default]
    Keep,
    Lower,
    Upper,
    /// Viết hoa chữ đầu mỗi từ.
    Title,
    /// Chỉ viết hoa chữ đầu câu.
    Sentence,
    /// Bỏ dấu tiếng Việt: "Đường đi" thành "Duong di".
    Plain,
}

/// Phần của tên mà việc thay chữ và đổi kiểu chữ đụng tới.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Part {
    #[default]
    Name,
    Extension,
    /// Cả tên lẫn đuôi, kể cả dấu chấm ở giữa.
    Both,
}

/// Lấy ngày giờ ở đâu.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Date {
    #[default]
    Modified,
    Created,
    /// Lúc chụp ghi trong ảnh; không có thì lấy ngày sửa.
    Taken,
}

/// `[N]` tên cũ, `[N2-5]` chữ thứ 2 tới 5 của tên, `[E]` đuôi, `[C]` số thứ tự, `[P]` tên thư mục, `[YMD]` ngày, `[hm]` giờ.
/// Dùng được cả mã của PowerRename: `$YYYY-$MM-$DD`, `${start=1,padding=3}`, `${rstringalnum=8}`, `${ruuidv4}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub name: String,
    pub extension: String,
    /// Nhiều cụm cách nhau bằng "|", mỗi cụm thay bằng cụm cùng vị trí trong `replacement`. Với `regex` thì là một biểu thức.
    pub search: String,
    pub replacement: String,
    pub regex: bool,
    pub match_case: bool,
    /// Thay mọi chỗ khớp, không chỉ chỗ đầu tiên.
    pub all: bool,
    pub part: Part,
    pub case: Case,
    pub date: Date,
    pub start: i64,
    pub step: i64,
    pub digits: usize,
}

impl Default for Rule {
    fn default() -> Rule {
        Rule {
            name: "[N]".into(),
            extension: "[E]".into(),
            search: String::new(),
            replacement: String::new(),
            regex: false,
            match_case: false,
            all: true,
            part: Part::Name,
            case: Case::Keep,
            date: Date::Modified,
            start: 1,
            step: 1,
            digits: 2,
        }
    }
}

/// Năm, tháng, ngày, giờ, phút, giây, phần nghìn giây.
type Moment = [u16; 7];

/// Một file hay thư mục sẽ đổi tên. Ngày giờ chỉ đọc khi có mã cần tới, và chỉ một lần.
#[derive(Debug)]
pub struct Item {
    pub path: PathBuf,
    pub folder: bool,
    dates: [OnceLock<Option<Moment>>; 3],
}

impl Item {
    pub fn new(path: PathBuf) -> Item {
        Item { folder: path.is_dir(), path, dates: Default::default() }
    }

    fn whole(&self) -> String {
        self.path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    fn date(&self, date: Date) -> Option<Moment> {
        let moment = |time: SystemTime| {
            let [year, month, day, hour, minute] = local_time(time);
            let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
            [year, month, day, hour, minute, (since.as_secs() % 60) as u16, since.subsec_millis() as u16]
        };
        let modified = || self.path.metadata().and_then(|m| m.modified()).ok().map(moment);
        *self.dates[date as usize].get_or_init(|| match date {
            Date::Modified => modified(),
            Date::Created => self.path.metadata().and_then(|m| m.created()).ok().map(moment).or_else(modified),
            Date::Taken => fc_tools::metadata::time_taken(&self.path).map(|[y, m, d, h, min, s]| [y, m, d, h, min, s, 0]).or_else(modified),
        })
    }
}

/// Số mục nhiều nhất lấy từ bên trong các thư mục.
const LIMIT: usize = 50_000;

/// Các mục để đổi tên: `paths`, và khi `inside` thì cả mọi thứ bên trong các thư mục trong đó. Không đi xuyên liên kết.
pub fn collect(paths: &[PathBuf], inside: bool) -> Vec<Item> {
    fn walk(folder: &Path, found: &mut Vec<Item>) {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path()).collect();
        entries.sort_by(|a, b| natural_order(a, b));
        for path in entries {
            if found.len() >= LIMIT {
                return;
            }
            let link = path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink());
            found.push(Item::new(path.clone()));
            if !link && found.last().is_some_and(|i| i.folder) {
                walk(&path, found);
            }
        }
    }
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for path in paths {
        let item = Item::new(path.clone());
        let folder = item.folder;
        found.push(item);
        if inside && folder {
            walk(path, &mut found);
        }
    }
    let mut key = keys();
    found.retain(|i| i.path.file_name().is_some() && seen.insert(key(&i.path)));
    found
}

/// Chữ cái tiếng Việt về chữ không dấu; chữ khác giữ nguyên.
fn plain(c: char) -> char {
    const GROUPS: [(&str, char); 7] = [
        ("àáảãạăằắẳẵặâầấẩẫậ", 'a'),
        ("èéẻẽẹêềếểễệ", 'e'),
        ("ìíỉĩị", 'i'),
        ("òóỏõọôồốổỗộơờớởỡợ", 'o'),
        ("ùúủũụưừứửữự", 'u'),
        ("ỳýỷỹỵ", 'y'),
        ("đ", 'd'),
    ];
    let lower = c.to_lowercase().next().unwrap_or(c);
    match GROUPS.iter().find(|(letters, _)| letters.contains(lower)) {
        Some((_, letter)) if lower == c => *letter,
        Some((_, letter)) => letter.to_ascii_uppercase(),
        None => c,
    }
}

fn apply_case(text: &str, case: Case) -> String {
    let capitals = |sentence: bool| {
        let mut start = true;
        text.chars()
            .flat_map(|c| {
                let letters: Vec<char> = if start { c.to_uppercase().collect() } else { c.to_lowercase().collect() };
                start = if sentence { start && !c.is_alphanumeric() || matches!(c, '.' | '!' | '?') } else { !c.is_alphanumeric() && c != '\'' };
                letters
            })
            .collect()
    };
    match case {
        Case::Keep => text.to_owned(),
        Case::Lower => text.to_lowercase(),
        Case::Upper => text.to_uppercase(),
        // macOS ghi dấu thành ký tự riêng đứng sau chữ.
        Case::Plain => text.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(plain).collect(),
        Case::Title => capitals(false),
        Case::Sentence => capitals(true),
    }
}

/// Một cụm đã đọc trong mẫu tên hoặc trong phần thay thế.
#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Text(String),
    /// Mã trong ngoặc vuông.
    Code(String),
    /// Mã ngày giờ của PowerRename, không kèm dấu "$".
    Date(&'static str),
    /// Nhóm của biểu thức chính quy.
    Group(usize),
    Counter { start: i64, step: i64, digits: usize },
    Random { letters: bool, numbers: bool, length: usize },
    Uuid,
}

/// Dài trước ngắn sau, để "$YYYY" không bị đọc thành "$YY" hai lần.
const DATES: [&str; 23] = ["YYYY", "YY", "Y", "MMMM", "MMM", "MM", "M", "DDDD", "DDD", "DD", "D", "HH", "H", "hh", "h", "TT", "tt", "mm", "m", "ss", "s", "fff", "ff"];

fn braces(inside: &str) -> Option<Piece> {
    if inside == "ruuidv4" {
        return Some(Piece::Uuid);
    }
    for (name, letters, numbers) in [("rstringalnum=", true, true), ("rstringalpha=", true, false), ("rstringdigit=", false, true)] {
        if let Some(length) = inside.strip_prefix(name) {
            return Some(Piece::Random { letters, numbers, length: length.trim().parse::<usize>().ok()?.clamp(1, 64) });
        }
    }
    let (mut start, mut step, mut digits) = (0, 1, 0);
    for option in inside.split(',').map(str::trim).filter(|o| !o.is_empty()) {
        let (name, value) = option.split_once('=')?;
        let value = value.trim().parse::<i64>().ok()?;
        match name.trim() {
            "start" => start = value,
            "increment" => step = value,
            "padding" => digits = value.clamp(0, 12) as usize,
            _ => return None,
        }
    }
    Some(Piece::Counter { start, step, digits })
}

/// `groups`: số nhóm của biểu thức chính quy; 0 thì "$1" chỉ là chữ thường.
fn read(template: &str, groups: usize) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut text = String::new();
    let mut rest = template;
    while let Some(c) = rest.chars().next() {
        let after = &rest[c.len_utf8()..];
        let found = match c {
            '[' => after.find(']').map(|end| (Piece::Code(after[..end].to_owned()), &after[end + 1..])),
            '$' => {
                if let Some(rest) = after.strip_prefix('$') {
                    Some((Piece::Text("$".into()), rest))
                } else if let Some(inside) = after.strip_prefix('{') {
                    inside.find('}').and_then(|end| Some((braces(&inside[..end])?, &inside[end + 1..])))
                } else if let Some(date) = DATES.iter().chain(&["f"]).find(|d| after.starts_with(**d)) {
                    Some((Piece::Date(date), &after[date.len()..]))
                } else {
                    // "$12" là nhóm 12 nếu có, không thì là nhóm 1 rồi chữ "2".
                    let digits = after.bytes().take(2).take_while(u8::is_ascii_digit).count();
                    (1..=digits).rev().find_map(|n| Some((after[..n].parse::<usize>().ok().filter(|g| groups > 0 && *g < groups)?, &after[n..]))).map(|(group, rest)| (Piece::Group(group), rest))
                }
            }
            _ => None,
        };
        match found {
            Some((piece, left)) => {
                if !text.is_empty() {
                    pieces.push(Piece::Text(std::mem::take(&mut text)));
                }
                pieces.push(piece);
                rest = left;
            }
            None => {
                text.push(c);
                rest = after;
            }
        }
    }
    if !text.is_empty() {
        pieces.push(Piece::Text(text));
    }
    pieces
}

fn date_text([year, month, day, hour, minute, second, thousandth]: Moment, code: &str) -> String {
    let twelve = (hour + 11) % 12 + 1;
    let half = if hour < 12 { "AM" } else { "PM" };
    match code {
        "YYYY" => format!("{year:04}"),
        "YY" => format!("{:02}", year % 100),
        "Y" => format!("{}", year % 10),
        "MM" => format!("{month:02}"),
        "M" => month.to_string(),
        "MMMM" | "MMM" => date_name([year, month, day], code),
        "DDDD" | "DDD" => date_name([year, month, day], &code.to_lowercase()),
        "DD" => format!("{day:02}"),
        "D" => day.to_string(),
        "HH" => format!("{twelve:02}"),
        "H" => twelve.to_string(),
        "hh" => format!("{hour:02}"),
        "h" => hour.to_string(),
        "TT" => half.to_owned(),
        "tt" => half.to_lowercase(),
        "mm" => format!("{minute:02}"),
        "m" => minute.to_string(),
        "ss" => format!("{second:02}"),
        "s" => second.to_string(),
        "fff" => format!("{thousandth:03}"),
        "ff" => format!("{:02}", thousandth / 10),
        _ => (thousandth / 100).to_string(),
    }
}

fn random_text(letters: bool, numbers: bool, length: usize) -> String {
    let mut from = String::new();
    if letters {
        from += "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
    }
    if numbers {
        from += "0123456789";
    }
    let mut bytes = vec![0; length * 2];
    let _ = random(&mut bytes);
    bytes.chunks(2).map(|b| from.as_bytes()[u16::from_le_bytes([b[0], b[1]]) as usize % from.len()] as char).collect()
}

fn uuid() -> String {
    let mut b = [0u8; 16];
    let _ = random(&mut b);
    b[6] = b[6] & 0x0f | 0x40;
    b[8] = b[8] & 0x3f | 0x80;
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// Những gì một mẫu cần để thành chữ cho một mục.
struct Filler<'a> {
    item: &'a Item,
    rule: &'a Rule,
    stem: &'a str,
    extension: &'a str,
    /// Thứ tự của mục này.
    index: i64,
}

impl Filler<'_> {
    /// `count` là số đếm cho `${}`: trong phần thay thế nó chỉ tăng ở những tên có chỗ khớp.
    fn fill(&self, pieces: &[Piece], count: i64, group: &dyn Fn(usize) -> String) -> String {
        let date = || self.item.date(self.rule.date);
        pieces
            .iter()
            .map(|piece| match piece {
                Piece::Text(text) => text.clone(),
                Piece::Code(code) => self.code(code).unwrap_or_else(|| format!("[{code}]")),
                Piece::Date(code) => date().map_or_else(String::new, |d| date_text(d, code)),
                Piece::Group(number) => group(*number),
                Piece::Counter { start, step, digits } => format!("{:0width$}", start.saturating_add(count.saturating_mul(*step)), width = *digits),
                Piece::Random { letters, numbers, length } => random_text(*letters, *numbers, *length),
                Piece::Uuid => uuid(),
            })
            .collect()
    }

    /// Không phải mã nào đã biết thì là chữ thường.
    fn code(&self, code: &str) -> Option<String> {
        let date = || self.item.date(self.rule.date);
        Some(match code {
            "N" => self.stem.to_owned(),
            "E" => self.extension.to_owned(),
            "C" => format!("{:0width$}", self.rule.start.saturating_add(self.index.saturating_mul(self.rule.step)), width = self.rule.digits.min(12)),
            "P" => self.item.path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned(),
            "YMD" => date().map_or_else(String::new, |[y, m, d, ..]| format!("{y}-{m:02}-{d:02}")),
            "hm" => date().map_or_else(String::new, |[_, _, _, h, m, ..]| format!("{h:02}-{m:02}")),
            _ => {
                let range = code.strip_prefix('N')?;
                let (from, to) = range.split_once('-').unwrap_or((range, range));
                let from: usize = from.parse().ok()?;
                let to: usize = if to.is_empty() { usize::MAX } else { to.parse().ok()? };
                self.stem.chars().skip(from.saturating_sub(1)).take(to.saturating_sub(from.saturating_sub(1))).collect()
            }
        })
    }
}

/// Các cụm cần tìm, đã đọc sẵn để dùng cho mọi tên.
struct Search(Vec<(fancy_regex::Regex, Vec<Piece>)>);

impl Search {
    fn new(rule: &Rule) -> Result<Search> {
        let flag = if rule.match_case { "" } else { "(?i)" };
        if rule.search.is_empty() {
            return Ok(Search(Vec::new()));
        }
        if rule.regex {
            let bad = |e: fancy_regex::Error| anyhow!("{} {e}", tr("This expression is not valid:", "Biểu thức này không đúng:"));
            let regex = fancy_regex::Regex::new(&format!("{flag}{}", rule.search)).map_err(bad)?;
            let pieces = read(&rule.replacement, regex.captures_len());
            return Ok(Search(vec![(regex, pieces)]));
        }
        let replacements: Vec<&str> = rule.replacement.split('|').collect();
        let wanted = rule.search.split('|').enumerate().filter(|(_, w)| !w.is_empty());
        let pair = |(index, wanted): (usize, &str)| Ok((fancy_regex::Regex::new(&format!("{flag}{}", fancy_regex::escape(wanted)))?, read(replacements.get(index).copied().unwrap_or(""), 0)));
        Ok(Search(wanted.map(pair).collect::<Result<_>>()?))
    }

    /// Chữ sau khi thay, và có chỗ nào khớp không.
    fn replace(&self, text: &str, all: bool, fill: &dyn Fn(&[Piece], &dyn Fn(usize) -> String) -> String) -> Result<(String, bool)> {
        let mut text = text.to_owned();
        let mut any = false;
        for (regex, pieces) in &self.0 {
            let mut out = String::new();
            let mut last = 0;
            for captures in regex.captures_iter(&text).take(if all { usize::MAX } else { 1 }) {
                let captures = captures.map_err(|_| anyhow!(tr("This expression takes too long on some names.", "Biểu thức này chạy quá lâu với vài tên.")))?;
                let Some(whole) = captures.get(0) else { continue };
                out += &text[last..whole.start()];
                out += &fill(pieces, &|group| captures.get(group).map_or_else(String::new, |m| m.as_str().to_owned()));
                last = whole.end();
                any = true;
            }
            out += &text[last..];
            text = out;
        }
        Ok((text, any))
    }
}

/// Tên mới của từng mục, theo đúng thứ tự.
pub fn plan(items: &[&Item], rule: &Rule) -> Result<Vec<String>> {
    let search = Search::new(rule)?;
    let (name_mask, extension_mask) = (read(&rule.name, 0), read(&rule.extension, 0));
    let mut matched = 0;
    let mut names = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let whole = item.whole();
        let (stem, extension) = match whole.rfind('.').filter(|at| *at > 0 && !item.folder) {
            Some(at) => (&whole[..at], &whole[at + 1..]),
            None => (whole.as_str(), ""),
        };
        let filler = Filler { item, rule, stem, extension, index: index as i64 };
        let nothing = |_| String::new();
        let name = filler.fill(&name_mask, index as i64, &nothing);
        let extension = filler.fill(&extension_mask, index as i64, &nothing);
        let join = |name: String, extension: String| if extension.is_empty() { name } else { format!("{name}.{extension}") };
        let change = |text: &str| search.replace(text, rule.all, &|pieces, group| filler.fill(pieces, matched, group));
        // Viết hoa chữ đầu mà đụng tới đuôi thì thành "Ảnh.Jpg".
        let only_first = matches!(rule.case, Case::Title | Case::Sentence);
        let (new, any) = match rule.part {
            Part::Name => {
                let (name, any) = change(&name)?;
                (join(apply_case(&name, rule.case), extension), any)
            }
            Part::Extension if extension.is_empty() => (name, false),
            Part::Extension => {
                let (extension, any) = change(&extension)?;
                (join(name, apply_case(&extension, rule.case)), any)
            }
            Part::Both => {
                let (text, any) = change(&join(name, extension))?;
                let cased = match text.rfind('.').filter(|at| only_first && *at > 0 && !item.folder) {
                    Some(at) => apply_case(&text[..at], rule.case) + &text[at..],
                    None => apply_case(&text, rule.case),
                };
                (cased, any)
            }
        };
        matched += any as i64;
        names.push(new);
    }
    Ok(names)
}

/// Lý do không đổi được mục thứ mấy; rỗng là đổi được hết.
pub fn problems(items: &[&Item], names: &[String]) -> Vec<(usize, &'static str)> {
    let mut key = keys();
    let renamed: HashSet<PathBuf> = items.iter().map(|i| key(&i.path)).collect();
    let mut seen = HashSet::new();
    let mut problems = Vec::new();
    for (index, (item, name)) in items.iter().zip(names).enumerate() {
        let target = item.path.with_file_name(name);
        if !is_good_name(name) {
            problems.push((index, tr("This name cannot be used.", "Tên này không dùng được.")));
        } else if !seen.insert(key(&target)) {
            problems.push((index, tr("Two items would get the same name.", "Hai mục sẽ trùng tên nhau.")));
        } else if !renamed.contains(&key(&target)) && target.symlink_metadata().is_ok() {
            problems.push((index, tr("There is already a file with this name.", "Đã có file mang tên này.")));
        }
    }
    problems
}

/// Một lần đổi tên đã xong, để báo lại và hoàn tác.
#[derive(Debug, Default)]
pub struct Done {
    /// Số mục thật sự có tên mới.
    pub count: usize,
    /// Đường dẫn mới của mọi mục, kể cả mục giữ nguyên tên.
    pub paths: Vec<PathBuf>,
    steps: Steps,
}

/// Hai đường dẫn cùng một mục thì cùng khoá. Ổ của Linux coi "A.txt" và "a.txt" là hai file: hỏi ổ đĩa một lần cho
/// mỗi thư mục.
fn keys() -> impl FnMut(&Path) -> PathBuf {
    let mut folds: HashMap<PathBuf, bool> = HashMap::new();
    move |path| {
        let folder = path.parent().unwrap_or(path);
        let folds = *folds.entry(folder.to_owned()).or_insert_with(|| folds_case(folder));
        if folds { PathBuf::from(path.to_string_lossy().to_lowercase()) } else { path.to_owned() }
    }
}

type Steps = Vec<(PathBuf, PathBuf)>;

/// Nhật ký của lần đổi tên đang chạy: danh sách bước, rồi số bước chắc chắn đã xong. Chương trình bị tắt ngang thì lần
/// sau còn biết file nào đang mang tên tạm.
struct Journal {
    file: File,
    path: PathBuf,
}

const JOURNAL: &str = "Rename-";

fn journals() -> Option<PathBuf> {
    // Phép thử không được đụng tới thư mục cài đặt thật.
    if cfg!(test) { None } else { Some(fc_model::settings::user_settings_path()?.parent()?.to_owned()) }
}

impl Journal {
    /// Không ghi được nhật ký thì vẫn đổi tên, chỉ là không cứu được khi bị tắt ngang.
    fn start(folder: Option<&Path>, steps: &[(PathBuf, PathBuf)]) -> Option<Journal> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let text = serde_json::to_string(steps).ok()?;
        let path = folder?.join(format!("{JOURNAL}{}-{}.journal", std::process::id(), COUNT.fetch_add(1, Ordering::Relaxed)));
        let mut file = File::options().read(true).write(true).create_new(true).open(&path).ok()?;
        // Khoá để cửa sổ khác biết việc này còn đang chạy.
        let _ = file.try_lock();
        let written = file.write_all(format!("{text}\n").as_bytes()).and_then(|()| file.sync_all());
        let journal = Journal { file, path };
        written.ok().map(|()| journal)
    }

    fn reach(&mut self, step: usize) {
        let _ = self.file.write_all(format!("{step}\n").as_bytes());
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Trả lại tên cũ cho những lần đổi tên bị tắt ngang. Trả về số mục đã trả lại và những mục không trả lại được.
pub fn recover() -> (usize, Vec<PathBuf>) {
    journals().map_or_else(Default::default, |folder| recover_in(&folder))
}

fn recover_in(folder: &Path) -> (usize, Vec<PathBuf>) {
    let (mut count, mut left) = (0, Vec::new());
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(JOURNAL) || !name.ends_with(".journal") {
            continue;
        }
        let Ok(mut file) = File::options().read(true).write(true).open(entry.path()) else { continue };
        if matches!(file.try_lock(), Err(std::fs::TryLockError::WouldBlock)) {
            continue;
        }
        let mut text = String::new();
        let _ = file.read_to_string(&mut text);
        let (first, rest) = text.split_once('\n').unwrap_or_default();
        let steps: Steps = serde_json::from_str(first).unwrap_or_default();
        // Dòng cuối có thể bị ghi dở nên chỉ tin dòng có dấu xuống dòng.
        let reached = rest.rfind('\n').and_then(|end| rest[..end].lines().next_back()?.parse::<usize>().ok());
        let there = |path: &Path| path.symlink_metadata().is_ok();
        let mut done = reached.map_or(0, |n| n.min(steps.len()));
        // Bước đang làm dở thì nhìn đĩa là biết đã đổi hay chưa.
        if reached.is_some() && steps.get(done).is_some_and(|(from, to)| !there(from) && there(to)) {
            done += 1;
        }
        for (from, to) in steps[..done].iter().rev() {
            if there(from) || !there(to) || std::fs::rename(to, from).is_err() {
                left.push(to.clone());
            } else if !is_draft(from) {
                count += 1;
            }
        }
        drop(file);
        let _ = std::fs::remove_file(entry.path());
    }
    (count, left)
}

fn is_draft(path: &Path) -> bool {
    path.extension().is_none() && path.to_string_lossy().ends_with("-rename")
}

/// Làm lần lượt từng bước; một bước hỏng thì trả lại mọi bước trước.
fn run(steps: &[(PathBuf, PathBuf)], journals: Option<&Path>) -> Result<()> {
    let mut journal = Journal::start(journals, steps);
    let mut reach = |step: usize| {
        if let Some(journal) = &mut journal {
            journal.reach(step);
        }
    };
    for (index, (from, to)) in steps.iter().enumerate() {
        reach(index);
        // `rename` của hệ thống đè lên file có sẵn mà không hỏi, nên nhìn lại ngay trước khi đổi.
        let result = if to.symlink_metadata().is_ok() { Err(anyhow!("{}", to.display())) } else { std::fs::rename(from, to).map_err(|e| anyhow!("{}: {e}", from.display())) };
        if let Err(error) = result {
            for (index, (from, to)) in steps[..index].iter().enumerate().rev() {
                reach(index);
                let _ = std::fs::rename(to, from);
            }
            return Err(error).with_context(|| tr("Nothing was renamed", "Chưa đổi tên mục nào").to_owned());
        }
    }
    Ok(())
}

/// Đổi tên tất cả hoặc không đổi gì. Đi qua tên tạm để hai file đổi chéo tên cho nhau được, và làm từ thư mục sâu nhất
/// lên để đường dẫn của mục bên trong vẫn đúng.
pub fn apply(items: &[&Item], names: &[String]) -> Result<Done> {
    if let Some((index, reason)) = problems(items, names).first() {
        bail!("{}: {reason}", names[*index]);
    }
    let mut changes: Vec<(&PathBuf, &String)> = items.iter().map(|i| &i.path).zip(names).filter(|(path, name)| path.file_name().is_some_and(|n| n.to_string_lossy() != name.as_str())).collect();
    let depth = |path: &Path| path.components().count();
    changes.sort_by_key(|(path, _)| std::cmp::Reverse(depth(path)));
    let mut steps = Vec::with_capacity(changes.len() * 2);
    for level in changes.chunk_by(|a, b| depth(a.0) == depth(b.0)) {
        let drafts: Vec<PathBuf> = level.iter().map(|(path, _)| path.with_file_name(fc_engine::platform::temporary_file("rename").file_name().unwrap_or_default())).collect();
        steps.extend(level.iter().zip(&drafts).map(|((path, _), draft)| ((*path).clone(), draft.clone())));
        steps.extend(level.iter().zip(drafts).map(|((path, name), draft)| (draft, path.with_file_name(name))));
    }
    run(&steps, journals().as_deref())?;
    // Thư mục cha cũng có thể vừa đổi tên.
    let new_names: HashMap<&Path, &String> = changes.iter().map(|(path, name)| (path.as_path(), *name)).collect();
    let moved = |path: &Path| {
        let mut parts: Vec<std::ffi::OsString> = Vec::new();
        let mut at = Some(path);
        while let Some(current) = at {
            let Some(name) = current.file_name() else { break };
            parts.push(new_names.get(current).map_or_else(|| name.to_owned(), |n| (*n).into()));
            at = current.parent();
        }
        let root = path.ancestors().last().unwrap_or(Path::new(""));
        parts.into_iter().rev().fold(root.to_owned(), |path, part| path.join(part))
    };
    Ok(Done { count: changes.len(), paths: items.iter().map(|i| moved(&i.path)).collect(), steps })
}

/// Trả lại tên cũ cho mọi mục của lần đổi tên này.
pub fn undo(done: &Done) -> Result<()> {
    run(&done.steps.iter().rev().map(|(from, to)| (to.clone(), from.clone())).collect::<Vec<_>>(), journals().as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{contents, tree};

    fn names(rule: Rule, files: &[&str]) -> Vec<String> {
        let items: Vec<Item> = files.iter().map(|f| Item::new(Path::new("Ảnh Tết").join(f))).collect();
        plan(&items.iter().collect::<Vec<_>>(), &rule).unwrap()
    }

    fn rename(paths: &[PathBuf], names: &[String]) -> Result<Done> {
        let items: Vec<Item> = paths.iter().cloned().map(Item::new).collect();
        apply(&items.iter().collect::<Vec<_>>(), names)
    }

    #[test]
    fn masks() {
        let rule = |name: &str| Rule { name: name.into(), ..Rule::default() };
        assert_eq!(names(rule("[P] [C]"), &["a.jpg", "b.tar.gz", "README"]), ["Ảnh Tết 01.jpg", "Ảnh Tết 02.gz", "Ảnh Tết 03"]);
        assert_eq!(names(rule("[N2-3]-[N4-]"), &["abcdef.x"]), ["bc-def.x"]);
        assert_eq!(names(rule("[N] [khác] [dở"), &["a.x"]), ["a [khác] [dở.x"]);
        let counted = Rule { name: "x[C]".into(), start: 10, step: 5, digits: 3, ..Rule::default() };
        assert_eq!(names(counted, &["a", "b"]), ["x010", "x015"]);
        let replaced = Rule { search: "img_| ".into(), replacement: "Ảnh |_".into(), ..Rule::default() };
        assert_eq!(names(replaced.clone(), &["IMG_1 2.JPG"]), ["Ảnh_1_2.JPG"]);
        assert_eq!(names(Rule { match_case: true, ..replaced }, &["IMG_1 2.JPG"]), ["IMG_1_2.JPG"]);
        let case = |case| names(Rule { case, part: Part::Both, ..Rule::default() }, &["ĐƯỜNG đi. VỀ nhà.JPG"]).remove(0);
        assert_eq!(
            [Case::Lower, Case::Title, Case::Sentence, Case::Plain].map(case),
            ["đường đi. về nhà.jpg", "Đường Đi. Về Nhà.JPG", "Đường đi. Về nhà.JPG", "DUONG di. VE nha.JPG"]
        );
    }

    #[test]
    fn expressions() {
        let rule = |search: &str, replacement: &str| Rule { search: search.into(), replacement: replacement.into(), regex: true, ..Rule::default() };
        assert_eq!(names(rule(r"^(.+) - (.+)$", "$2 ($1)"), &["Sơn Tùng - Lạc Trôi.mp3", "x.mp3"]), ["Lạc Trôi (Sơn Tùng).mp3", "x.mp3"]);
        // "$12" khi chỉ có một nhóm; "$$" là dấu đô la; nhóm không có thì để nguyên chữ.
        assert_eq!(names(rule(r"(\d)a", "$12$$$7"), &["5a"]), ["52$$7"]);
        // Chỉ đếm những tên có chỗ khớp.
        assert_eq!(names(rule("img", "${start=7,increment=2,padding=3}_"), &["img1", "b", "img2", "img3"]), ["007_1", "b", "009_2", "011_3"]);
        assert_eq!(names(rule("x(?=y)", "-"), &["xx xy"]), ["xx -y"]);
        let first = Rule { all: false, ..rule("a", "b") };
        assert_eq!(names(first, &["aaa.a"]), ["baa.a"]);
        let part = |part| names(Rule { part, ..rule("a", "b") }, &["aa.a"]).remove(0);
        assert_eq!([Part::Name, Part::Extension, Part::Both].map(part), ["bb.a", "aa.b", "bb.b"]);
        let bad = Rule { search: "(".into(), regex: true, ..Rule::default() };
        assert!(plan(&[], &bad).is_err());
        // Khớp với chuỗi rỗng không được lặp mãi.
        assert_eq!(names(rule("z*", "-"), &["ab"]), ["-a-b-"]);
        // Không phải biểu thức thì mọi dấu đều là chữ thường.
        let plain = Rule { search: "(1)".into(), replacement: "$1".into(), ..Rule::default() };
        assert_eq!(names(plain, &["a (1).x"]), ["a $1.x"]);
    }

    #[test]
    fn dates_and_random_text() {
        let moment = [2026, 3, 7, 15, 4, 9, 87];
        let text = |codes: &[&str]| codes.iter().map(|c| date_text(moment, c)).collect::<Vec<_>>().join(" ");
        assert_eq!(text(&["YYYY", "YY", "Y", "MM", "M", "DD", "D", "HH", "H", "hh", "h", "TT", "tt", "mm", "m", "ss", "s", "fff", "ff", "f"]), "2026 26 6 03 3 07 7 03 3 15 15 PM pm 04 4 09 9 087 08 0");
        assert_eq!(date_text([2026, 3, 7, 0, 0, 0, 0], "HH"), "12");
        assert!(!date_text(moment, "MMMM").is_empty() && !date_text(moment, "DDD").is_empty());
        let date = |code| Piece::Date(code);
        assert_eq!(read("$YYYY-$MM$DD", 0), [date("YYYY"), Piece::Text("-".into()), date("MM"), date("DD")]);

        let folder = tree(&["a.txt"]);
        let item = Item::new(folder.path().join("a.txt"));
        let year = local_time(SystemTime::now())[0];
        let rule = Rule { name: "$YYYY ${rstringalnum=9} ${rstringdigit=4} ${ruuidv4} ${}".into(), ..Rule::default() };
        let name = plan(&[&item], &rule).unwrap().remove(0);
        let words: Vec<&str> = name.trim_end_matches(".txt").split(' ').collect();
        assert_eq!((words[0].to_owned(), words[1].len(), words[2].len(), words[3].len(), words[4]), (year.to_string(), 9, 4, 36, "0"));
        assert!(words[2].bytes().all(|b| b.is_ascii_digit()) && words[3].as_bytes()[14] == b'4');
    }

    #[test]
    fn names_can_be_swapped_and_restored() {
        let folder = tree(&["1.txt", "2.txt", "3.txt"]);
        let before = contents(folder.path());
        let paths: Vec<PathBuf> = ["1.txt", "2.txt"].iter().map(|n| folder.path().join(n)).collect();
        let done = rename(&paths, &["2.txt".into(), "1.txt".into()]).unwrap();
        assert_eq!(contents(folder.path()), ["1.txt=2.txt", "2.txt=1.txt", "3.txt=3.txt"]);
        undo(&done).unwrap();
        assert_eq!(contents(folder.path()), before);
    }

    #[test]
    fn folders_are_renamed_with_their_contents() {
        let folder = tree(&["a/a/a.txt", "a/b.txt", "c/"]);
        let before = contents(folder.path());
        let items = collect(&[folder.path().join("a"), folder.path().join("a").join("b.txt")], true);
        assert_eq!(items.len(), 4);
        let items: Vec<&Item> = items.iter().collect();
        let names = plan(&items, &Rule { search: "a".into(), replacement: "x".into(), ..Rule::default() }).unwrap();
        let done = apply(&items, &names).unwrap();
        assert_eq!(contents(folder.path()), ["c/", "x/", "x/b.txt=a/b.txt", "x/x/", "x/x/x.txt=a/a/a.txt"]);
        assert!(done.count == 3 && done.paths.iter().all(|p| p.exists()), "{done:?}");
        undo(&done).unwrap();
        assert_eq!(contents(folder.path()), before);
        assert_eq!(collect(&[folder.path().join("a")], false).len(), 1);
    }

    #[test]
    fn trouble_changes_nothing() {
        let folder = tree(&["1.txt", "2.txt", "3.txt"]);
        let before = contents(folder.path());
        let paths: Vec<PathBuf> = ["1.txt", "2.txt"].iter().map(|n| folder.path().join(n)).collect();
        // Hai tên chỉ khác hoa thường thì vướng nhau trên Windows và macOS, còn trên ổ của Linux thì được.
        let twins = if folds_case(folder.path()) { ["x.txt", "X.txt"] } else { ["x.txt", "x.txt"] };
        for names in [["3.txt", "x.txt"], twins, ["a/b", "c"], ["y.txt", " "]] {
            assert!(rename(&paths, &names.map(String::from)).is_err(), "{names:?}");
            assert_eq!(contents(folder.path()), before);
        }
        // File thứ hai biến mất giữa chừng: file thứ nhất phải về tên cũ.
        std::fs::remove_file(&paths[1]).unwrap();
        assert!(rename(&paths, &["a.txt".into(), "b.txt".into()]).is_err());
        assert_eq!(contents(folder.path()), ["1.txt=1.txt", "3.txt=3.txt"]);
        // Hoàn tác khi tên cũ đã có file khác chiếm thì không đè lên nó.
        let done = rename(&paths[..1], &["a.txt".into()]).unwrap();
        std::fs::write(&paths[0], "khác").unwrap();
        assert!(undo(&done).is_err());
        assert_eq!(contents(folder.path()), ["1.txt=khác", "3.txt=3.txt", "a.txt=1.txt"]);
    }

    /// Tắt ngang ở bất kỳ bước nào, kể cả giữa lúc đang trả lại, thì lần sau mọi file đều về tên cũ.
    #[test]
    fn an_interrupted_rename_is_put_back() {
        let steps = |root: &Path| -> Steps { [("1", "d1-rename"), ("2", "d2-rename"), ("d1-rename", "2"), ("d2-rename", "1")].map(|(a, b)| (root.join(a), root.join(b))).into() };
        for (reached, done) in [(None, 0), (Some(0), 0), (Some(0), 1), (Some(1), 1), (Some(1), 2), (Some(2), 2), (Some(2), 3), (Some(3), 3), (Some(3), 4)] {
            let folder = tree(&["f/1", "f/2", "j/"]);
            let (root, journals) = (folder.path().join("f"), folder.path().join("j"));
            let before = contents(&root);
            let steps = steps(&root);
            let mut journal = Journal::start(Some(&journals), &steps).unwrap();
            // Đang chạy thì cửa sổ khác không được đụng vào.
            assert_eq!(recover_in(&journals), (0, Vec::new()));
            (0..=reached.unwrap_or(0)).filter(|_| reached.is_some()).for_each(|step| journal.reach(step));
            for (from, to) in &steps[..done] {
                std::fs::rename(from, to).unwrap();
            }
            let text = { use std::io::Seek; journal.file.rewind().unwrap(); let mut text = String::new(); journal.file.read_to_string(&mut text).unwrap(); text };
            let path = journal.path.clone();
            drop(journal);
            std::fs::write(path, text).unwrap();
            let (_, left) = recover_in(&journals);
            assert!(left.is_empty() && contents(&root) == before, "{reached:?} {done}");
            assert_eq!(std::fs::read_dir(&journals).unwrap().count(), 0);
        }
        let folder = tree(&["a", "j/"]);
        run(&[(folder.path().join("a"), folder.path().join("b"))], Some(&folder.path().join("j"))).unwrap();
        assert_eq!(contents(folder.path()), ["b=a", "j/"]);
    }
}
