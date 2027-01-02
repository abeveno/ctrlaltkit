//! Danh mục công cụ theo loại file. Menu chuột phải và ứng dụng cùng đọc danh mục này.

use std::path::Path;

use crate::lang::{Language, current, tr};
use crate::paths::extension_of;

const IMAGE: &[&str] = &[
    "arw", "avif", "bmp", "cr2", "dds", "dng", "exr", "heic", "heif", "jfif", "jpeg", "jpg", "jxl", "nef", "png", "psd", "raf", "svg", "tga", "tif", "tiff", "webp",
];
const VIDEO: &[&str] = &[
    "3gp", "3gpp", "asf", "avi", "divx", "f4v", "flv", "m2ts", "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "mts", "mxf", "ogv", "rm", "ts", "vob", "webm", "wmv",
];
const AUDIO: &[&str] = &["aac", "ac3", "aif", "aiff", "amr", "ape", "caf", "dts", "flac", "m4a", "m4b", "mka", "mp3", "oga", "ogg", "opus", "wav", "wma", "wv"];
const PDF: &[&str] = &["pdf"];
const OFFICE: &[&str] = &["doc", "docx", "odt", "rtf", "ppt", "pptx", "odp"];
const TEXT: &[&str] = &["txt", "md", "srt"];
/// Mã nguồn và file cấu hình: thứ người ta mở ra để sửa từng chữ.
pub const CODE: &[&str] = &[
    "ahk", "asm", "bas", "bat", "c", "cc", "cfg", "clj", "cmake", "cmd", "conf", "config", "cpp", "cs", "css", "dart", "diff", "editorconfig", "env", "erl", "ex", "go",
    "gradle", "groovy", "h", "hpp", "hs", "htm", "html", "inf", "ini", "java", "jl", "js", "json", "jsonc", "jsonl", "jsx", "kt", "less", "lisp", "log", "lua", "m", "mjs", "ml",
    "nfo", "nsi", "pas", "patch", "php", "pl", "plist", "properties", "ps1", "psm1", "py", "r", "rb", "reg", "rs", "sass", "scala", "scss", "sh", "sql", "svelte", "swift",
    "tcl", "tex", "toml", "ts", "tsx", "vb", "vbs", "vue", "xhtml", "xml", "xsd", "xsl", "yaml", "yml", "zig", "zsh",
];
const SUBTITLES: &[&str] = &["srt", "vtt"];
const BOOK: &[&str] = &["azw", "azw3", "epub", "fb2", "fbz", "htm", "html", "mobi", "prc", "xhtml"];
const CSV: &[&str] = &["csv", "tsv", "tab"];
const TABLE: &[&str] = &["xlsx", "xlsm", "xlsb", "xls", "ods", "csv", "tsv"];
/// Gồm cả phần đầu của file nén bị chia nhỏ (`.001`, `.r00`, `.z01`).
const ARCHIVE: &[&str] = &[
    "zip", "zipx", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "lzma", "tlz", "zst", "tzst", "lz4", "cab", "iso", "lzh", "lha", "cpio",
    "deb", "rpm", "xar", "jar", "apk", "cbz", "cbr", "cb7", "001", "r00", "z01",
];
/// Ảnh nhúng thẳng được vào PDF khi gộp.
const PICTURE: &[&str] = &["jpg", "jpeg", "png", "webp", "bmp", "tif", "tiff", "heic"];
/// Metadata nằm trong các định dạng này gỡ được mà không phải nén lại ảnh.
const TAGGED: &[&str] = &["jpg", "jpeg", "jfif", "png", "webp"];

#[derive(Debug, PartialEq)]
pub struct Tool {
    pub id: &'static str,
    pub english: &'static str,
    pub vietnamese: &'static str,
    /// Các nhóm phần mở rộng được nhận; rỗng nghĩa là mọi file.
    accepts: &'static [&'static [&'static str]],
    files: bool,
    folders: bool,
    pub at_least: usize,
    pub at_most: usize,
}

const fn tool(id: &'static str, english: &'static str, vietnamese: &'static str, accepts: &'static [&'static [&'static str]]) -> Tool {
    Tool { id, english, vietnamese, accepts, files: true, folders: false, at_least: 1, at_most: usize::MAX }
}

const fn folder(id: &'static str, english: &'static str, vietnamese: &'static str) -> Tool {
    Tool { files: false, folders: true, ..tool(id, english, vietnamese, &[]) }
}

pub const TOOLS: &[Tool] = &[
    tool("crop-ratio", "Crop to 1:1, 4:5, 9:16, 16:9...", "Cắt khung 1:1, 4:5, 9:16, 16:9...", &[IMAGE]),
    tool("add-logo", "Add a logo...", "Đóng logo...", &[IMAGE]),
    tool("compress-image", "Compress to a size in KB...", "Nén về đúng số KB...", &[IMAGE]),
    tool("remove-background", "Remove the background...", "Tách nền...", &[IMAGE]),
    tool("upscale", "Enlarge and sharpen...", "Phóng nét ảnh mờ...", &[IMAGE]),
    Tool { at_most: 1, ..tool("erase-object", "Erase an object...", "Xoá vật thể...", &[IMAGE]) },
    tool("ocr", "Copy text from the picture (OCR)...", "Lấy chữ trong ảnh (OCR)...", &[IMAGE, PDF]),
    tool("strip-metadata", "Remove EXIF and GPS...", "Xoá EXIF, GPS...", &[TAGGED]),
    tool("extract-audio", "Extract the sound to MP3, M4A, WAV...", "Tách nhạc, tiếng ra MP3, M4A, WAV...", &[VIDEO]),
    tool("subtitles", "Make subtitles (SRT)...", "Tạo phụ đề SRT...", &[VIDEO, AUDIO]),
    tool("burn-subtitles", "Burn subtitles into the video...", "Gắn phụ đề thẳng vào video...", &[VIDEO]),
    tool("translate", "Translate the subtitles...", "Dịch phụ đề sang tiếng khác...", &[VIDEO, AUDIO, SUBTITLES]),
    tool("dub", "Dub into another language...", "Lồng tiếng, thuyết minh...", &[VIDEO, AUDIO]),
    tool("transcribe", "Speech to text...", "Chép lời thành văn bản...", &[AUDIO, VIDEO]),
    tool("vocals", "Separate vocals and music...", "Tách lời và nhạc...", &[AUDIO, VIDEO]),
    tool("cut-silence", "Cut out the silences...", "Cắt khoảng lặng...", &[VIDEO, AUDIO]),
    tool("vertical", "Landscape to vertical...", "Đổi ngang sang dọc...", &[VIDEO]),
    tool("loudness", "Normalize loudness (-14 LUFS)...", "Chuẩn âm lượng (-14 LUFS)...", &[VIDEO, AUDIO]),
    tool("thumbnails", "Extract frames for a thumbnail...", "Trích khung hình làm thumbnail...", &[VIDEO]),
    tool("proxy", "Make an editing proxy...", "Tạo proxy để dựng...", &[VIDEO]),
    tool("compress-video", "Compress to send in a chat...", "Nén để gửi Zalo...", &[VIDEO]),
    tool("telegram-video", "For Telegram, under 2 GB or 4 GB...", "Hợp với Telegram, dưới 2 GB hoặc 4 GB...", &[VIDEO]),
    tool("denoise", "Reduce noise...", "Lọc ồn...", &[AUDIO, VIDEO]),
    Tool { at_least: 2, ..tool("pdf-merge", "Merge into one PDF...", "Gộp thành một PDF...", &[PDF, OFFICE, PICTURE]) },
    tool("pdf-split", "Split into PDFs...", "Tách thành nhiều PDF...", &[PDF, OFFICE]),
    tool("pdf-compress", "Compress the document...", "Nén tài liệu...", &[PDF, &["docx", "pptx"]]),
    tool("spelling", "Check the spelling...", "Soi chính tả...", &[PDF, OFFICE, TEXT, BOOK]),
    tool("read-aloud", "Read aloud to an audio file...", "Đọc thành giọng nói...", &[PDF, OFFICE, TEXT, BOOK]),
    tool("audiobook", "Make an audiobook with an AI voice...", "Tạo audiobook bằng giọng AI...", &[PDF, OFFICE, &["txt", "md"], BOOK]),
    tool("text-edit", "Edit the text or code...", "Soạn thảo chữ, mã nguồn...", &[TEXT, CODE, SUBTITLES, CSV]),
    Tool { at_most: 1, ..tool("table-edit", "View and edit the table...", "Xem, sửa bảng...", &[CSV]) },
    Tool { at_least: 2, ..tool("table-merge", "Merge the tables...", "Gộp nhiều bảng...", &[TABLE]) },
    tool("table-dedupe", "Remove duplicate rows...", "Lọc dòng trùng...", &[TABLE]),
    tool("table-split", "Split by column...", "Tách theo cột...", &[TABLE]),
    tool("table-chart", "Quick chart...", "Vẽ nhanh biểu đồ...", &[TABLE]),
    tool("unpack", "Extract now", "Giải nén ngay", &[ARCHIVE]),
    tool("extract", "Extract with options...", "Giải nén có tuỳ chọn...", &[ARCHIVE]),
    tool("archive-test", "Test the archive", "Kiểm tra file nén có hỏng không", &[ARCHIVE]),
    folder("duplicates", "Find duplicate files...", "Tìm file trùng..."),
    folder("disk-usage", "What takes up the space...", "Xem gì chiếm ổ..."),
    folder("organize", "Sort files by date or type...", "Xếp file theo ngày, loại..."),
    folder("project-tree", "Create a project folder tree...", "Tạo cây thư mục dự án..."),
    folder("list-files", "Export the file list...", "Xuất danh sách file..."),
    Tool { folders: true, ..tool("drive-link", "Copy to Google Drive and get the link...", "Đưa lên Google Drive, copy link...", &[]) },
    tool("send-zalo", "Send on Zalo...", "Gửi vào Zalo...", &[]),
    tool("send-whatsapp", "Send on WhatsApp...", "Gửi vào WhatsApp...", &[]),
    tool("send-line", "Send on LINE...", "Gửi vào LINE...", &[]),
    tool("send-kakaotalk", "Send on KakaoTalk...", "Gửi vào KakaoTalk...", &[]),
    tool("send-wechat", "Send on WeChat...", "Gửi vào WeChat...", &[]),
    tool("send-telegram", "Send on Telegram...", "Gửi vào Telegram...", &[]),
    Tool { folders: true, ..tool("compress", "Compress to ZIP, 7Z, TAR.GZ...", "Nén thành ZIP, 7Z, TAR.GZ...", &[]) },
    Tool { folders: true, ..tool("lock", "Protect with a password...", "Đặt mật khẩu...", &[]) },
    Tool { at_least: 2, at_most: 2, ..tool("compare", "Compare the two files...", "So sánh 2 file...", &[]) },
    tool("qr", "Make a QR code...", "Tạo mã QR...", &[]),
];

/// Những công cụ còn dựa vào thứ chỉ Windows có: bộ đọc chữ và giọng đọc của hệ thống.
const WINDOWS_ONLY: &[&str] = &["ocr", "read-aloud"];
/// Google Drive và các ứng dụng chat này không có bản Linux.
const NOT_ON_LINUX: &[&str] = &["read-aloud", "drive-link", "send-zalo", "send-whatsapp", "send-line", "send-kakaotalk", "send-wechat"];

/// Công cụ làm từng file một và cho ra cùng loại file, nên nối tiếp được trong quy trình.
const CHAINED: &[&str] = &[
    "crop-ratio", "add-logo", "compress-image", "remove-background", "upscale", "strip-metadata", "cut-silence", "vertical", "burn-subtitles", "loudness", "denoise",
    "proxy", "compress-video", "telegram-video", "pdf-compress",
];
/// Như trên, nhưng kết quả là âm thanh.
const CHAINED_TO_SOUND: &[&str] = &["extract-audio", "vocals", "read-aloud", "audiobook"];
/// Chỉ đứng cuối quy trình được: kết quả là chữ hoặc cả một thư mục.
const LAST: &[&str] = &["subtitles", "transcribe", "thumbnails", "pdf-split"];

/// Công cụ chỉ có ích ở vài nước. Ứng dụng chat nào phổ biến ở nước nào thì hiện ở nước đó.
fn is_local(id: &str) -> bool {
    use Language::*;
    let language = current();
    match id {
        "send-zalo" => language == Vietnamese,
        "send-whatsapp" => matches!(language, English | Indonesian | Portuguese | TraditionalChinese),
        "send-line" => matches!(language, Japanese | TraditionalChinese),
        "send-kakaotalk" => language == Korean,
        "send-wechat" => language == SimplifiedChinese,
        // Tiếng Nhật, tiếng Trung không có từ điển chính tả.
        "spelling" => !matches!(language, Japanese | SimplifiedChinese | TraditionalChinese),
        _ => true,
    }
}

fn works_here(tool: &Tool) -> bool {
    cfg!(windows) || !(if cfg!(target_os = "macos") { WINDOWS_ONLY } else { NOT_ON_LINUX }).contains(&tool.id)
}

/// Các công cụ chạy được trên hệ điều hành này và hợp với ngôn ngữ đang dùng.
pub fn available() -> impl Iterator<Item = &'static Tool> {
    TOOLS.iter().filter(|t| works_here(t) && is_local(t.id))
}

/// Tìm theo mã, kể cả công cụ của nước khác: lệnh và thiết lập cũ vẫn dùng được.
pub fn find(id: &str) -> Option<&'static Tool> {
    TOOLS.iter().find(|t| works_here(t) && t.id == id)
}

/// Chữ hoặc mã nguồn, mở được trong trình soạn thảo.
pub fn is_text(extension: &str) -> bool {
    [TEXT, CODE, SUBTITLES, CSV].iter().any(|l| l.contains(&extension))
}

pub fn is_archive(extension: &str) -> bool {
    ARCHIVE.contains(&extension)
}

/// Những gì menu cần biết về vùng chọn.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Selection {
    /// Phần mở rộng khác nhau của các file, đã xếp thứ tự.
    pub extensions: Vec<String>,
    pub files: usize,
    pub folders: usize,
}

impl Selection {
    pub fn of<P: AsRef<Path>>(paths: &[P]) -> Selection {
        Selection::of_known(paths.iter().map(|path| (path, path.as_ref().is_dir())))
    }

    /// Như trên khi đã biết cái nào là thư mục, để khỏi hỏi ổ đĩa từng cái một.
    pub fn of_known<P: AsRef<Path>>(paths: impl IntoIterator<Item = (P, bool)>) -> Selection {
        let mut selection = Selection::default();
        for (path, is_folder) in paths {
            if is_folder {
                selection.folders += 1;
            } else {
                selection.files += 1;
                let extension = extension_of(path.as_ref());
                // Hàng nghìn file thường chỉ có vài loại.
                if !selection.extensions.contains(&extension) {
                    selection.extensions.push(extension);
                }
            }
        }
        selection.extensions.sort();
        selection
    }

    /// Tên nhóm công cụ hợp với vùng chọn này.
    pub fn group(&self) -> &'static str {
        let all = |list: &[&[&str]]| self.folders == 0 && self.extensions.iter().all(|e| list.iter().any(|l| l.contains(&e.as_str())));
        if self.files == 0 {
            tr("Folder tools", "Công cụ thư mục")
        } else if all(&[IMAGE]) {
            tr("Picture tools", "Công cụ ảnh")
        } else if all(&[VIDEO]) {
            tr("Video tools", "Công cụ video")
        } else if all(&[AUDIO]) {
            tr("Audio tools", "Công cụ âm thanh")
        } else if all(&[TABLE]) {
            tr("Table tools", "Công cụ bảng tính")
        } else if all(&[ARCHIVE]) {
            tr("Archive tools", "Công cụ file nén")
        } else if all(&[PDF, OFFICE, TEXT, BOOK]) {
            tr("Document tools", "Công cụ tài liệu")
        } else {
            tr("Tools", "Công cụ")
        }
    }
}

impl Tool {
    pub fn name(&self) -> &'static str {
        tr(self.english, self.vietnamese)
    }

    /// Tên không có dấu ba chấm, để làm tiêu đề cửa sổ.
    pub fn title(&self) -> &'static str {
        self.name().trim_end_matches("...")
    }

    /// Dùng được với file bất kỳ, nên nằm ở nhóm "Nén, gửi, khoá".
    pub fn is_general(&self) -> bool {
        self.files && self.accepts.is_empty()
    }

    pub fn accepts(&self, selection: &Selection) -> bool {
        let count = selection.files + selection.folders;
        count >= self.at_least.max(1)
            && count <= self.at_most
            && (selection.files == 0 || self.files)
            && (selection.folders == 0 || self.folders)
            && (self.accepts.is_empty() || selection.extensions.iter().all(|e| self.accepts_extension(e)))
    }

    pub fn accepts_extension(&self, extension: &str) -> bool {
        self.accepts.iter().any(|l| l.contains(&extension))
    }

    pub fn extensions(&self) -> impl Iterator<Item = &'static str> + use<> {
        self.accepts.iter().flat_map(|l| l.iter().copied())
    }

    /// Các loại file công cụ có thể cho ra từ một loại file. Rỗng khi không bước nào đi tiếp được.
    pub fn results(&self, extension: &str) -> Vec<&'static str> {
        const SOUND: &[&str] = &["mp3", "m4a", "wav", "flac", "ogg", "opus", "aiff"];
        if CHAINED_TO_SOUND.contains(&self.id) {
            SOUND.to_vec()
        } else if !CHAINED.contains(&self.id) {
            Vec::new()
        } else if IMAGE.contains(&extension) {
            vec!["jpg", "png", "webp"]
        } else if VIDEO.contains(&extension) {
            vec!["mp4", "mkv", "mov", "webm"]
        } else if AUDIO.contains(&extension) {
            SOUND.to_vec()
        } else {
            self.extensions().filter(|e| *e == extension).collect()
        }
    }

    /// Đặt công cụ này sau một bước cho ra `flow` (`None`: đứng đầu quy trình) thì kết quả là những loại file nào.
    /// `None` khi không đặt được.
    pub fn passes(&self, flow: Option<&[&'static str]>) -> Option<Vec<&'static str>> {
        if ![CHAINED, CHAINED_TO_SOUND, LAST].iter().any(|l| l.contains(&self.id)) {
            return None;
        }
        let inputs: Vec<&'static str> = match flow {
            Some(flow) => flow.iter().copied().filter(|e| self.accepts_extension(e)).collect(),
            None => self.extensions().collect(),
        };
        let mut results: Vec<&'static str> = inputs.iter().flat_map(|e| self.results(e)).collect();
        results.sort();
        results.dedup();
        (!inputs.is_empty()).then_some(results)
    }
}

/// Các công cụ dùng được, chia thành công cụ riêng của loại file và công cụ cho mọi file.
pub fn matching(selection: &Selection) -> (Vec<&'static Tool>, Vec<&'static Tool>) {
    available().filter(|t| t.accepts(selection)).partition(|t| !t.is_general())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(names: &[&str]) -> (Vec<&'static str>, Vec<&'static str>) {
        let (special, general) = matching(&Selection::of(names));
        (special.iter().map(|t| t.id).collect(), general.iter().map(|t| t.id).collect())
    }

    #[test]
    fn tools_follow_the_selection() {
        let (special, general) = ids(&["a.PNG"]);
        assert!(special.contains(&"strip-metadata") && !special.contains(&"pdf-merge") && !special.contains(&"cut-silence"));
        assert!(general.contains(&"qr") && !general.contains(&"compare"));
        assert!(["a.jxl", "a.heif", "a.dds"].iter().all(|name| ids(&[name]).0 == ids(&["a.exr"]).0));
        assert_eq!(ids(&["a.png", "b.docx"]).0, ["pdf-merge"]);
        assert!(ids(&["a.xyz", "b"]).1.contains(&"compare"));
        assert!(!ids(&["a", "b", "c"]).1.contains(&"compare"));
        assert!(ids(&["a.csv", "b.xlsx"]).0.contains(&"table-merge"));
        assert_eq!(ids(&["a.mp4", "b.MKV"]).0[0], "extract-audio");
        assert!(!ids(&["a.mp3"]).0.contains(&"extract-audio"));
        assert_eq!(Selection::of(&["a.mp4"]).group(), "Video tools");
        assert_eq!(Selection::of(&["a.mp4", "b.mp3"]).group(), "Tools");
    }

    #[test]
    fn folders_have_their_own_tools() {
        let folder = tempfile::tempdir().unwrap();
        let inside = folder.path().join("thư mục.png");
        std::fs::create_dir(&inside).unwrap();
        let selection = Selection::of(&[inside.as_path()]);
        let (special, general) = matching(&selection);
        assert_eq!(special.len(), 5);
        let drive = cfg!(any(windows, target_os = "macos")).then_some("drive-link");
        assert_eq!(general.iter().map(|t| t.id).collect::<Vec<_>>(), drive.into_iter().chain(["compress", "lock"]).collect::<Vec<_>>());
        assert_eq!(selection.group(), "Folder tools");
        assert!(matching(&Selection::default()).0.is_empty());
    }

    #[test]
    fn identifiers_are_unique() {
        for (index, tool) in TOOLS.iter().enumerate() {
            assert_eq!(TOOLS.iter().position(|t| t.id == tool.id), Some(index));
            // Dấu ba chấm nghĩa là còn phải chọn thêm rồi mới làm.
            assert_eq!(tool.english.ends_with("..."), tool.vietnamese.ends_with("..."));
            assert_eq!(tool.english.ends_with("..."), !matches!(tool.id, "unpack" | "archive-test"));
        }
    }
}
