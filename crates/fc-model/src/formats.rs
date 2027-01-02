//! Các định dạng đầu vào/đầu ra và quy tắc tương thích giữa chúng.

macro_rules! output_types {
    ($($name:ident => $ext:literal),* $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum OutputType { $($name),* }

        impl OutputType {
            pub const ALL: &'static [OutputType] = &[$(OutputType::$name),*];

            /// Tên dùng trong file XML (giống bản .NET).
            pub fn name(self) -> &'static str {
                match self { $(OutputType::$name => stringify!($name)),* }
            }

            pub fn extension(self) -> &'static str {
                match self { $(OutputType::$name => $ext),* }
            }

            pub fn from_name(name: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|t| t.name().eq_ignore_ascii_case(name))
            }
        }
    };
}

output_types! {
    Aac => "aac", Avi => "avi", Avif => "avif", Bmp => "bmp", Flac => "flac", Gif => "gif",
    Heic => "heic", Ico => "ico", Jpg => "jpg", Jxl => "jxl", M4a => "m4a", Mkv => "mkv",
    Mov => "mov", Mp3 => "mp3", Mp4 => "mp4", Ogg => "ogg", Ogv => "ogv", Opus => "opus",
    Pdf => "pdf", Png => "png", Tiff => "tiff", Wav => "wav", Webm => "webm", Webp => "webp",
    Epub => "epub", Azw3 => "azw3", Mobi => "mobi", Fb2 => "fb2", Docx => "docx", Html => "html", Txt => "txt",
}

impl OutputType {
    /// ffmpeg đi kèm bản macOS không ghi được JPEG XL.
    pub fn is_available(self) -> bool {
        !cfg!(target_os = "macos") || self != OutputType::Jxl
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    Audio,
    Video,
    Image,
    AnimatedImage,
    Document,
    Book,
    Misc,
}

const AUDIO: &[&str] = &[
    "aac", "ac3", "aif", "aiff", "amr", "ape", "caf", "cda", "dts", "flac", "m4a", "m4b", "mka", "mp3", "oga", "ogg", "opus", "wav",
    "wma", "wv",
];
const VIDEO: &[&str] = &[
    "3gp", "3gpp", "asf", "avi", "bik", "divx", "f4v", "flv", "m2ts", "m4v", "mkv", "mov", "mp4", "mpeg", "mpg", "mts", "mxf", "ogv",
    "rm", "ts", "vob", "webm", "wmv",
];
const IMAGE: &[&str] = &[
    "arw", "avif", "bmp", "cr2", "dds", "dng", "exr", "heic", "heif", "ico", "jfif", "jpeg", "jpg", "jxl", "nef",
    "png", "psd", "raf", "svg", "tga", "tif", "tiff", "webp",
];
const ANIMATED_IMAGE: &[&str] = &["gif"];
const DOCUMENT: &[&str] = &[
    "doc", "docx", "odp", "ods", "odt", "pdf", "ppt", "pptx", "xls", "xlsx",
];
/// Sách điện tử và những file chữ đọc được như sách.
const BOOK: &[&str] = &["azw", "azw3", "cbr", "cbz", "epub", "fb2", "fbz", "htm", "html", "md", "mobi", "prc", "txt", "xhtml"];

impl Category {
    /// Các nhóm có phần mở rộng đã biết, theo thứ tự hiển thị.
    pub const KNOWN: &'static [Category] = &[
        Category::Audio,
        Category::Video,
        Category::Image,
        Category::AnimatedImage,
        Category::Document,
        Category::Book,
    ];

    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            Category::Audio => AUDIO,
            Category::Video => VIDEO,
            Category::Image => IMAGE,
            Category::AnimatedImage => ANIMATED_IMAGE,
            Category::Document => DOCUMENT,
            Category::Book => BOOK,
            Category::Misc => &[],
        }
    }

    /// `extension` phải ở dạng chữ thường, không có dấu chấm.
    pub fn of(extension: &str) -> Category {
        Self::KNOWN
            .iter()
            .copied()
            .find(|c| c.extensions().contains(&extension))
            .unwrap_or(Category::Misc)
    }
}

impl OutputType {
    pub fn accepts(self, category: Category) -> bool {
        use Category::*;
        use OutputType::*;

        // Nhóm Misc gồm phần mở rộng lạ: chấp nhận và để bộ giải mã quyết định.
        if category == Misc {
            return true;
        }

        match self {
            Aac | Flac | M4a | Mp3 | Ogg | Opus | Wav => matches!(category, Audio | Video),
            Avi | Mkv | Mov | Mp4 | Ogv | Webm => matches!(category, Video | AnimatedImage),
            Avif | Bmp | Heic | Ico | Jpg | Jxl | Png | Tiff | Webp => matches!(category, Image | Document | AnimatedImage),
            Gif => matches!(category, Image | Video | AnimatedImage),
            Pdf => matches!(category, Image | Document | Book),
            Epub | Azw3 | Mobi | Fb2 | Docx | Html | Txt => matches!(category, Document | Book),
        }
    }

    pub fn is_audio(self) -> bool {
        use OutputType::*;
        matches!(self, Aac | Flac | M4a | Mp3 | Ogg | Opus | Wav)
    }

    pub fn is_image(self) -> bool {
        use OutputType::*;
        matches!(self, Avif | Bmp | Heic | Ico | Jpg | Jxl | Png | Tiff | Webp)
    }

    /// Chữ chảy theo màn hình, khác với PDF và ảnh.
    pub fn is_book(self) -> bool {
        use OutputType::*;
        matches!(self, Epub | Azw3 | Mobi | Fb2 | Docx | Html | Txt)
    }

    /// Video nén bằng H.264, loại có thể tăng tốc bằng card đồ hoạ.
    pub fn is_h264(self) -> bool {
        matches!(self, OutputType::Mkv | OutputType::Mov | OutputType::Mp4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compatibility_matches_original_rules() {
        assert!(OutputType::Mp3.accepts(Category::of("mp4")));
        assert!(!OutputType::Mp4.accepts(Category::of("mp3")));
        assert!(OutputType::Png.accepts(Category::of("pdf")));
        assert!(!OutputType::Pdf.accepts(Category::of("gif")));
        assert!(OutputType::Gif.accepts(Category::of("webm")));
        assert!(OutputType::Mp3.accepts(Category::of("xyz")));
        assert!(OutputType::Epub.accepts(Category::of("pdf")) && OutputType::Pdf.accepts(Category::of("mobi")));
        assert!(!OutputType::Jpg.accepts(Category::of("epub")) && !OutputType::Azw3.accepts(Category::of("jpg")));
    }

    #[test]
    fn extensions_belong_to_one_category() {
        let mut all: Vec<_> = Category::KNOWN.iter().flat_map(|c| c.extensions()).collect();
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count);
    }
}
