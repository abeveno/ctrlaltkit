//! Đoán loại file từ phần mở rộng và vài byte đầu.

use std::path::Path;

use fc_model::paths::extension_of;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Pdf,
    Media,
    Text,
    Table,
    Book,
    Office,
    Archive,
    Bytes,
}

/// Mọi loại ảnh, hình vẽ và trang mà `formats` mở được.
pub const PICTURES: &[&str] = &[
    "3fr", "acr", "ai", "ani", "anim", "apng", "arw", "avif", "bmp", "bw", "cam", "cin", "clp", "cr2", "cr3", "crw", "cur", "dcm", "dcr", "dcx", "dds", "dib", "dic", "dicom", "djv", "djvu", "dll", "dng", "dpx", "dwg",
    "dxf", "emf", "emz", "eps", "epsf", "epsi", "erf", "exe", "exr", "ff", "fit", "fits", "flif", "fts", "g3", "gem", "gif", "hdp", "hdr", "heic", "heics", "heif", "hif", "hpg", "hpgl", "icl", "ico", "iff", "iiq", "ilbm", "ima", "img", "inta",
    "j2c", "j2k", "jfi", "jfif", "jif", "jls", "jng", "jp2", "jpc", "jpe", "jpeg", "jpf", "jpg", "jpx", "jxl", "jxr", "k25", "kdc", "kla", "koa", "kra", "lbm", "mac", "mef", "mng", "mos", "mrw", "nef", "neo", "nrw", "ocx", "ora",
    "orf", "otc", "otf", "pam", "pbm", "pc1", "pc2", "pc3", "pcd", "pct", "pcx", "pdn", "pef", "pfm", "pgm", "phm", "pi1", "pi2", "pi3", "pic", "pict", "pix", "plt", "png", "pnm", "ppm", "ps", "psd", "psp", "pspimage", "psptube", "ptx", "qoi", "qtif", "raf",
    "ras", "rgb", "rgba", "rle", "rw2", "rwl", "scr", "sff", "sgi", "sr2", "srf", "srw", "sun", "svg", "svgz", "tga", "tif", "tiff", "ttc", "ttf", "txd", "vbn", "wad", "wal", "wbc", "wbmp", "wbz", "wdp", "webp", "wmf", "wmz", "wsq", "x3f",
    "xbm", "xcf", "xface", "xif", "xpm", "xwd",
];

/// Phim và nhạc mà ffmpeg (hoặc bộ phát nhạc MIDI của hệ điều hành) mở được.
pub const MEDIA: &[&str] = &[
    "3g2", "3gp", "aac", "ac3", "aif", "aifc", "aiff", "amr", "amv", "ape", "asf", "au", "avi", "caf", "divx", "dts", "dv", "f4v", "flac", "flc", "fli", "flic", "flv", "gxf", "ivf", "kar", "m1v", "m2t", "m2ts", "m2v", "m4a", "m4b", "m4r", "m4v", "mid",
    "midi", "mjpeg", "mjpg", "mka", "mkv", "mov", "mp1", "mp2", "mp3", "mp4", "mpa", "mpc", "mpe", "mpeg", "mpg", "mts", "mxf", "nut", "oga", "ogg", "ogm", "ogv", "opus", "qt", "ra", "ram", "rm", "rmi", "rmvb", "snd", "spx", "swf", "tak", "tta", "vob", "voc",
    "wav", "weba", "webm", "wma", "wmv", "wtv", "wv", "y4m",
];

const TABLES: &[&str] = &["csv", "ods", "tsv", "xlam", "xls", "xlsb", "xlsm", "xlsx"];

/// Sách và trang web; `txt` thì xem như chữ thường.
const BOOKS: &[&str] = &["azw", "azw3", "cbr", "cbz", "epub", "fb2", "fbz", "htm", "html", "markdown", "md", "mobi", "prc", "xhtml"];

const OFFICE: &[&str] = &["doc", "docx", "odp", "odt", "ppt", "pptx", "rtf"];

const ARCHIVES: &[&str] = &["001", "7z", "arj", "br", "bz2", "cab", "cpio", "deb", "gz", "iso", "jar", "lha", "lz", "lz4", "lzh", "lzma", "rar", "rpm", "tar", "tbz", "tbz2", "tgz", "tlz", "txz", "tzst", "udf", "xar", "xz", "z", "zip", "zipx", "zst"];

/// Chữ dù nội dung có thể mở đầu giống thứ khác.
const TEXTS: &[&str] = &["ass", "bat", "c", "cmd", "conf", "cpp", "cs", "css", "diz", "eml", "go", "h", "hpp", "ini", "java", "js", "json", "jsonl", "log", "lrc", "nfo", "php", "ps1", "py", "rb", "reg", "rs", "sh", "sql", "srt", "toml", "ts", "txt", "vtt", "xml", "yaml", "yml"];

/// Chỉ nhìn tên, để biết nên hiện biểu tượng hay ảnh nhỏ nào mà không phải mở file.
pub fn by_name(path: &Path) -> Option<Kind> {
    let extension = extension_of(path);
    let has = |list: &[&str]| list.contains(&extension.as_str());
    Some(match () {
        () if extension == "pdf" => Kind::Pdf,
        () if has(PICTURES) => Kind::Picture,
        () if has(MEDIA) => Kind::Media,
        () if has(TABLES) => Kind::Table,
        () if has(BOOKS) => Kind::Book,
        () if has(OFFICE) => Kind::Office,
        () if has(ARCHIVES) => Kind::Archive,
        () if has(TEXTS) => Kind::Text,
        () => return None,
    })
}

pub fn kind_of(path: &Path, head: &[u8]) -> Kind {
    let extension = extension_of(path);
    let named = by_name(path);
    let readable = crate::text::looks_like_text(head);
    match (named, by_content(head)) {
        // Nội dung nói rõ hơn tên: ảnh bị đổi tên, PDF lưu thành .ai...
        (_, Some(Kind::Pdf)) => Kind::Pdf,
        (Some(Kind::Picture), Some(Kind::Archive)) => Kind::Picture,
        (Some(Kind::Picture) | Some(Kind::Media) | Some(Kind::Text) | None, Some(kind)) => kind,
        // ".ts" là TypeScript hoặc phim; ".img" là ảnh đĩa hoặc hình; ".int", ".pic"... cũng hay là chữ.
        (Some(Kind::Picture), None) if readable && !is_written_picture(&extension) => Kind::Text,
        (Some(Kind::Text), None) if extension == "ts" && head.first() == Some(&0x47) && head.get(188) == Some(&0x47) => Kind::Media,
        (Some(Kind::Media), None) if readable && !matches!(extension.as_str(), "ram") => Kind::Text,
        (Some(kind), _) => kind,
        (None, None) if readable => Kind::Text,
        (None, None) => Kind::Bytes,
    }
}

/// Hình mà bản thân file là chữ.
fn is_written_picture(extension: &str) -> bool {
    matches!(extension, "ai" | "dxf" | "eps" | "epsf" | "epsi" | "hpg" | "hpgl" | "pam" | "pbm" | "pgm" | "plt" | "pnm" | "ppm" | "ps" | "svg" | "xbm" | "xface" | "xpm")
}

fn by_content(head: &[u8]) -> Option<Kind> {
    let at = |offset: usize, magic: &[u8]| head.get(offset..).is_some_and(|h| h.starts_with(magic));
    let pictures: &[&[u8]] = &[b"\x89PNG", b"\xff\xd8\xff", b"GIF87a", b"GIF89a", b"II*\0", b"MM\0*", b"8BPS", b"qoif", b"gimp xcf", b"AT&TFORM", b"\xffO\xffQ", b"FLIF", b"Paint Shop Pro", b"\x8aMNG", b"\x8bJNG", b"AC10", b"SIMPLE  =", b"\x76\x2f\x31\x01", b"PDN3"];
    let archives: &[&[u8]] = &[b"Rar!\x1a\x07", b"7z\xbc\xaf\x27\x1c", b"\xfd7zXZ\0", b"\x28\xb5\x2f\xfd", b"MSCF\0\0\0\0"];
    let media: &[&[u8]] = &[b"\x1a\x45\xdf\xa3", b"fLaC", b"OggS", b"ID3", b"FLV\x01", b"MThd", b"\x30\x26\xb2\x75\x8e\x66\xcf\x11"];
    let starts = |list: &[&[u8]]| list.iter().any(|m| head.starts_with(m));
    Some(match () {
        () if at(0, b"%PDF-") => Kind::Pdf,
        () if starts(pictures) || at(128, b"DICM") => Kind::Picture,
        () if starts(media) => Kind::Media,
        () if at(0, b"RIFF") => match head.get(8..12)? {
            b"WEBP" | b"ACON" => Kind::Picture,
            b"AVI " | b"WAVE" | b"RMID" => Kind::Media,
            _ => return None,
        },
        () if at(4, b"ftyp") => match head.get(8..12)? {
            b"avif" | b"avis" | b"heic" | b"heix" | b"heif" | b"mif1" | b"msf1" | b"crx " => Kind::Picture,
            _ => Kind::Media,
        },
        () if starts(archives) => Kind::Archive,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_wins_over_a_wrong_name() {
        let kind = |name: &str, head: &[u8]| kind_of(Path::new(name), head);
        assert_eq!(kind("a.txt", b"\x89PNG\r\n\x1a\n"), Kind::Picture);
        assert_eq!(kind("a.ai", b"%PDF-1.5\n"), Kind::Pdf);
        assert_eq!(kind("a.ts", b"export const a = 1;\n"), Kind::Text);
        let mut stream = vec![0u8; 400];
        (stream[0], stream[188]) = (0x47, 0x47);
        assert_eq!(kind("a.ts", &stream), Kind::Media);
        assert_eq!(kind("a.docx", b"PK\x03\x04"), Kind::Office);
        assert_eq!(kind("a", b"#!/bin/sh\necho\n"), Kind::Text);
        assert_eq!(kind("a", &[0, 1, 2, 3, 255, 0, 9]), Kind::Bytes);
        assert_eq!(kind("a.img", b"some notes\n"), Kind::Text);
        assert_eq!(kind("a.xpm", b"/* XPM */\nstatic char"), Kind::Picture);
        assert_eq!(kind("a", b"\0\0\0\x18ftypheic"), Kind::Picture);
        assert_eq!(kind("a.zip", b"PK\x03\x04"), Kind::Archive);
    }

    #[test]
    fn no_extension_is_in_two_groups() {
        let groups = [PICTURES, MEDIA, TABLES, BOOKS, OFFICE, ARCHIVES, TEXTS];
        let mut all: Vec<_> = groups.concat();
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(count, all.len());
    }
}
