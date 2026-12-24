//! Đọc và ghi danh sách đoạn cắt bằng các định dạng của chương trình khác.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result, bail};
use fc_capture::tr;
use fc_model::paths::extension_of;
use serde::Deserialize;

use crate::media::Media;
use crate::run::{self, Control};
use crate::segments::{Segment, clean, invert, sort};
use crate::time::{clock, parse, parse_timecode};

/// Đuôi file đọc được.
pub const READABLE: [&str; 13] = ["llc", "csv", "tsv", "txt", "edl", "srt", "vtt", "cue", "pbf", "cutlist", "xml", "fcpxml", "otio"];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Llc,
    Csv,
    CsvClock,
    Tsv,
    Srt,
    Youtube,
    Chapters,
}

impl Format {
    pub const ALL: [Format; 7] = [Format::Llc, Format::Csv, Format::CsvClock, Format::Tsv, Format::Srt, Format::Youtube, Format::Chapters];

    pub fn name(self) -> &'static str {
        match self {
            Format::Llc => tr("LosslessCut project (.llc)", "Dự án LosslessCut (.llc)"),
            Format::Csv => tr("CSV, times in seconds", "CSV, giờ tính bằng giây"),
            Format::CsvClock => tr("CSV, times as HH:MM:SS", "CSV, giờ dạng HH:MM:SS"),
            Format::Tsv => tr("Tab separated text (.tsv)", "Văn bản cách bằng tab (.tsv)"),
            Format::Srt => tr("Subtitles (.srt)", "Phụ đề (.srt)"),
            Format::Youtube => tr("YouTube chapters (.txt)", "Chương YouTube (.txt)"),
            Format::Chapters => tr("FFmpeg chapters (.txt)", "Chương FFmpeg (.txt)"),
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Llc => "llc",
            Format::Csv | Format::CsvClock => "csv",
            Format::Tsv => "tsv",
            Format::Srt => "srt",
            Format::Youtube | Format::Chapters => "txt",
        }
    }
}

/// UTF-8, hoặc UTF-16 có dấu đầu file (PotPlayer ghi kiểu này).
fn decode(bytes: &[u8]) -> String {
    let wide = |from: fn([u8; 2]) -> u16| String::from_utf16_lossy(&bytes[2..].chunks_exact(2).map(|c| from([c[0], c[1]])).collect::<Vec<_>>());
    match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes).trim_start_matches('\u{feff}').to_owned(),
    }
}

pub fn import_file(path: &Path, duration: f64, fps: f64) -> Result<Vec<Segment>> {
    let bytes = std::fs::read(path).with_context(|| format!("{} {}", tr("Cannot open", "Không mở được"), path.display()))?;
    import(&extension_of(path), &decode(&bytes), duration, fps)
}

/// `extension` quyết định cách đọc; `fps` dùng cho định dạng ghi giờ bằng số khung hình.
pub fn import(extension: &str, text: &str, duration: f64, fps: f64) -> Result<Vec<Segment>> {
    let found = match extension {
        "llc" => read_llc(text)?.segments,
        "csv" => read_table(text, ',')?,
        "tsv" => read_table(text, '\t')?,
        "txt" => read_text(text, duration),
        "edl" if text.lines().any(|l| cmx_event(l, fps).is_some()) => read_cmx(text, fps),
        "edl" => read_mplayer(text, duration),
        "srt" | "vtt" => read_subtitles(text),
        "cue" => until_next(read_cue(text), duration),
        "pbf" => read_potplayer(text),
        "cutlist" => read_cutlist(text),
        "xml" | "fcpxml" => read_xml(text)?,
        "otio" => read_otio(text)?,
        _ => bail!("{} .{extension}", tr("This list format is not supported:", "Chưa hỗ trợ định dạng danh sách này:")),
    };
    let found = clean(found, duration);
    if found.is_empty() {
        bail!(tr("No cut point in this file fits the open video.", "Trong file này không có mốc nào hợp với video đang mở."));
    }
    Ok(found)
}

pub fn export(format: Format, segments: &[Segment], media: &Path) -> String {
    let number = |t: f64| format!("{:.6}", t).trim_end_matches('0').trim_end_matches('.').to_owned();
    let table = |separator: char, time: &dyn Fn(f64) -> String| {
        let mut text = String::new();
        for s in segments {
            text += &format!("{}{separator}{}{separator}{}\n", time(s.start), s.end.map_or_else(String::new, time), field(&s.name, separator));
        }
        text
    };
    match format {
        Format::Llc => write_llc(segments, media),
        Format::Csv => table(',', &number),
        Format::CsvClock => table(',', &clock),
        Format::Tsv => table('\t', &number),
        Format::Srt => {
            let time = |t: f64| clock(t).replace('.', ",");
            let cut = segments.iter().filter_map(|s| Some((s.start, s.end?, &s.name)));
            cut.enumerate().fold(String::new(), |text, (i, (a, b, name))| text + &format!("{}\n{} --> {}\n{}\n\n", i + 1, time(a), time(b), if name.is_empty() { "-" } else { name.as_str() }))
        }
        Format::Youtube => segments.iter().enumerate().fold(String::new(), |text, (i, s)| {
            let seconds = s.start.floor() as u64;
            let hours = if seconds >= 3600 { format!("{}:", seconds / 3600) } else { String::new() };
            let name = if s.name.trim().is_empty() { format!("{} {}", tr("Part", "Phần"), i + 1) } else { s.name.replace('\n', " ") };
            text + &format!("{hours}{:02}:{:02} {name}\n", seconds / 60 % 60, seconds % 60)
        }),
        Format::Chapters => {
            let chapters: Vec<_> = segments.iter().filter_map(|s| Some(crate::media::Chapter { start: s.start, end: s.end?, title: s.name.clone() })).collect();
            crate::export::chapter_file(&chapters)
        }
    }
}

// ---- Dự án LosslessCut ----

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LlcFile {
    #[serde(default)]
    version: f64,
    #[serde(default)]
    media_file_name: Option<String>,
    #[serde(default)]
    cut_segments: Vec<LlcSegment>,
}

#[derive(Deserialize)]
struct LlcSegment {
    #[serde(default)]
    start: Option<f64>,
    #[serde(default)]
    end: Option<f64>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    tags: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default)]
    selected: Option<bool>,
}

pub struct Project {
    pub media_file_name: Option<String>,
    pub segments: Vec<Segment>,
}

pub fn read_llc(text: &str) -> Result<Project> {
    let file: Option<LlcFile> = crate::json5::parse(text).and_then(|v| serde_json::from_value(v).ok());
    let file = file.context(tr("This is not a LosslessCut project.", "Đây không phải dự án LosslessCut."))?;
    let segments = file
        .cut_segments
        .into_iter()
        .map(|s| Segment {
            start: s.start.unwrap_or(0.0),
            // Bản 1 dùng `end` trống để chỉ "tới hết file"; bản 2 dùng nó cho mốc đánh dấu.
            end: if file.version < 2.0 { Some(s.end.unwrap_or(f64::MAX)) } else { s.end },
            name: s.name.unwrap_or_default(),
            tags: s.tags.unwrap_or_default().into_iter().map(|(k, v)| (k, v.as_str().map_or_else(|| v.to_string(), str::to_owned))).collect(),
            selected: s.selected.unwrap_or(true),
        })
        .collect();
    Ok(Project { media_file_name: file.media_file_name, segments })
}

fn write_llc(segments: &[Segment], media: &Path) -> String {
    let list: Vec<serde_json::Value> = segments
        .iter()
        .map(|s| {
            let mut item = serde_json::json!({ "start": s.start, "name": s.name });
            if let Some(end) = s.end {
                item["end"] = end.into();
            }
            if !s.tags.is_empty() {
                item["tags"] = serde_json::json!(s.tags);
            }
            if !s.selected {
                item["selected"] = false.into();
            }
            item
        })
        .collect();
    let name = media.file_name().map(|n| n.to_string_lossy().into_owned());
    let project = serde_json::json!({ "version": 2, "mediaFileName": name, "cutSegments": list });
    serde_json::to_string_pretty(&project).unwrap_or_default() + "\n"
}

// ---- Bảng ----

fn field(text: &str, separator: char) -> String {
    if text.contains([separator, '"', '\n', '\r']) { format!("\"{}\"", text.replace('"', "\"\"")) } else { text.to_owned() }
}

/// Tách bảng, hiểu ô trong ngoặc kép (có thể chứa xuống dòng).
fn cells(text: &str, separator: char) -> Vec<Vec<String>> {
    let (mut rows, mut row, mut cell, mut inside) = (Vec::new(), Vec::new(), String::new(), false);
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if inside && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' if inside => inside = false,
            '"' if cell.trim().is_empty() => {
                cell.clear();
                inside = true;
            }
            '\n' if !inside => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            '\r' if !inside => {}
            c if c == separator && !inside => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    row.push(cell);
    rows.push(row);
    rows.retain(|r: &Vec<String>| r.iter().any(|c| !c.trim().is_empty()));
    rows
}

fn read_table(text: &str, separator: char) -> Result<Vec<Segment>> {
    // Excel ở nhiều nước ghi CSV bằng dấu chấm phẩy.
    let separator = if separator == ',' && !text.contains(',') && text.contains(';') { ';' } else { separator };
    let mut found = Vec::new();
    for (index, row) in cells(text, separator).iter().enumerate() {
        let cell = |i: usize| row.get(i).map_or("", |c| c.trim());
        let start = if cell(0).is_empty() { Some(0.0) } else { parse(cell(0)) };
        let end = if cell(1).is_empty() { Some(None) } else { parse(cell(1)).map(Some) };
        match (start, end) {
            (Some(start), Some(end)) => {
                let mut segment = Segment::marker(start).named(cell(2));
                segment.end = end;
                found.push(segment);
            }
            // Dòng đầu có thể là tiêu đề cột.
            _ if index == 0 => {}
            _ => bail!("{} {}: {}", tr("Cannot read line", "Không đọc được dòng"), index + 1, row.join(" ")),
        }
    }
    Ok(found)
}

// ---- Danh sách mốc dạng chữ ----

/// Mỗi mốc kéo dài tới mốc kế tiếp.
fn until_next(mut marks: Vec<Segment>, duration: f64) -> Vec<Segment> {
    sort(&mut marks);
    for index in 0..marks.len() {
        marks[index].end = Some(marks.get(index + 1).map_or(duration, |n| n.start));
    }
    marks
}

fn read_text(text: &str, duration: f64) -> Vec<Segment> {
    if text.trim_start().starts_with(";FFMETADATA") {
        return read_ffmetadata(text);
    }
    if text.lines().any(|l| l.contains('\t')) {
        if let Ok(rows) = read_table(text, '\t') {
            return rows;
        }
    }
    let marks = text.lines().filter_map(|line| {
        // Mốc giờ có thể đứng đầu, đứng cuối, hoặc nằm trong ngoặc.
        let is_time = |w: &str| w.contains(':') && parse(w).is_some();
        let bare = |w: &str| w.trim_matches(['(', ')', '[', ']', '-', '–', ',']).to_owned();
        let words: Vec<&str> = line.split_whitespace().collect();
        let at = words.iter().position(|w| is_time(&bare(w)))?;
        let name = [&words[..at], &words[at + 1..]].concat().join(" ");
        let name = name.trim_matches(|c: char| c.is_whitespace() || "-–—:|•".contains(c));
        Some(Segment::marker(parse(&bare(words[at]))?).named(name))
    });
    until_next(marks.collect(), duration)
}

fn read_ffmetadata(text: &str) -> Vec<Segment> {
    let mut found: Vec<(f64, Option<f64>, Option<f64>, String)> = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with('[') {
            inside = line.starts_with("[CHAPTER]");
            if inside {
                found.push((1e-9, None, None, String::new()));
            }
        } else if let (true, Some(item), Some((key, value))) = (inside, found.last_mut(), line.split_once('=')) {
            match key {
                "TIMEBASE" => {
                    if let Some((a, b)) = value.split_once('/').and_then(|(a, b)| Some((a.parse::<f64>().ok()?, b.parse::<f64>().ok()?))) {
                        item.0 = a / b;
                    }
                }
                "START" => item.1 = value.parse().ok(),
                "END" => item.2 = value.parse().ok(),
                "title" => item.3 = value.replace('\\', ""),
                _ => {}
            }
        }
    }
    found.into_iter().filter_map(|(base, a, b, name)| Some(Segment::new(a? * base, b? * base).named(name))).collect()
}

/// Dùng chung cho SRT và WebVTT.
/// Đọc một track phụ đề dạng chữ trong file; mỗi câu là một đoạn, chữ nằm ở tên đoạn.
pub fn subtitles_of(media: &Media, stream: usize, control: &Control) -> Result<Vec<Segment>> {
    let mut command = run::command(&run::ffmpeg()?);
    command.args(["-loglevel", "error", "-copyts", "-i"]).arg(&media.path);
    command.args(["-map", &format!("0:{stream}"), "-c:s", "srt", "-f", "srt"]);
    let mut bytes = Vec::new();
    run::pipe(&mut command, 1 << 14, |block| {
        bytes.extend_from_slice(block);
        !control.is_canceled()
    })?;
    control.check()?;
    let mut cues = read_subtitles(&String::from_utf8_lossy(&bytes));
    for cue in &mut cues {
        cue.start -= media.start;
        cue.end = cue.end.map(|e| e - media.start);
    }
    Ok(cues)
}

pub fn read_subtitles(text: &str) -> Vec<Segment> {
    let mut found: Vec<Segment> = Vec::new();
    let mut open = false;
    for line in text.lines().map(str::trim) {
        if let Some((a, b)) = line.split_once("-->") {
            let end = b.split_whitespace().next().unwrap_or_default();
            open = false;
            if let (Some(a), Some(b)) = (parse(a), parse(end)) {
                found.push(Segment::new(a, b));
                open = true;
            }
        } else if line.is_empty() {
            open = false;
        } else if let (true, Some(last)) = (open, found.last_mut()) {
            if !last.name.is_empty() {
                last.name.push('\n');
            }
            last.name += line;
        }
    }
    found
}

fn read_cue(text: &str) -> Vec<Segment> {
    let mut found = Vec::new();
    let mut title = String::new();
    let mut in_track = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with("TRACK ") {
            in_track = true;
            title.clear();
        } else if let Some(rest) = line.strip_prefix("TITLE ").filter(|_| in_track) {
            title = rest.trim_matches('"').to_owned();
        } else if let Some(rest) = line.strip_prefix("INDEX 01 ") {
            // phút:giây:khung, 75 khung mỗi giây.
            let parts: Vec<f64> = rest.split(':').filter_map(|p| p.trim().parse().ok()).collect();
            if let [m, s, f] = parts[..] {
                found.push(Segment::marker(m * 60.0 + s + f / 75.0).named(title.clone()));
            }
        }
    }
    found
}

fn read_potplayer(text: &str) -> Vec<Segment> {
    // 0=1234*Tên*mã ảnh
    let line = |l: &str| {
        let (index, rest) = l.split_once('=')?;
        index.trim().parse::<u32>().ok()?;
        let mut parts = rest.split('*');
        let ms = parts.next()?.trim().parse::<f64>().ok()?;
        Some(Segment::marker(ms / 1000.0).named(parts.next().unwrap_or_default()))
    };
    text.lines().filter_map(line).collect()
}

fn read_cutlist(text: &str) -> Vec<Segment> {
    let mut found: Vec<(Option<f64>, Option<f64>)> = Vec::new();
    let mut inside = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            inside = line.to_ascii_lowercase().starts_with("[cut") && line.trim_end_matches(']').ends_with(|c: char| c.is_ascii_digit());
            if inside {
                found.push((None, None));
            }
        } else if let (true, Some(item), Some((key, value))) = (inside, found.last_mut(), line.split_once('=')) {
            match key.trim().to_ascii_lowercase().as_str() {
                "start" => item.0 = value.trim().parse().ok(),
                "duration" => item.1 = value.trim().parse().ok(),
                _ => {}
            }
        }
    }
    found.into_iter().filter_map(|(a, d)| Some(Segment::new(a?, a? + d?))).collect()
}

// ---- EDL ----

/// Mỗi dòng là một đoạn cần bỏ khi phát, nên kết quả là phần còn lại.
fn read_mplayer(text: &str, duration: f64) -> Vec<Segment> {
    let mut skipped = Vec::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if let [a, b, action, ..] = words[..] {
            // 0 là bỏ, 3 là quảng cáo; 1 (tắt tiếng) và 2 (đổi cảnh) không cắt gì.
            if let (Ok(a), Ok(b), "0" | "3") = (a.parse(), b.parse(), action) {
                skipped.push(Segment::new(a, b));
            }
        }
    }
    if skipped.is_empty() { skipped } else { invert(&skipped, duration) }
}

fn cmx_event(line: &str, fps: f64) -> Option<Segment> {
    let words: Vec<&str> = line.split_whitespace().collect();
    words.first()?.parse::<u32>().ok()?;
    let times: Vec<&str> = words.iter().copied().filter(|w| w.split([':', ';']).count() == 4).collect();
    let [a, b, _, _] = times[..] else { return None };
    Some(Segment::new(parse_timecode(a, fps)?, parse_timecode(b, fps)?))
}

fn read_cmx(text: &str, fps: f64) -> Vec<Segment> {
    let mut found: Vec<Segment> = Vec::new();
    for line in text.lines() {
        if let Some(event) = cmx_event(line, fps) {
            // Một đoạn thường có dòng riêng cho hình và cho từng kênh tiếng.
            if found.last().is_none_or(|l| l.range() != event.range()) {
                found.push(event);
            }
        } else if let (Some(name), Some(last)) = (line.split_once("FROM CLIP NAME:").map(|(_, n)| n.trim()), found.last_mut()) {
            last.name = name.to_owned();
        }
    }
    found
}

// ---- Trình dựng phim ----

/// `1001/30000s` hoặc `5s`
fn rational(text: &str) -> Option<f64> {
    let text = text.trim().strip_suffix('s')?;
    match text.split_once('/') {
        Some((a, b)) => Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok().filter(|b| *b != 0.0)?),
        None => text.parse().ok(),
    }
}

fn read_xml(text: &str) -> Result<Vec<Segment>> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let document = roxmltree::Document::parse_with_options(text, options).context(tr("This XML file is damaged.", "File XML bị hỏng."))?;
    let root = document.root_element();
    if root.has_tag_name("fcpxml") {
        let clips = root.descendants().filter(|n| ["asset-clip", "clip", "video"].iter().any(|t| n.has_tag_name(*t)));
        return Ok(clips
            .filter_map(|n| {
                let start = n.attribute("start").map_or(Some(0.0), rational)?;
                Some(Segment::new(start, start + rational(n.attribute("duration")?)?).named(n.attribute("name").unwrap_or_default()))
            })
            .collect());
    }
    // Final Cut Pro 7 / Premiere / DaVinci Resolve
    let child = |n: roxmltree::Node, name: &str| n.children().find(|c| c.has_tag_name(name)).and_then(|c| c.text()).map(|t| t.trim().to_owned());
    let rate = |n: roxmltree::Node| {
        // Không ghi ở đoạn thì lấy của chuỗi chứa nó.
        n.ancestors().find_map(|a| {
            let rate = a.children().find(|c| c.has_tag_name("rate"))?;
            let base: f64 = child(rate, "timebase")?.parse().ok()?;
            Some(if child(rate, "ntsc").is_some_and(|t| t.eq_ignore_ascii_case("true")) { base * 1000.0 / 1001.0 } else { base })
        })
    };
    let clips = |kind: &str| {
        let items = root.descendants().filter(|n| n.has_tag_name("clipitem") && n.ancestors().any(|a| a.has_tag_name(kind)));
        items
            .filter_map(|n| {
                let fps = rate(n).filter(|f| *f > 0.0)?;
                let time = |name: &str| child(n, name)?.parse::<f64>().ok().filter(|f| *f >= 0.0).map(|f| f / fps);
                Some(Segment::new(time("in")?, time("out")?).named(child(n, "name").unwrap_or_default()))
            })
            .collect::<Vec<_>>()
    };
    let video = clips("video");
    Ok(if video.is_empty() { clips("audio") } else { video })
}

fn read_otio(text: &str) -> Result<Vec<Segment>> {
    use serde_json::Value;
    fn time(value: &Value) -> Option<f64> {
        let rate = value["rate"].as_f64().filter(|r| *r > 0.0)?;
        Some(value["value"].as_f64()? / rate)
    }
    fn walk(value: &Value, kind: &str, inside: bool, found: &mut Vec<Segment>) {
        let schema = value["OTIO_SCHEMA"].as_str().unwrap_or_default();
        let inside = if schema.starts_with("Track.") { value["kind"].as_str() == Some(kind) } else { inside };
        if schema.starts_with("Clip.") && inside {
            let range = &value["source_range"];
            if let (Some(start), Some(length)) = (time(&range["start_time"]), time(&range["duration"])) {
                found.push(Segment::new(start, start + length).named(value["name"].as_str().unwrap_or_default()));
            }
        }
        for child in [&value["tracks"], &value["children"]] {
            match child {
                Value::Array(items) => items.iter().for_each(|i| walk(i, kind, inside, found)),
                Value::Object(_) => walk(child, kind, inside, found),
                _ => {}
            }
        }
    }
    let root: Value = serde_json::from_str(text).context(tr("This OTIO file is damaged.", "File OTIO bị hỏng."))?;
    let mut found = Vec::new();
    for kind in ["Video", "Audio"] {
        walk(&root, kind, false, &mut found);
        if !found.is_empty() {
            break;
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(extension: &str, text: &str) -> Vec<(f64, Option<f64>, String)> {
        let round = |t: f64| (t * 1000.0).round() / 1000.0;
        import(extension, text, 100.0, 25.0).unwrap().into_iter().map(|s| (round(s.start), s.end.map(round), s.name)).collect()
    }

    fn cut(a: f64, b: f64, name: &str) -> (f64, Option<f64>, String) {
        (a, Some(b), name.into())
    }

    #[test]
    fn projects_from_losslesscut() {
        let text = "{\n  version: 2,\n  mediaFileName: 'phim.mp4',\n  cutSegments: [\n    { start: 1.5, end: 3, name: 'Một \\'a\\'', tags: { loai: 'x' } },\n    { start: 5, name: '', selected: false },\n  ],\n}\n";
        let project = read_llc(text).unwrap();
        assert_eq!(project.media_file_name.as_deref(), Some("phim.mp4"));
        assert_eq!((project.segments[0].name.as_str(), project.segments[0].tags["loai"].as_str()), ("Một 'a'", "x"));
        assert_eq!((project.segments[1].end, project.segments[1].selected), (None, false));
        assert_eq!(read("llc", "{version:1,cutSegments:[{name:'a'},{start:10}]}"), [cut(0.0, 100.0, "a"), cut(10.0, 100.0, "")]);
        assert!(import("llc", "[1,2", 10.0, 25.0).is_err());
    }

    #[test]
    fn our_files_read_back() {
        let mut segments = vec![Segment::new(1.25, 3.5).named("a, \"b\"\nc"), Segment::new(10.0, 20.0), Segment::marker(30.0).named("mốc")];
        segments[1].selected = false;
        segments[0].tags.insert("k".into(), "v".into());
        assert_eq!(read_llc(&export(Format::Llc, &segments, Path::new("x.mp4"))).unwrap().segments, segments);
        for format in [Format::Csv, Format::CsvClock, Format::Tsv] {
            let back = read(format.extension(), &export(format, &segments, Path::new("")));
            assert_eq!(back, [cut(1.25, 3.5, "a, \"b\"\nc"), cut(10.0, 20.0, ""), (30.0, None, "mốc".into())], "{format:?}");
        }
        assert_eq!(read("srt", &export(Format::Srt, &segments, Path::new("")))[1], cut(10.0, 20.0, "-"));
        let named = [Segment::new(0.0, 65.0).named("Mở đầu"), Segment::new(65.0, 100.0)];
        assert_eq!(read("txt", &export(Format::Youtube, &named, Path::new(""))), [cut(0.0, 65.0, "Mở đầu"), cut(65.0, 100.0, "Part 2")]);
        assert_eq!(read("txt", &export(Format::Chapters, &named, Path::new("")))[0], cut(0.0, 65.0, "Mở đầu"));
    }

    #[test]
    fn tables_and_lists() {
        assert_eq!(read("csv", "start,end,label\n,5,đầu\n00:00:10.5,1:00,\n"), [cut(0.0, 5.0, "đầu"), cut(10.5, 60.0, "")]);
        assert_eq!(read("csv", "1;2;a\n"), [cut(1.0, 2.0, "a")]);
        assert!(import("csv", "1,2\nabc,3\n", 10.0, 25.0).is_err());
        assert_eq!(read("txt", "Mục lục\n0:00 - Giới thiệu\n(0:30) Phần 2\nKết – 1:10\n"), [cut(0.0, 30.0, "Giới thiệu"), cut(30.0, 70.0, "Phần 2"), cut(70.0, 100.0, "Kết")]);
        assert_eq!(read("cue", "TITLE \"Album\"\nFILE \"a.wav\" WAVE\n TRACK 01 AUDIO\n  TITLE \"Bài 1\"\n  INDEX 01 00:00:00\n TRACK 02 AUDIO\n  TITLE \"Bài 2\"\n  INDEX 00 00:09:00\n  INDEX 01 00:10:15\n"), [cut(0.0, 10.2, "Bài 1"), cut(10.2, 100.0, "Bài 2")]);
        assert_eq!(read("pbf", "[Bookmark]\r\n0=1500*Đoạn hay*28\r\n1=\r\n"), [(1.5, None, "Đoạn hay".into())]);
        assert_eq!(read("cutlist", "[General]\nNoOfCuts=1\n[Cut0]\nStart=4.5\nDuration=10\n"), [cut(4.5, 14.5, "")]);
        assert_eq!(decode(b"\xff\xfeA\x00\xd1\x1e"), "Aệ".replace('ệ', "\u{1ed1}"));
    }

    #[test]
    fn edit_decision_lists() {
        assert_eq!(read("edl", "10.0 20.0 0\n30 40 1\n50 60 3\n"), [cut(0.0, 10.0, ""), cut(20.0, 50.0, ""), cut(60.0, 100.0, "")]);
        let cmx = "TITLE: x\nFCM: NON-DROP FRAME\n\n001  AX  V  C  00:00:05:00 00:00:07:12 01:00:00:00 01:00:02:12\n* FROM CLIP NAME: cảnh 1\n002  AX  A  C  00:00:10:00 00:00:11:00 01:00:02:12 01:00:03:12\n";
        assert_eq!(read("edl", cmx), [cut(5.0, 7.48, "cảnh 1"), cut(10.0, 11.0, "")]);
    }

    #[test]
    fn editing_programs() {
        let premiere = "<?xml version=\"1.0\"?><!DOCTYPE xmeml><xmeml version=\"5\"><sequence><rate><timebase>25</timebase><ntsc>FALSE</ntsc></rate><media><video><track><clipitem><name>A</name><in>50</in><out>100</out><start>0</start></clipitem></track></video><audio><track><clipitem><in>1</in><out>2</out></clipitem></track></audio></media></sequence></xmeml>";
        assert_eq!(read("xml", premiere), [cut(2.0, 4.0, "A")]);
        let fcp = "<fcpxml version=\"1.9\"><library><event><project><sequence><spine><asset-clip name=\"B\" start=\"1001/1000s\" duration=\"5s\"/></spine></sequence></project></event></library></fcpxml>";
        assert_eq!(read("fcpxml", fcp), [cut(1.001, 6.001, "B")]);
        let otio = r#"{"OTIO_SCHEMA":"Timeline.1","tracks":{"OTIO_SCHEMA":"Stack.1","children":[{"OTIO_SCHEMA":"Track.1","kind":"Video","children":[{"OTIO_SCHEMA":"Gap.1"},{"OTIO_SCHEMA":"Clip.2","name":"C","source_range":{"start_time":{"value":48,"rate":24},"duration":{"value":24,"rate":24}}}]},{"OTIO_SCHEMA":"Track.1","kind":"Audio","children":[{"OTIO_SCHEMA":"Clip.1","source_range":{"start_time":{"value":1,"rate":1},"duration":{"value":1,"rate":1}}}]}]}}"#;
        assert_eq!(read("otio", otio), [cut(2.0, 3.0, "C")]);
    }
}
