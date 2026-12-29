//! Sinh đường dẫn đầu ra từ mẫu tên file.

use std::path::{MAIN_SEPARATOR, Path};

/// Thông tin môi trường cần để điền mẫu (tách riêng để kiểm thử được).
#[derive(Clone, Debug, Default)]
pub struct TemplateContext {
    pub documents: String,
    pub music: String,
    pub videos: String,
    pub pictures: String,
    pub now: DateTime,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DateTime {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    pub hour: u16,
    pub minute: u16,
    pub second: u16,
    pub millisecond: u16,
}

pub fn extension_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// `index` bắt đầu từ 1; `count` là tổng số file đầu ra (PDF nhiều trang).
pub fn expand_template(
    template: &str,
    input: &Path,
    output_extension: &str,
    index: usize,
    count: usize,
    context: &TemplateContext,
) -> String {
    let input_extension =
        input.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    let file_name = input.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut parent = input.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    if !parent.ends_with(MAIN_SEPARATOR) {
        parent.push(MAIN_SEPARATOR);
    }
    // Mẫu viết trên Windows dùng "\"; trên macOS đó chỉ là một chữ trong tên file.
    let template = if MAIN_SEPARATOR == '\\' { template.to_owned() } else { template.replace('\\', "/") };
    let template = template.as_str();

    if template.is_empty() {
        return format!("{parent}{file_name}.{output_extension}");
    }

    let directories: Vec<&str> = parent[..parent.len() - 1].split(MAIN_SEPARATOR).collect();
    let folder = |path: &str| format!("{}{MAIN_SEPARATOR}", path.trim_end_matches(MAIN_SEPARATOR));

    // Duyệt một lượt thay vì thay thế dây chuyền, để tên file có chứa "(o)" không bị hiểu nhầm.
    let resolve = |token: &str| -> Option<String> {
        if let Some(format) = token.strip_prefix("d:") {
            return Some(format_date(format, &context.now).replace('/', "-").replace(':', "'"));
        }
        if let Some(depth) = token.strip_prefix('d').and_then(|n| n.parse::<usize>().ok()) {
            return directories.iter().rev().nth(depth).map(|d| d.to_string());
        }
        if let Some(depth) = token.strip_prefix('D').and_then(|n| n.parse::<usize>().ok()) {
            return directories.iter().rev().nth(depth).map(|d| d.to_uppercase());
        }
        Some(match token {
            "path" | "p" => parent.clone(),
            "filename" | "f" => file_name.clone(),
            "F" => file_name.to_uppercase(),
            "outputext" | "o" => output_extension.to_owned(),
            "O" => output_extension.to_uppercase(),
            "inputext" | "i" => input_extension.clone(),
            "I" => input_extension.to_uppercase(),
            "p:d" | "p:documents" => folder(&context.documents),
            "p:m" | "p:music" => folder(&context.music),
            "p:v" | "p:videos" => folder(&context.videos),
            "p:p" | "p:pictures" => folder(&context.pictures),
            "n:i" => index.to_string(),
            "n:c" => count.to_string(),
            _ => return None,
        })
    };

    let mut output = String::with_capacity(template.len() + parent.len() + file_name.len());
    let mut rest = template;
    while let Some(start) = rest.find('(') {
        output.push_str(&rest[..start]);
        rest = &rest[start..];
        let replacement = rest.find(')').and_then(|end| Some((end, resolve(&rest[1..end])?)));
        match replacement {
            Some((end, value)) => {
                output.push_str(&value);
                rest = &rest[end + 1..];
            }
            None => {
                output.push('(');
                rest = &rest[1..];
            }
        }
    }
    output.push_str(rest);
    output.push('.');
    output.push_str(output_extension);
    output
}

/// Tập con thường dùng của định dạng ngày .NET (`yyyy`, `MM`, `dd`, `HH`, `mm`, `ss`...).
fn format_date(format: &str, now: &DateTime) -> String {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];

    // Trong .NET, một chữ "d" đứng riêng nghĩa là ngày dạng ngắn.
    let format = if format == "d" { "yyyy-MM-dd" } else { format };

    let hour12 = if now.hour % 12 == 0 { 12 } else { now.hour % 12 };
    let mut output = String::new();
    let chars: Vec<char> = format.chars().collect();
    let mut position = 0;
    while position < chars.len() {
        let c = chars[position];
        let run = chars[position..].iter().take_while(|x| **x == c).count();
        position += run;
        let number = |value: u16| if run >= 2 { format!("{value:02}") } else { value.to_string() };
        let month = MONTHS.get(now.month.wrapping_sub(1) as usize).copied().unwrap_or("");
        match c {
            'y' if run <= 2 => output.push_str(&format!("{:02}", now.year % 100)),
            'y' => output.push_str(&format!("{:04}", now.year)),
            'M' if run == 3 => output.push_str(&month[..month.len().min(3)]),
            'M' if run >= 4 => output.push_str(month),
            'M' => output.push_str(&number(now.month)),
            'd' => output.push_str(&number(now.day)),
            'H' => output.push_str(&number(now.hour)),
            'h' => output.push_str(&number(hour12)),
            'm' => output.push_str(&number(now.minute)),
            's' => output.push_str(&number(now.second)),
            'f' => output.push_str(&format!("{:03}", now.millisecond)[..run.min(3)]),
            't' => {
                let suffix = if now.hour < 12 { "AM" } else { "PM" };
                output.push_str(&suffix[..run.min(2)]);
            }
            other => output.extend(std::iter::repeat_n(other, run)),
        }
    }
    output
}

/// Đường dẫn tuyệt đối (ổ đĩa hoặc UNC), không ký tự cấm, tên file không bắt đầu bằng dấu chấm.
#[cfg(windows)]
pub fn is_valid_path(path: &str) -> bool {
    let bytes = path.as_bytes();
    let rest = if bytes.len() > 3 && bytes[0].is_ascii_alphabetic() && &bytes[1..3] == b":\\" {
        &path[3..]
    } else if let Some(unc) = path.strip_prefix("\\\\") {
        unc
    } else {
        return false;
    };

    let segment_ok = |s: &str| {
        !s.is_empty() && !s.chars().any(|c| matches!(c, '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c < ' ')
    };
    let segments: Vec<&str> = rest.split('\\').collect();
    segments.iter().all(|s| segment_ok(s)) && segments.last().is_some_and(|s| !s.starts_with('.'))
}

/// Đường dẫn tuyệt đối, không có phần nào trống, tên file không bắt đầu bằng dấu chấm. macOS cho dùng gần như mọi ký tự.
#[cfg(not(windows))]
pub fn is_valid_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix('/') else { return false };
    let segments: Vec<&str> = rest.split('/').collect();
    segments.iter().all(|s| !s.is_empty() && !s.chars().any(|c| c < ' ')) && segments.last().is_some_and(|s| !s.starts_with('.'))
}

/// Thêm " (2)", " (3)"... cho tới khi `taken` trả về `false`.
pub fn unique_path(path: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(path) {
        return path.to_owned();
    }
    let name_start = path.rfind(MAIN_SEPARATOR).map_or(0, |i| i + 1);
    let dot = path[name_start..].rfind('.').map_or(path.len(), |i| name_start + i);
    let (base, extension) = path.split_at(dot);
    (2u32..)
        .map(|n| format!("{base} ({n}){extension}"))
        .find(|candidate| !taken(candidate))
        .expect("luôn tìm được tên trống")
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn templates_and_names() {
        let context = TemplateContext { music: "/Users/a/Nhạc".into(), ..Default::default() };
        let expand = |template: &str| expand_template(template, Path::new("/Users/a/Artist/Album/Song: 1.Wav"), "mp3", 2, 10, &context);
        assert_eq!(expand(""), "/Users/a/Artist/Album/Song: 1.mp3");
        assert_eq!(expand(r"(p:m)(d1)\(D0)\(F) (i)-(O)"), "/Users/a/Nhạc/Artist/ALBUM/SONG: 1 Wav-MP3.mp3");
        assert!(is_valid_path("/a/b: c?.mp3") && is_valid_path("/Ảnh đẹp/é.jpg"));
        for wrong in ["b.mp3", "", "/a/.mp3", "/a//b.mp3", "/a/"] {
            assert!(!is_valid_path(wrong), "{wrong}");
        }
        let taken = ["/x.y/a.mp3", "/x.y/a (2).mp3", "/x.y/noext"];
        assert_eq!(unique_path(taken[0], |p| taken.contains(&p)), "/x.y/a (3).mp3");
        assert_eq!(unique_path(taken[2], |p| taken.contains(&p)), "/x.y/noext (2)");
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    fn expand(template: &str, input: &str) -> String {
        let context = TemplateContext {
            music: "D:\\Nhạc".into(),
            now: DateTime { year: 2026, month: 3, day: 7, hour: 15, minute: 4, second: 9, millisecond: 7 },
            ..Default::default()
        };
        expand_template(template, Path::new(input), "mp3", 2, 10, &context)
    }

    #[test]
    fn templates() {
        let input = r"C:\Music\Artist\Album\Song.Wav";
        assert_eq!(expand("(p)(f)", input), r"C:\Music\Artist\Album\Song.mp3");
        assert_eq!(expand("", input), r"C:\Music\Artist\Album\Song.mp3");
        assert_eq!(expand(r"(p:m)(d1)\(D0)\(F) (i)-(O)", input), r"D:\Nhạc\Artist\ALBUM\SONG Wav-MP3.mp3");
        assert_eq!(expand("(p)(f) (n:i) of (n:c)", input), r"C:\Music\Artist\Album\Song 2 of 10.mp3");
        assert_eq!(expand("(p)(d:yyyy-MM-dd HH:mm)", input), r"C:\Music\Artist\Album\2026-03-07 15'04.mp3");
        assert_eq!(expand("(p)(f) (+1st)", input), r"C:\Music\Artist\Album\Song (+1st).mp3");
        assert_eq!(expand("(p)((f))", input), r"C:\Music\Artist\Album\(Song).mp3");
    }

    #[test]
    fn file_name_is_not_reinterpreted() {
        assert_eq!(expand("(p)(f)", r"C:\a (o).b.wav"), r"C:\a (o).b.mp3");
    }

    #[test]
    fn validity() {
        assert!(is_valid_path(r"C:\a\b.mp3"));
        assert!(is_valid_path(r"\\server\share\b.mp3"));
        assert!(is_valid_path(r"C:\Ảnh đẹp\é.jpg"));
        assert!(!is_valid_path(r"C:\a\.mp3"));
        assert!(!is_valid_path(r"C:\a?\b.mp3"));
        assert!(!is_valid_path(r"C:\\b.mp3"));
        assert!(!is_valid_path("b.mp3"));
        assert!(!is_valid_path(""));
    }

    #[test]
    fn unique_names() {
        let taken = [r"C:\x.y\a.mp3", r"C:\x.y\a (2).mp3", r"C:\x.y\noext"];
        assert_eq!(unique_path(taken[0], |p| taken.contains(&p)), r"C:\x.y\a (3).mp3");
        assert_eq!(unique_path(taken[2], |p| taken.contains(&p)), r"C:\x.y\noext (2)");
    }
}
