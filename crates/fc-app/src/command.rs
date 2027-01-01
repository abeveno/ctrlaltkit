//! Tìm việc cần làm từ câu người dùng gõ: "nén 8mb", "xoa nen", "sang mp3", "dịch tiếng Nhật".
//!
//! Không dùng AI: bỏ dấu, tách từ rồi chấm điểm theo tên, từ đồng nghĩa và thói quen dùng.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use fc_model::tools::{self, Selection, Tool};
use fc_model::{Settings, lang::tr};
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

/// Việc sẽ làm khi chọn một dòng.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Tool(&'static Tool),
    /// Tên lưu trong thiết lập.
    Recipe(String),
    /// Tên đầy đủ của preset.
    Preset(String),
    App(&'static App),
}

/// Việc của chính ứng dụng: mở cửa sổ, chụp, quay.
#[derive(Debug, PartialEq)]
pub struct App {
    pub arguments: &'static [&'static str],
    words: &'static str,
    takes: Takes,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Takes {
    /// Không cần file.
    Nothing,
    /// Đưa các file đang chọn vào nếu có.
    Anything,
    Pictures,
    Media,
}

impl App {
    pub fn takes_files(&self) -> bool {
        self.takes != Takes::Nothing
    }

    fn title(&self) -> &'static str {
        match self.arguments {
            ["--capture-now", "region"] => tr("Capture a region", "Chụp một vùng màn hình"),
            ["--capture-now", "full-screen"] => tr("Capture the full screen", "Chụp toàn màn hình"),
            ["--capture-now", "scrolling"] => tr("Capture a scrolling window", "Chụp cửa sổ cuộn"),
            ["--capture-now", "text"] => tr("Capture text (OCR)", "Chụp lấy chữ (OCR)"),
            ["--capture-now", "color-picker"] => tr("Color picker", "Lấy màu"),
            ["--capture-now", "ruler"] => tr("Ruler", "Thước đo"),
            ["--recorder"] => tr("Screen recorder", "Quay màn hình"),
            ["--view"] => tr("Viewer", "Trình xem"),
            ["--files"] => tr("File manager", "Quản lý file"),
            ["--edit"] => tr("Edit the picture", "Chỉnh sửa ảnh"),
            ["--cut"] => tr("Cut without re-encoding", "Cắt không nén lại"),
            ["--merge"] => tr("Merge without re-encoding", "Ghép không nén lại"),
            ["--open"] => tr("Open in the main window", "Mở trong cửa sổ chính"),
            ["--recipes"] => tr("Make or edit recipes", "Tạo, sửa quy trình"),
            ["--watch-folders"] => tr("Watched folders", "Thư mục tự làm việc"),
            ["--components"] => tr("AI models to download or remove", "Tải, xoá mô hình AI"),
            ["--default-apps"] => tr("Default apps", "Mở mặc định"),
            ["--capture-settings"] => tr("Capture settings", "Cài đặt chụp màn hình"),
            _ => tr("Settings", "Cài đặt"),
        }
    }
}

const fn app(arguments: &'static [&'static str], takes: Takes, words: &'static str) -> App {
    App { arguments, words, takes }
}

const APPS: &[App] = &[
    app(&["--capture-now", "region"], Takes::Nothing, "chup man hinh anh vung screenshot region capture"),
    app(&["--recorder"], Takes::Nothing, "quay phim man hinh record video"),
    app(&["--capture-now", "text"], Takes::Nothing, "ocr chu copy lay chup text"),
    app(&["--capture-now", "full-screen"], Takes::Nothing, "chup toan man hinh screenshot"),
    app(&["--capture-now", "scrolling"], Takes::Nothing, "chup cuon trang web dai screenshot scroll"),
    app(&["--capture-now", "color-picker"], Takes::Nothing, "ma mau hut mau color hex rgb"),
    app(&["--capture-now", "ruler"], Takes::Nothing, "thuoc do kich thuoc measure"),
    app(&["--view"], Takes::Anything, "xem mo anh view open picture"),
    app(&["--edit"], Takes::Pictures, "sua anh ve chu mui ten edit annotate"),
    app(&["--cut"], Takes::Media, "cat video doan trim lossless"),
    app(&["--merge"], Takes::Media, "ghep noi video join lossless"),
    app(&["--open"], Takes::Anything, "chuyen doi convert"),
    app(&["--files"], Takes::Nothing, "hai cua so thu muc total commander explorer"),
    app(&["--recipes"], Takes::Nothing, "quy trinh tu dong workflow"),
    app(&["--watch-folders"], Takes::Nothing, "tu dong thu muc theo doi hot folder automation"),
    app(&["--components"], Takes::Nothing, "thanh phan mo hinh tai ai download"),
    app(&["--default-apps"], Takes::Nothing, "bam dup mac dinh"),
    app(&["--capture-settings"], Takes::Nothing, "phim tat thanh cong cu chup hotkey"),
    app(&["--settings"], Takes::Nothing, "cai dat thiet lap preset options"),
];

/// Từ người ta hay gõ mà tên công cụ không có. Viết không dấu, chữ thường.
const WORDS: &[(&str, &str)] = &[
    ("crop-ratio", "cat anh vuong crop square khung ti le ty le"),
    ("add-logo", "dong dau watermark chen logo ban quyen"),
    ("compress-image", "nen giam dung luong anh hinh nhe shrink reduce smaller"),
    ("remove-background", "xoa nen xoa phong tach nen anh trong suot transparent cutout"),
    ("upscale", "phong to lam net nang cap anh mo enlarge sharpen"),
    ("erase-object", "xoa nguoi xoa chu xoa logo tay remove object"),
    ("ocr", "chu copy text nhan dien scan doc chu"),
    ("strip-metadata", "metadata vi tri rieng tu privacy location"),
    ("extract-audio", "tach nhac lay nhac lay tieng audio am thanh sound"),
    ("subtitles", "phu de caption srt vtt sub"),
    ("burn-subtitles", "chen phu de dinh phu de hardsub caption sub"),
    ("translate", "dich phu de translate sub srt"),
    ("dub", "long tieng thuyet minh voice over"),
    ("transcribe", "go bang chep loi ghi am thanh chu speech text stt"),
    ("vocals", "karaoke beat tach giong loi nhac"),
    ("cut-silence", "cat im lang bo khoang trong silence"),
    ("vertical", "video doc tiktok reels shorts 9:16 portrait"),
    ("loudness", "am luong to nho chuan volume normalize"),
    ("thumbnails", "khung hinh anh tu video frame screenshot"),
    ("compress-video", "nen giam dung luong video nhe shrink reduce smaller"),
    ("denoise", "loc on tap am noise"),
    ("pdf-merge", "gop ghep noi pdf join combine"),
    ("pdf-split", "tach chia trang pdf extract pages"),
    ("pdf-compress", "nen giam dung luong pdf nhe shrink reduce smaller"),
    ("spelling", "chinh ta loi spell"),
    ("read-aloud", "doc giong noi tts speech"),
    ("audiobook", "sach noi doc giong ai tts m4b"),
    ("table-merge", "gop ghep excel bang csv combine"),
    ("table-dedupe", "trung lap excel bang csv duplicate"),
    ("table-split", "tach chia excel bang csv"),
    ("table-chart", "bieu do do thi excel bang chart graph"),
    ("unpack", "giai nen bung unzip extract"),
    ("extract", "giai nen bung unzip mat khau password"),
    ("archive-test", "kiem tra hong loi check"),
    ("duplicates", "trung lap duplicate"),
    ("disk-usage", "o dia day dung luong nang space"),
    ("organize", "sap xep don dep sort clean"),
    ("drive-link", "google drive link chia se share upload"),
    ("compress", "nen zip 7z rar archive"),
    ("lock", "khoa mat khau ma hoa encrypt password"),
    ("compare", "so sanh khac nhau diff"),
    ("qr", "ma qr code"),
];

/// Từ nối, bỏ qua được khi không khớp với gì.
const FILLER: &[&str] = &["sang", "thanh", "ra", "qua", "file", "cho", "vao", "to", "into", "the", "a", "in", "va", "and", "bang", "voi", "cua", "giup", "hay", "toi", "duoi", "under", "con", "ve"];

const LANGUAGES: &[(&str, &str)] = &[
    ("tieng viet", "vi"), ("vietnamese", "vi"), ("tieng anh", "en"), ("english", "en"), ("tieng nhat", "ja"), ("japanese", "ja"), ("tieng han", "ko"), ("korean", "ko"),
    ("tieng trung", "zh"), ("tieng hoa", "zh"), ("chinese", "zh"), ("tieng phap", "fr"), ("french", "fr"), ("tieng duc", "de"), ("german", "de"),
    ("tieng tay ban nha", "es"), ("spanish", "es"), ("tieng indonesia", "id"), ("indonesian", "id"), ("tieng thai", "th"), ("thai", "th"), ("tieng nga", "ru"), ("russian", "ru"),
    ("tieng bo dao nha", "pt"), ("portuguese", "pt"), ("tieng y", "it"), ("italian", "it"), ("tieng an do", "hi"), ("hindi", "hi"),
];

/// Chữ thường, không dấu: "Xoá Nền" thành "xoa nen".
pub fn fold(text: &str) -> String {
    let plain = text.to_lowercase().nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect::<String>();
    // Chữ Hàn bị tách rời từng nét thì ghép lại.
    plain.replace('đ', "d").nfc().collect()
}

fn words(text: &str) -> Vec<String> {
    fold(text).split(|c: char| !(c.is_alphanumeric() || c == ':')).map(|w| w.trim_matches(':')).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// Con số, tỉ lệ và ngôn ngữ nhận ra trong câu.
#[derive(Debug, Default, PartialEq)]
struct Hints {
    kilobytes: Option<f64>,
    ratio: Option<String>,
    height: Option<&'static str>,
    scale: Option<&'static str>,
    language: Option<&'static str>,
}

/// Câu đã phân tích.
#[derive(Debug, Default)]
pub struct Query {
    words: Vec<String>,
    whole: String,
    hints: Hints,
}

impl Query {
    pub fn new(text: &str) -> Query {
        let mut folded = format!(" {} ", fold(text).split_whitespace().collect::<Vec<_>>().join(" "));
        let mut hints = Hints::default();
        for (name, code) in LANGUAGES {
            let name = format!(" {name} ");
            if hints.language.is_none() && folded.contains(&name) {
                hints.language = Some(code);
                folded = folded.replacen(&name, " ", 1);
            }
        }
        // "8 mb" viết rời thì nối lại.
        for unit in ["kb", "mb", "gb"] {
            folded = folded.replace(&format!(" {unit} "), &format!("{unit} "));
        }
        let mut rest = Vec::new();
        for word in folded.split_whitespace() {
            if !hints.take(word) {
                rest.extend(words(word));
            }
        }
        Query { whole: rest.join(" "), words: rest, hints }
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.hints == Hints::default()
    }
}

impl Hints {
    fn take(&mut self, word: &str) -> bool {
        for (unit, times) in [("kb", 1.0), ("mb", 1000.0), ("gb", 1e6), ("k", 1.0), ("m", 1000.0), ("g", 1e6)] {
            if let Some(number) = word.strip_suffix(unit).and_then(|n| n.replace(',', ".").parse::<f64>().ok()).filter(|n| *n > 0.0 && n.is_finite()) {
                self.kilobytes = Some(number * times);
                return true;
            }
        }
        if let Some((a, b)) = word.split_once(':') {
            if a.parse::<u32>().is_ok_and(|n| n > 0) && b.parse::<u32>().is_ok_and(|n| n > 0) {
                self.ratio = Some(word.to_owned());
                return true;
            }
        }
        self.height = self.height.or(match word {
            "480p" => Some("480"),
            "720p" => Some("720"),
            "1080p" => Some("1080"),
            _ => None,
        });
        self.scale = self.scale.or(match word {
            "2x" | "x2" => Some("2"),
            "3x" | "x3" => Some("3"),
            "4x" | "x4" => Some("4"),
            _ => None,
        });
        word.ends_with('p') && self.height.is_some_and(|h| word.starts_with(h)) || word.contains('x') && self.scale.is_some_and(|s| word.trim_matches('x') == s)
    }

    /// Lựa chọn điền sẵn cho một công cụ. Rỗng khi công cụ không dùng tới điều nào.
    fn options(&self, tool: &str, words: &[String]) -> Vec<(&'static str, String)> {
        let mut options = Vec::new();
        let size = |from: f64, to: f64, value: f64| (from..=to).contains(&value).then(|| (value * 100.0).round() / 100.0).map(|v| v.to_string());
        match tool {
            "compress-image" => options.extend(self.kilobytes.and_then(|k| size(5.0, 100_000.0, k)).map(|v| ("size", v))),
            "compress-video" => {
                options.extend(self.kilobytes.and_then(|k| size(1.0, 4000.0, k / 1000.0)).map(|v| ("size", v)));
                options.extend(self.height.map(|h| ("height", h.to_owned())));
            }
            "crop-ratio" => {
                if let Some(ratio) = &self.ratio {
                    if ["1:1", "4:5", "9:16", "16:9", "3:4", "4:3", "2:3", "3:2"].contains(&ratio.as_str()) {
                        options.push(("ratio", ratio.clone()));
                    } else {
                        options.extend([("ratio", "custom".to_owned()), ("custom", ratio.clone())]);
                    }
                }
            }
            "vertical" => options.extend(self.ratio.clone().filter(|r| ["9:16", "4:5", "1:1"].contains(&r.as_str())).map(|r| ("ratio", r))),
            "proxy" => options.extend(self.height.filter(|h| *h != "480").map(|h| ("height", h.to_owned()))),
            "upscale" => options.extend(self.scale.map(|s| ("scale", s.to_owned()))),
            "translate" => options.extend(self.language.map(|l| ("to", l.to_owned()))),
            "dub" => options.extend(self.language.and_then(|l| ["vi", "en", "es", "fr", "hi", "it", "pt", "zh"].contains(&l).then(|| ("to", if l == "en" { "en-us".to_owned() } else { l.to_owned() })))),
            "subtitles" | "transcribe" => options.extend(self.language.filter(|l| *l != "hi").map(|l| ("language", l.to_owned()))),
            "extract-audio" => options.extend(words.iter().find(|w| ["mp3", "m4a", "wav", "flac"].contains(&w.as_str())).map(|w| ("format", w.clone()))),
            _ => {}
        }
        options
    }
}

/// Một dòng trong danh sách.
#[derive(Clone, Debug)]
pub struct Entry {
    pub target: Target,
    pub title: String,
    /// Điền sẵn vào cửa sổ công cụ.
    pub options: Vec<(&'static str, String)>,
    name: Vec<String>,
    words: Vec<String>,
}

impl Entry {
    fn new(target: Target, title: String, names: &[&str], more: &str) -> Entry {
        let mut name = words(&title);
        names.iter().for_each(|n| name.extend(words(n)));
        Entry { target, title, options: Vec::new(), name, words: words(more) }
    }

    /// Mã để nhớ thói quen dùng.
    pub fn key(&self) -> String {
        match &self.target {
            Target::Tool(tool) => format!("tool:{}", tool.id),
            Target::Recipe(name) => format!("recipe:{name}"),
            Target::Preset(name) => format!("preset:{name}"),
            Target::App(app) => format!("app:{}", app.arguments.join(" ")),
        }
    }

    pub fn kind(&self) -> &'static str {
        match self.target {
            Target::Tool(_) => tr("Tool", "Công cụ"),
            Target::Recipe(_) => tr("Recipe", "Quy trình"),
            Target::Preset(_) => tr("Convert", "Chuyển đổi"),
            Target::App(_) => "Ctrl-Alt-Kit",
        }
    }

    /// Phần đã hiểu từ câu gõ, như "8 MB" hay "9:16", để người dùng thấy trước khi bấm.
    pub fn detail(&self) -> String {
        let show = |(key, value): &(&str, String)| match (&self.target, *key) {
            (Target::Tool(tool), "size") => Some(format!("{value} {}", if tool.id == "compress-video" { "MB" } else { "KB" })),
            (_, "ratio") if value == "custom" => None,
            (_, "height") => Some(format!("{value}p")),
            (_, "scale") => Some(format!("{value}x")),
            (_, "to" | "language") => Some(fc_tools::language_name(value)),
            (_, "format") => Some(value.to_uppercase()),
            _ => Some(value.clone()),
        };
        self.options.iter().filter_map(show).collect::<Vec<_>>().join(" · ")
    }
}

/// Mọi việc làm được với vùng chọn. Không chọn gì thì chỉ có việc của ứng dụng.
pub fn entries(selection: &Selection, settings: &Settings) -> Vec<Entry> {
    let mut list = Vec::new();
    if selection.files + selection.folders > 0 {
        let (special, general) = tools::matching(selection);
        let pinned: Vec<_> = settings.pinned_tools().filter(|t| t.accepts(selection)).collect();
        let rest = special.into_iter().chain(general).filter(|t| !pinned.contains(t)).collect::<Vec<_>>();
        let tool = |t: &'static Tool| {
            let more = WORDS.iter().find(|(id, _)| *id == t.id).map_or("", |(_, words)| words);
            Entry::new(Target::Tool(t), t.title().to_owned(), &[t.english, t.vietnamese], more)
        };
        list.extend(pinned.iter().copied().map(tool));
        list.extend(settings.recipes.iter().filter(|r| r.accepts(selection)).map(|r| Entry::new(Target::Recipe(r.name.clone()), r.title().to_owned(), &[&r.name], "quy trinh recipe")));
        list.extend(rest.into_iter().map(tool));
        if selection.folders == 0 {
            let presets = settings.presets.iter().filter(|p| selection.extensions.iter().all(|e| p.input_types.contains(e)));
            list.extend(presets.map(|p| Entry::new(Target::Preset(p.full_name()), p.full_name(), &[], &format!("chuyen doi convert {}", p.output().name()))));
        }
    }
    let fits = |takes: Takes| match takes {
        Takes::Nothing | Takes::Anything => true,
        // Không chọn gì thì cửa sổ đó tự hỏi file.
        _ if selection.files + selection.folders == 0 => true,
        Takes::Pictures => selection.folders == 0 && tools::find("crop-ratio").is_some_and(|t| t.accepts(selection)),
        Takes::Media => selection.folders == 0 && fc_model::menu::can_cut(&selection.extensions),
    };
    let here = |a: &App| cfg!(windows) || !matches!(a.arguments[0], "--capture-now" | "--recorder" | "--capture-settings" | "--default-apps" | "--watch-folders");
    list.extend(APPS.iter().filter(|a| here(a) && fits(a.takes)).map(|a| Entry::new(Target::App(a), a.title().to_owned(), &[], a.words)));
    list
}

/// Sai khác nhiều nhất một chữ: thừa, thiếu, hoặc gõ nhầm.
fn nearly(a: &[char], b: &[char]) -> bool {
    let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
    if long.len() - short.len() > 1 {
        return false;
    }
    let same = short.iter().zip(long).take_while(|(x, y)| x == y).count();
    if short.len() == long.len() { short.get(same + 1..).unwrap_or_default() == long.get(same + 1..).unwrap_or_default() } else { short[same..] == long[same + 1..] }
}

/// Điểm của một từ gõ vào với một từ của tên.
/// `exact`: từ gõ vào có thật trong danh sách nên không đoán là gõ sai ("webp" không phải "web").
fn closeness(typed: &str, word: &str, exact: bool) -> f32 {
    if typed == word {
        return 10.0;
    }
    let length = typed.chars().count();
    if word.starts_with(typed) {
        // Mới gõ một chữ thì chỉ là gợi ý mờ nhạt.
        return if length == 1 { 3.0 } else { 7.0 };
    }
    if length >= 3 && word.contains(typed) {
        return 4.0;
    }
    if !exact && length >= 4 && nearly(&typed.chars().collect::<Vec<_>>(), &word.chars().collect::<Vec<_>>()) {
        return 3.0;
    }
    0.0
}

/// Điểm của cả câu, và số từ không khớp với gì.
fn score(entry: &Entry, query: &Query, known: &[bool]) -> (f32, usize) {
    let (mut total, mut counted, mut missed) = (0.0, 0, 0);
    for (word, &exact) in query.words.iter().zip(known) {
        let name = entry.name.iter().map(|w| closeness(word, w, exact)).fold(0.0, f32::max);
        let other = entry.words.iter().map(|w| closeness(word, w, exact)).fold(0.0, f32::max) * 0.85;
        let best = name.max(other);
        if best == 0.0 && FILLER.contains(&word.as_str()) {
            continue;
        }
        counted += 1;
        missed += (best == 0.0) as usize;
        total += best;
    }
    let mut score = if counted == 0 { 0.0 } else { total / counted as f32 };
    if query.words.len() > 1 && missed == 0 {
        // Gõ đúng cả cụm thì hơn hẳn việc trùng vài từ rời.
        let near = |list: &[String]| list.join(" ").contains(&query.whole);
        score += if near(&entry.name) { 5.0 } else if near(&entry.words) { 4.0 } else { 0.0 };
    }
    // Chỉ gõ tên một định dạng ("pdf", "sang mp3") là muốn chuyển sang nó.
    if counted == 1 && matches!(entry.target, Target::Preset(_)) && entry.words.last().is_some_and(|format| query.words.contains(format)) {
        score += 3.0;
    }
    (score, missed)
}

/// Lọc và xếp các việc theo câu gõ. Chưa gõ gì thì việc hay dùng đứng đầu.
/// `chosen`: người dùng đang chọn file, chứ không phải tình cờ có gì đó trong clipboard.
pub fn search(entries: &[Entry], text: &str, habits: &Habits, kind: &str, chosen: bool) -> Vec<Entry> {
    let query = Query::new(text);
    let known: Vec<bool> = query.words.iter().map(|word| entries.iter().any(|e| e.name.contains(word) || e.words.contains(word))).collect();
    let mut found: Vec<(f32, usize, Entry)> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let habit = habits.weight(kind, &entry.key());
        let app = matches!(entry.target, Target::App(_));
        if query.is_empty() {
            // Việc đã dùng với loại file này lên trước, còn lại giữ thứ tự của menu chuột phải.
            if !(chosen && app && habit == 0.0) {
                found.push((if app && !chosen { habit + 0.1 } else { habit }, 0, entry.clone()));
            }
            continue;
        }
        let options = if let Target::Tool(tool) = entry.target { query.hints.options(tool.id, &query.words) } else { Vec::new() };
        let (mut points, missed) = score(entry, &query, &known);
        let hinted = options.iter().any(|(key, _)| *key != "format");
        if points == 0.0 && !hinted {
            continue;
        }
        if hinted {
            points += 6.0;
            // "phụ đề tiếng Anh" thường là muốn dịch, không phải báo rằng video nói tiếng Anh.
            if options.iter().any(|(key, _)| *key == "to") {
                points += 1.0;
            }
        }
        // "sang mp3" với video: lấy tiếng ra, ngang hàng với việc chuyển đổi.
        if options.iter().any(|(key, _)| *key == "format") {
            points += 3.0;
        }
        points += (1.0 + habit).ln().min(3.0);
        if chosen && app {
            points -= 2.0;
        }
        // Thứ tự trong danh sách chỉ dùng để phân định khi bằng điểm.
        points -= index as f32 * 0.001;
        found.push((points, missed, Entry { options, ..entry.clone() }));
    }
    // Có việc khớp trọn câu thì bỏ những việc chỉ khớp một phần.
    let fewest = found.iter().map(|(_, missed, _)| *missed).min().unwrap_or(0);
    found.retain(|(_, missed, _)| *missed == fewest);
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found.into_iter().map(|(_, _, entry)| entry).collect()
}

/// Nhóm dùng để nhớ thói quen: việc hay làm với ảnh khác việc hay làm với video.
pub fn kind_of(selection: &Selection) -> String {
    match selection.extensions.first() {
        Some(first) if selection.files > 0 => first.clone(),
        _ if selection.folders > 0 => "folder".into(),
        _ => String::new(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
struct Use {
    times: u32,
    /// Giây tính từ 1970.
    last: u64,
}

/// Số lần dùng từng việc với từng loại file, lưu ở `Commands.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Habits(BTreeMap<String, BTreeMap<String, Use>>);

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Habits {
    fn path() -> Option<PathBuf> {
        Some(fc_model::settings::user_settings_path()?.with_file_name("Commands.json"))
    }

    pub fn load() -> Habits {
        Habits::path().and_then(|p| std::fs::read(p).ok()).and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
    }

    fn weight(&self, kind: &str, key: &str) -> f32 {
        let Some(used) = self.0.get(kind).and_then(|k| k.get(key)) else { return 0.0 };
        let days = now().saturating_sub(used.last) / 86400;
        used.times as f32 * if days < 4 { 4.0 } else if days < 15 { 2.0 } else if days < 61 { 1.0 } else { 0.5 }
    }

    pub fn add(&mut self, kind: &str, key: &str) {
        let used = self.0.entry(kind.to_owned()).or_default().entry(key.to_owned()).or_default();
        *used = Use { times: used.times.saturating_add(1), last: now() };
    }

    /// Ghi thêm một lần dùng. Không ghi được thì thôi.
    pub fn remember(kind: &str, key: &str) {
        let mut habits = Habits::load();
        habits.add(kind, key);
        let Some(path) = Habits::path() else { return };
        if let Ok(text) = serde_json::to_vec(&habits) {
            let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = std::fs::write(&temporary, text).and_then(|_| std::fs::rename(&temporary, &path));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first(file: &str, text: &str) -> String {
        names(file, text).into_iter().next().unwrap_or_default()
    }

    fn names(file: &str, text: &str) -> Vec<String> {
        let selection = if file.is_empty() { Selection::default() } else { Selection::of(&[file]) };
        let list = entries(&selection, &Settings::defaults());
        let found = search(&list, text, &Habits::default(), &kind_of(&selection), !file.is_empty());
        let show = |e: &Entry| e.options.iter().fold(e.key(), |all, (k, v)| format!("{all} {k}={v}"));
        found.iter().map(show).collect()
    }

    #[test]
    fn plain_words() {
        assert_eq!(fold("Xoá NỀN Đẹp"), "xoa nen dep");
        assert_eq!(fold("한국어"), "한국어");
        assert_eq!(words("To Mp3 (9:16)"), ["to", "mp3", "9:16"]);
        for (file, text, expected) in [
            ("a.jpg", "xoá nền", "tool:remove-background"),
            ("a.jpg", "xoa nen", "tool:remove-background"),
            ("a.jpg", "xóa phông", "tool:remove-background"),
            ("a.jpg", "remove bg", "tool:remove-background"),
            ("a.jpg", "chèn logo", "tool:add-logo"),
            ("a.jpg", "lấy chữ", "tool:ocr"),
            ("a.jpg", "phóng to", "tool:upscale"),
            ("a.mp4", "phụ đề", "tool:subtitles"),
            ("a.mp4", "lồng tiếng", "tool:dub"),
            ("a.mp4", "karaoke", "tool:vocals"),
            ("a.pdf", "tách trang", "tool:pdf-split"),
            ("a.zip", "giải nén", "tool:unpack"),
            ("a.docx", "nén zip", "tool:compress"),
            ("a.mp4", "cắt video", "app:--cut"),
            ("", "chụp màn hình", "app:--capture-now region"),
            ("", "quay màn hình", "app:--recorder"),
        ] {
            if cfg!(windows) || !(expected.contains("capture") || expected.contains("recorder") || expected.contains("ocr")) {
                assert_eq!(first(file, text), expected, "{text}");
            }
        }
    }

    #[test]
    fn numbers_fill_in_the_options() {
        for (file, text, expected) in [
            ("a.jpg", "nén 200kb", "tool:compress-image size=200"),
            ("a.jpg", "nén 1,5 MB", "tool:compress-image size=1500"),
            ("a.mp4", "nén 8MB", "tool:compress-video size=8"),
            ("a.mp4", "nén còn 25 mb 720p", "tool:compress-video size=25 height=720"),
            ("a.jpg", "1:1", "tool:crop-ratio ratio=1:1"),
            ("a.jpg", "cắt 21:9", "tool:crop-ratio ratio=custom custom=21:9"),
            ("a.mp4", "9:16", "tool:vertical ratio=9:16"),
            ("a.jpg", "phóng to 4x", "tool:upscale scale=4"),
            ("a.mp4", "phụ đề tiếng Anh", "tool:translate to=en"),
            ("a.mp4", "lồng tiếng Việt", "tool:dub to=vi"),
            ("a.srt", "dịch tiếng Nhật", "tool:translate to=ja"),
        ] {
            assert_eq!(first(file, text), expected, "{text}");
        }
        assert!(names("a.mp4", "sang mp3").iter().take(3).any(|n| n == "tool:extract-audio format=mp3"), "{:?}", names("a.mp4", "sang mp3"));
        // Số không hợp thì không điền.
        assert_eq!(Hints { kilobytes: Some(1.0), ..Default::default() }.options("compress-image", &[]), []);
    }

    #[test]
    fn conversions_are_found_by_format() {
        for (file, text) in [("a.png", "jpg"), ("a.wav", "sang mp3"), ("a.docx", "pdf"), ("a.epub", "mobi")] {
            let found = names(file, text);
            assert!(found[0].starts_with("preset:"), "{text}: {found:?}");
        }
    }

    #[test]
    fn mistakes_and_nonsense() {
        assert_eq!(first("a.jpg", "watermrak"), "");
        assert_eq!(first("a.jpg", "watermak"), "tool:add-logo");
        assert!(names("a.jpg", "zzzzqq").is_empty());
        assert!(names("a.jpg", "webp").iter().all(|n| n.starts_with("preset:")));
        assert!(nearly(&['a', 'b'], &['a', 'b', 'c']) && nearly(&['a', 'x'], &['a', 'b']) && !nearly(&['a'], &['b', 'c', 'd']));
    }

    #[test]
    fn habits_come_first() {
        let selection = Selection::of(&["a.jpg"]);
        let list = entries(&selection, &Settings::defaults());
        let mut habits = Habits::default();
        assert_eq!(search(&list, "", &habits, "jpg", true)[0].key(), list[0].key());
        habits.add("jpg", "tool:qr");
        assert_eq!(search(&list, "", &habits, "jpg", true)[0].key(), "tool:qr");
        assert_ne!(search(&list, "", &habits, "mp4", true)[0].key(), "tool:qr");
        // Chưa gõ gì mà đang chọn file thì không kể việc của ứng dụng.
        assert!(search(&list, "", &habits, "jpg", true).iter().all(|e| !matches!(e.target, Target::App(_))));
        assert!(!search(&entries(&Selection::default(), &Settings::defaults()), "", &habits, "", false).is_empty());
    }

    #[test]
    fn every_tool_named_in_the_word_list_exists() {
        WORDS.iter().for_each(|(id, words)| {
            assert!(tools::TOOLS.iter().any(|t| t.id == *id), "{id}");
            assert_eq!(fold(words), *words);
        });
        let defaults = Settings::defaults();
        for file in ["a.jpg", "a.mp4", "a.srt", "a.mp3"] {
            let selection = Selection::of(&[file]);
            // Mọi lựa chọn điền sẵn đều phải là lựa chọn thật của công cụ.
            for text in ["nen 200kb 720p", "nen 8mb", "1:1 4x", "21:9", "phu de tieng anh", "tieng viet mp3", "tieng nhat"] {
                for entry in search(&entries(&selection, &defaults), text, &Habits::default(), "", true) {
                    let Target::Tool(tool) = entry.target else { continue };
                    let fields = fc_tools::fields(tool.id, &[]).unwrap();
                    let mut values = fc_tools::Values::defaults(&fields);
                    entry.options.iter().for_each(|(key, value)| values.set(&fields, key, value).unwrap());
                }
            }
        }
    }
}
