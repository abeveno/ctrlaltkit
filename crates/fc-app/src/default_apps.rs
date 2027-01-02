//! Để bấm đúp vào file là mở trình xem.
//!
//! Từ Windows 10, khi một loại file đã có chương trình mặc định do người dùng chọn thì chỉ người dùng đổi được, trong
//! giao diện của Windows; ghi thẳng vào Registry bị chặn. Ở đây đăng ký đúng cách Microsoft hướng dẫn: loại file chưa ai
//! giữ thì mở bằng trình xem ngay, loại đang có chủ thì Windows hỏi người dùng hoặc người dùng chọn trong Cài đặt.

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::Result;
use fc_model::lang::tr;
use windows::Win32::UI::Shell::{ASSOCF_NONE, ASSOCSTR, ASSOCSTR_EXECUTABLE, ASSOCSTR_FRIENDLYAPPNAME, ASSOCSTR_PROGID, AssocQueryStringW, SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::registry::{delete, delete_value, names, read, set};

pub struct Group {
    pub id: &'static str,
    pub extensions: &'static [&'static str],
    /// Chọn sẵn ở lần đầu.
    pub suggested: bool,
}

/// Không có tài liệu Office, trang web, chương trình và các loại mã chạy được khi bấm đúp (bat, ps1, js, reg...).
pub const GROUPS: &[Group] = &[
    Group {
        id: "pictures",
        extensions: &["jpg", "jpeg", "jpe", "jfif", "png", "apng", "gif", "bmp", "dib", "webp", "tif", "tiff", "heic", "heif", "hif", "avif", "jxl", "jp2", "j2k", "jpx", "jxr", "wdp", "ico", "cur", "tga", "pcx", "dds", "qoi", "hdr", "exr", "pbm", "pgm", "ppm", "pnm"],
        suggested: true,
    },
    Group {
        id: "raw",
        extensions: &["3fr", "arw", "cr2", "cr3", "crw", "dcr", "dng", "erf", "iiq", "k25", "kdc", "mef", "mos", "mrw", "nef", "nrw", "orf", "pef", "raf", "rw2", "rwl", "sr2", "srf", "srw", "x3f"],
        suggested: true,
    },
    Group {
        id: "design",
        extensions: &["psd", "psp", "pspimage", "xcf", "kra", "ora", "pdn", "svg", "svgz", "ai", "eps", "ps", "emf", "wmf", "dwg", "dxf", "plt", "hpgl"],
        suggested: false,
    },
    Group {
        id: "other",
        extensions: &["cin", "dcm", "dcx", "dicom", "dpx", "fit", "fits", "flif", "fts", "iff", "ilbm", "jls", "jng", "lbm", "mng", "pam", "pcd", "pct", "pict", "ras", "sgi", "sun", "wbmp", "wsq", "xbm", "xif", "xpm", "xwd"],
        suggested: true,
    },
    Group {
        id: "video",
        extensions: &["mp4", "mkv", "mov", "avi", "webm", "wmv", "m4v", "mpg", "mpeg", "mpe", "flv", "f4v", "3gp", "3g2", "asf", "divx", "dv", "m1v", "m2t", "m2ts", "m2v", "mts", "mxf", "ogm", "ogv", "qt", "rm", "rmvb", "vob", "wtv", "amv"],
        suggested: true,
    },
    Group {
        id: "music",
        extensions: &["mp3", "m4a", "flac", "wav", "ogg", "oga", "opus", "aac", "wma", "ac3", "aif", "aiff", "amr", "ape", "au", "caf", "dts", "m4b", "m4r", "mid", "midi", "mka", "mp2", "mpc", "ra", "tta", "weba", "wv"],
        suggested: true,
    },
    Group { id: "documents", extensions: &["pdf", "djvu", "djv"], suggested: false },
    Group { id: "books", extensions: &["epub", "mobi", "azw", "azw3", "fb2", "prc", "cbz", "cbr"], suggested: false },
    Group { id: "text", extensions: &["txt", "log", "md", "nfo", "diz", "srt", "vtt", "lrc"], suggested: false },
    Group { id: "code", extensions: &["json", "jsonl", "xml", "yaml", "yml", "toml", "ini", "cfg", "conf", "properties", "css", "scss", "less", "sql", "c", "cpp", "h", "hpp", "cs", "java", "kt", "go", "rs", "php", "rb", "lua", "swift", "ts", "tsx", "jsx", "vue", "diff", "patch"], suggested: false },
    Group { id: "archives", extensions: &["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab", "arj", "lzh"], suggested: false },
];

impl Group {
    pub fn title(&self) -> &'static str {
        match self.id {
            "pictures" => tr("Pictures", "Hình ảnh"),
            "raw" => tr("Camera RAW photos", "Ảnh RAW của máy ảnh"),
            "design" => tr("Design and drawings", "Thiết kế và bản vẽ"),
            "other" => tr("Less common pictures", "Ảnh ít gặp"),
            "video" => tr("Video", "Video"),
            "music" => tr("Music and sound", "Nhạc và âm thanh"),
            "documents" => tr("PDF and DjVu", "PDF và DjVu"),
            "books" => tr("E-books and comics", "Sách và truyện tranh"),
            "text" => tr("Plain text (opens the editor)", "Văn bản thường (mở trình soạn thảo)"),
            "code" => tr("Code and settings files (opens the editor)", "Mã nguồn, file cấu hình (mở trình soạn thảo)"),
            _ => tr("Archives", "File nén"),
        }
    }
}

/// Ai đang mở một loại file khi bấm đúp.
#[derive(Clone, Debug, PartialEq)]
pub enum Holder {
    Us,
    Nobody,
    Other(String),
}

/// Các khoá nằm dưới `root`, để test không đụng vào khoá thật.
struct Places<'a> {
    root: &'a str,
    /// Đường dẫn chương trình, có ngoặc kép.
    program: String,
    icon: String,
}

const NAME: &str = "Ctrl-Alt-Kit";

fn class_of(extension: &str) -> String {
    format!("CtrlAltKit.{extension}")
}

impl Places<'_> {
    fn new<'a>(root: &'a str, program: &Path) -> Places<'a> {
        Places { root, program: format!("\"{}\"", program.display()), icon: format!("\"{}\",0", program.display()) }
    }

    fn command(&self, extension: &str) -> String {
        let editor = GROUPS.iter().any(|g| matches!(g.id, "text" | "code") && g.extensions.contains(&extension));
        format!("{} {} \"%1\"", self.program, if editor { "--text" } else { "--view" })
    }

    fn classes(&self, name: &str) -> String {
        format!(r"{}\Classes\{name}", self.root)
    }

    fn app(&self) -> String {
        format!(r"{}\CtrlAltKit", self.root)
    }

    fn capabilities(&self) -> String {
        format!(r"{}\Capabilities", self.app())
    }

    fn associations(&self) -> String {
        format!(r"{}\FileAssociations", self.capabilities())
    }

    /// Chương trình mở loại file đó trước khi ứng dụng này nhận.
    fn previous(&self) -> String {
        format!(r"{}\Previous", self.app())
    }

    fn chosen(&self) -> BTreeSet<String> {
        names(&self.associations()).iter().filter_map(|n| n.strip_prefix('.')).map(str::to_owned).collect()
    }

    /// Loại file này trỏ về đúng chương trình đang chạy, không phải một bản khác của ứng dụng.
    fn is_ours(&self, extension: &str) -> bool {
        read(&format!(r"{}\shell\open\command", self.classes(&class_of(extension))), None).is_some_and(|c| c.to_lowercase().starts_with(&format!("{} ", self.program.to_lowercase())))
    }

    fn take(&self, extension: &str) -> Result<()> {
        let (class, dotted) = (class_of(extension), format!(".{extension}"));
        let key = self.classes(&class);
        set(&key, None, &format!("{} file", extension.to_uppercase()))?;
        set(&format!(r"{key}\DefaultIcon"), None, &self.icon)?;
        set(&format!(r"{key}\shell\open\command"), None, &self.command(extension))?;
        let file = self.classes(&dotted);
        let current = read(&file, None).unwrap_or_default();
        if current != class {
            set(&self.previous(), Some(&dotted), &current)?;
            set(&file, None, &class)?;
        }
        set(&format!(r"{file}\OpenWithProgids"), Some(&class), "")?;
        set(&self.associations(), Some(&dotted), &class)
    }

    fn release(&self, extension: &str) -> Result<()> {
        let (class, dotted) = (class_of(extension), format!(".{extension}"));
        let file = self.classes(&dotted);
        // Chương trình khác đã nhận loại này sau mình thì để yên.
        if read(&file, None).is_some_and(|c| c == class) {
            match read(&self.previous(), Some(&dotted)).filter(|p| !p.is_empty()) {
                Some(previous) => set(&file, None, &previous)?,
                None => delete_value(&file, None)?,
            }
        }
        delete_value(&format!(r"{file}\OpenWithProgids"), Some(&class))?;
        delete_value(&self.previous(), Some(&dotted))?;
        delete_value(&self.associations(), Some(&dotted))?;
        delete(&self.classes(&class))
    }

    fn apply(&self, wanted: &BTreeSet<String>) -> Result<()> {
        for extension in self.chosen().difference(wanted) {
            self.release(extension)?;
        }
        let programs = format!(r"{}\RegisteredApplications", self.root);
        if wanted.is_empty() {
            delete_value(&programs, Some(NAME))?;
            return delete(&self.app());
        }
        let capabilities = self.capabilities();
        set(&capabilities, Some("ApplicationName"), NAME)?;
        set(&capabilities, Some("ApplicationDescription"), tr("Viewer and editor for pictures, video, music, documents and text", "Trình xem và soạn thảo ảnh, video, nhạc, tài liệu, văn bản"))?;
        set(&capabilities, Some("ApplicationIcon"), &self.icon)?;
        for extension in wanted {
            self.take(extension)?;
        }
        set(&programs, Some(NAME), &capabilities)
    }
}

fn places() -> Result<Places<'static>> {
    // Khi chụp màn hình để kiểm tra thì bấm nút thật mà không đổi máy thật.
    #[cfg(feature = "screenshots")]
    if let Ok(root) = std::env::var("FC_REGISTRY") {
        return Ok(Places::new(root.leak(), &std::env::current_exe()?));
    }
    Ok(Places::new("Software", &std::env::current_exe()?))
}

/// Các đuôi file đã nhận ở lần trước.
pub fn chosen() -> BTreeSet<String> {
    places().map(|p| p.chosen()).unwrap_or_default()
}

pub fn suggested() -> BTreeSet<String> {
    GROUPS.iter().filter(|g| g.suggested).flat_map(|g| g.extensions).map(|e| (*e).to_owned()).collect()
}

/// Nhận đúng những đuôi này và trả lại những đuôi khác.
pub fn apply(wanted: &BTreeSet<String>) -> Result<()> {
    places()?.apply(wanted)?;
    notify();
    Ok(())
}

/// Khi gỡ cài đặt: trả lại hết, trừ khi một bản khác của ứng dụng (bản portable chẳng hạn) đang dùng.
pub fn remove() -> Result<()> {
    let places = places()?;
    if places.chosen().iter().next().is_some_and(|e| !places.is_ours(e)) {
        return Ok(());
    }
    places.apply(&BTreeSet::new())?;
    notify();
    Ok(())
}

fn notify() {
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

fn ask(extension: &str, what: ASSOCSTR) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut length = buffer.len() as u32;
    let result = unsafe { AssocQueryStringW(ASSOCF_NONE, what, &HSTRING::from(format!(".{extension}")), PCWSTR::null(), Some(PWSTR(buffer.as_mut_ptr())), &mut length) };
    let text = String::from_utf16_lossy(&buffer[..(length as usize).min(buffer.len()).saturating_sub(1)]);
    (result.is_ok() && !text.is_empty()).then_some(text)
}

pub fn holder(extension: &str) -> Holder {
    let Some(class) = ask(extension, ASSOCSTR_PROGID) else { return Holder::Nobody };
    if class.eq_ignore_ascii_case(&class_of(extension)) && places().is_ok_and(|p| p.is_ours(extension)) {
        return Holder::Us;
    }
    // Loại chưa ai giữ thì "chương trình mở" là hộp hỏi chọn ứng dụng của Windows.
    if ask(extension, ASSOCSTR_EXECUTABLE).is_some_and(|program| program.to_lowercase().ends_with(r"\openwith.exe")) {
        return Holder::Nobody;
    }
    Holder::Other(ask(extension, ASSOCSTR_FRIENDLYAPPNAME).unwrap_or(class))
}

/// Trang của riêng ứng dụng này trong Cài đặt > Ứng dụng mặc định; Windows 10 thì là trang chung.
pub fn open_windows_settings() {
    unsafe { ShellExecuteW(None, w!("open"), w!("ms-settings:defaultapps?registeredAppUser=Ctrl-Alt-Kit"), None, None, SW_SHOWNORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Xoá khoá thử kể cả khi test hỏng.
    struct Scratch(String);

    impl Scratch {
        fn new(name: &str) -> Scratch {
            Scratch(format!(r"Software\CtrlAltKitTest-{name}-{}", std::process::id()))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = delete(&self.0);
        }
    }

    fn set_of(list: &[&str]) -> BTreeSet<String> {
        list.iter().map(|e| (*e).to_owned()).collect()
    }

    #[test]
    fn types_are_taken_and_given_back() {
        let scratch = Scratch::new("take");
        let places = Places::new(&scratch.0, Path::new(r"C:\Có dấu\CtrlAltKit.exe"));
        let owner = |extension: &str| read(&places.classes(&format!(".{extension}")), None);
        set(&places.classes(".mp4"), None, "VLC.mp4").unwrap();

        places.apply(&set_of(&["jpg", "mp4", "png"])).unwrap();
        assert_eq!(places.chosen(), set_of(&["jpg", "mp4", "png"]));
        assert_eq!(owner("mp4").as_deref(), Some("CtrlAltKit.mp4"));
        assert_eq!(read(&places.classes(r"CtrlAltKit.mp4\shell\open\command"), None).unwrap(), "\"C:\\Có dấu\\CtrlAltKit.exe\" --view \"%1\"");
        assert!(places.is_ours("jpg") && !Places::new(&scratch.0, Path::new(r"D:\CtrlAltKit.exe")).is_ours("jpg"));
        let programs = format!(r"{}\RegisteredApplications", scratch.0);
        assert_eq!(read(&programs, Some(NAME)), Some(places.capabilities()));

        // Áp dụng lần nữa không được coi chính mình là chủ cũ.
        places.apply(&set_of(&["mp4", "png", "txt"])).unwrap();
        assert!(read(&places.classes(r"CtrlAltKit.txt\shell\open\command"), None).unwrap().ends_with("--text \"%1\""));
        assert_eq!(owner("jpg"), None);
        set(&places.classes(".png"), None, "Other.png").unwrap();
        places.apply(&BTreeSet::new()).unwrap();
        assert_eq!(owner("mp4").as_deref(), Some("VLC.mp4"));
        assert_eq!(owner("png").as_deref(), Some("Other.png"));
        assert_eq!(read(&programs, Some(NAME)), None);
        assert!(places.chosen().is_empty() && names(&places.previous()).is_empty());
        assert_eq!(read(&places.classes(r"CtrlAltKit.mp4\shell\open\command"), None), None);
    }

    /// Hỏi chính Windows, với một đuôi file không ai dùng.
    #[test]
    fn windows_sees_a_free_type_as_ours() {
        let extension = format!("caktest{}", std::process::id());
        assert_eq!(holder(&extension), Holder::Nobody);
        let places = places().unwrap();
        let class = places.classes(&class_of(&extension));
        let file = places.classes(&format!(".{extension}"));
        set(&format!(r"{class}\shell\open\command"), None, &places.command(&extension)).unwrap();
        set(&file, None, &class_of(&extension)).unwrap();
        notify();
        let found = holder(&extension);
        delete(&class).unwrap();
        delete(&file).unwrap();
        notify();
        assert_eq!(found, Holder::Us);
    }

    #[test]
    fn every_type_can_be_opened() {
        let all: Vec<_> = GROUPS.iter().flat_map(|g| g.extensions).collect();
        assert_eq!(all.len(), all.iter().collect::<BTreeSet<_>>().len());
        for extension in all {
            assert!(fc_view::kind::by_name(Path::new(&format!("a.{extension}"))).is_some() || fc_model::tools::is_text(extension), "{extension}");
            assert!(!["exe", "dll", "scr", "bat", "cmd", "reg", "ps1", "vbs", "js", "py", "html"].contains(extension));
        }
    }
}
