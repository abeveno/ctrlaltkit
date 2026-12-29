//! Mẫu tên file, dùng cùng tên biến với LosslessCut.

use std::path::{Path, PathBuf};

use crate::segments::Segment;
use crate::time::file_clock;

pub const SEGMENT: &str = "${FILENAME}-${CUT_FROM}-${CUT_TO}${SEG_SUFFIX}";
pub const MERGED: &str = "${FILENAME}-cut-merged";
pub const FILES: &str = "${FILENAME}-merged";

pub const VARIABLES: [(&str, &str, &str); 11] = [
    ("FILENAME", "source file name", "tên file gốc"),
    ("SEG_NUM", "segment number", "số thứ tự đoạn"),
    ("SELECTED_SEG_NUM", "number among the exported segments", "số thứ tự trong các đoạn được xuất"),
    ("SEG_LABEL", "segment label", "nhãn đoạn"),
    ("SEG_SUFFIX", "label or number, with a dash", "nhãn hoặc số thứ tự, kèm gạch nối"),
    ("CUT_FROM", "start time", "giờ bắt đầu"),
    ("CUT_TO", "end time", "giờ kết thúc"),
    ("CUT_DURATION", "length", "độ dài"),
    ("SEG_TAGS.XX", "tag XX of the segment", "thẻ XX của đoạn"),
    ("EPOCH_MS", "current time in milliseconds", "thời điểm hiện tại, mili giây"),
    ("EXT", "extension with a dot (added automatically)", "đuôi file kèm dấu chấm (tự thêm)"),
];

pub struct Values<'a> {
    pub source: &'a Path,
    pub extension: &'a str,
    /// Đoạn, số thứ tự của nó, số thứ tự trong các đoạn được xuất, và số chữ số cần dùng.
    pub segment: Option<(&'a Segment, usize, usize, usize)>,
}

/// Bỏ ký tự Windows không cho phép trong tên file.
pub fn safe(text: &str) -> String {
    let text: String = text.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c }).collect();
    text.trim_matches([' ', '.']).to_owned()
}

fn value(name: &str, values: &Values) -> Option<String> {
    let segment = values.segment;
    let number = |n: usize, width: usize| format!("{n:0width$}");
    Some(match name {
        // Trên macOS tên file chứa được cả dấu \\ và dấu hai chấm.
        "FILENAME" => values.source.file_stem().map_or_else(String::new, |s| safe(&s.to_string_lossy())),
        "EXT" => format!(".{}", values.extension),
        "EPOCH_MS" => std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis()).to_string(),
        "SEG_NUM" => segment.map_or_else(String::new, |(_, n, _, w)| number(n, w)),
        "SELECTED_SEG_NUM" => segment.map_or_else(String::new, |(_, _, n, w)| number(n, w)),
        "SEG_NUM_INT" => segment.map_or_else(String::new, |(_, n, _, _)| n.to_string()),
        "SELECTED_SEG_NUM_INT" => segment.map_or_else(String::new, |(_, _, n, _)| n.to_string()),
        "SEG_LABEL" => segment.map_or_else(String::new, |(s, ..)| safe(&s.name)),
        "SEG_SUFFIX" => match segment {
            Some((s, ..)) if !s.name.trim().is_empty() => format!("-{}", safe(&s.name)),
            Some((_, n, _, w)) => format!("-seg{}", number(n, w)),
            None => String::new(),
        },
        "CUT_FROM" => segment.map_or_else(String::new, |(s, ..)| file_clock(s.start)),
        "CUT_TO" => segment.map_or_else(String::new, |(s, ..)| file_clock(s.end.unwrap_or(s.start))),
        "CUT_DURATION" => segment.map_or_else(String::new, |(s, ..)| file_clock(s.length())),
        _ => {
            let tag = name.strip_prefix("SEG_TAGS.")?;
            segment.and_then(|(s, ..)| s.tags.get(tag)).map_or_else(String::new, |t| safe(t))
        }
    })
}

/// Thay biến trong mẫu, trả đường dẫn tương đối. `None` nếu có biến lạ hoặc tên không dùng được.
pub fn expand(template: &str, values: &Values) -> Option<PathBuf> {
    let mut text = String::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once("${") {
        let (name, next) = after.split_once('}')?;
        text += before;
        text += &value(name.trim(), values)?;
        rest = next;
    }
    text += rest;
    let extension = format!(".{}", values.extension);
    let text = text.strip_suffix(&extension).unwrap_or(&text);

    // Dấu / tạo thư mục con; mỗi phần đều được làm sạch nên không ra ngoài thư mục đích được.
    let parts: Vec<String> = text.split(['/', '\\']).map(safe).filter(|p| !p.is_empty()).collect();
    let (name, folders) = parts.split_last()?;
    // Giới hạn tên file của Windows là 255; chừa chỗ cho số thứ tự và đuôi file.
    let name: String = name.chars().take(200).collect();
    let mut path: PathBuf = folders.iter().collect();
    path.push(format!("{}{extension}", name.trim_end()));
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expanding() {
        let mut segment = Segment::new(1.5, 63.25);
        let source = Path::new("phim/Tập 1.mp4");
        fn values<'a>(source: &'a Path, segment: &'a Segment) -> Values<'a> {
            Values { source, extension: "mp4", segment: Some((segment, 3, 2, 2)) }
        }
        assert_eq!(expand(SEGMENT, &values(source, &segment)).unwrap(), Path::new("Tập 1-00.00.01.500-00.01.03.250-seg03.mp4"));
        segment.name = " a/b: c? ".into();
        segment.tags.insert("loai".into(), "..".into());
        assert_eq!(expand("${SEG_LABEL}/${SEG_TAGS.loai}/${SELECTED_SEG_NUM_INT}${SEG_SUFFIX}${EXT}", &values(source, &segment)).unwrap(), Path::new("a_b_ c_").join("2-a_b_ c_.mp4"));
        assert_eq!(expand("../../${FILENAME}", &values(source, &segment)).unwrap(), Path::new("Tập 1.mp4"));
        assert_eq!(expand("${NOPE}", &values(source, &segment)), None);
        assert_eq!(expand("${FILENAME", &values(source, &segment)), None);
        assert_eq!(expand("${SEG_TAGS.x}", &values(source, &segment)), None);
        assert_eq!(expand(MERGED, &Values { source, extension: "mkv", segment: None }).unwrap(), Path::new("Tập 1-cut-merged.mkv"));
    }
}
