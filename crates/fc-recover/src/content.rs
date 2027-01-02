//! Nhận ra nội dung theo vài byte đầu, để biết chỗ đoán có đúng là file cần tìm không.

/// Nội dung có hợp với đuôi file không; `None` khi loại file này không có dấu hiệu riêng.
pub fn fits(extension: &str, head: &[u8]) -> Option<bool> {
    let starts = |marks: &[&[u8]]| marks.iter().any(|m| head.starts_with(m));
    let at = |place: usize, mark: &[u8]| head.get(place..place + mark.len()) == Some(mark);
    Some(match extension {
        "jpg" | "jpeg" => starts(&[b"\xff\xd8\xff"]),
        "png" => starts(&[b"\x89PNG"]),
        "gif" => starts(&[b"GIF8"]),
        "bmp" => starts(&[b"BM"]),
        "webp" => at(8, b"WEBP"),
        "tif" | "tiff" | "nef" | "arw" | "dng" | "cr2" | "pef" | "srw" => starts(&[b"II*\0", b"MM\0*"]),
        "heic" | "heif" | "avif" | "mp4" | "m4v" | "m4a" | "mov" | "3gp" | "cr3" => at(4, b"ftyp") || at(4, b"moov") || at(4, b"mdat") || at(4, b"wide"),
        "psd" => starts(&[b"8BPS"]),
        "avi" => at(8, b"AVI "),
        "wav" => at(8, b"WAVE"),
        "mkv" | "webm" => starts(&[b"\x1aE\xdf\xa3"]),
        "wmv" | "wma" | "asf" => starts(&[b"\x30\x26\xb2\x75"]),
        "flv" => starts(&[b"FLV"]),
        "mp3" => starts(&[b"ID3"]) || head.len() > 1 && head[0] == 0xff && head[1] & 0xe0 == 0xe0,
        "flac" => starts(&[b"fLaC"]),
        "ogg" | "opus" => starts(&[b"OggS"]),
        "pdf" => head.windows(5).take(1024).any(|w| w == b"%PDF-"),
        "zip" | "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp" | "epub" | "apk" | "jar" => starts(&[b"PK"]),
        "doc" | "xls" | "ppt" | "msg" | "msi" => starts(&[b"\xd0\xcf\x11\xe0"]),
        "rar" => starts(&[b"Rar!"]),
        "7z" => starts(&[b"7z\xbc\xaf"]),
        "gz" | "tgz" => starts(&[b"\x1f\x8b"]),
        "exe" | "dll" => starts(&[b"MZ"]),
        "rtf" => starts(&[b"{\\rtf"]),
        "txt" | "csv" | "srt" | "json" | "xml" | "html" | "htm" | "md" | "ini" | "log" => !head.is_empty() && (starts(&[b"\xff\xfe", b"\xfe\xff"]) || !head.iter().take(512).any(|b| *b < 9 || (14..32).contains(b) && *b != 27)),
        _ => return None,
    })
}
