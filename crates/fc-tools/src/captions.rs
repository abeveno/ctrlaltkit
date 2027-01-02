//! Vẽ phụ đề thẳng lên hình của video, để nơi nào phát cũng thấy.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, ensure};
use fc_capture::tr;
use fc_cut::{Media, run as ffmpeg};
use fc_engine::platform::temporary_file;
use fc_model::paths::extension_of;
use image::RgbaImage;

use crate::listen::{self, Line};
use crate::media::H264;
use crate::output::{self, Draft, beside};
use crate::{Control, Field, Input, Report, Values};

const SUBTITLES: &[&str] = &["srt", "vtt", "ass"];

pub fn fields(files: &[PathBuf]) -> Vec<Field> {
    let found = files.first().is_some_and(|f| neighbour(f).is_some());
    let mut fields = vec![
        Field::choice(
            "source",
            tr("Subtitles", "Lời phụ đề"),
            &[
                ("speech", tr("Listen to the video and write them", "Nghe tiếng trong video rồi tự viết")),
                ("beside", tr("The subtitle file with the same name next to the video", "File phụ đề cùng tên nằm cạnh video")),
                ("file", tr("Another subtitle file", "File phụ đề khác")),
            ],
            if found { "beside" } else { "speech" },
        )
        .transient(),
        Field::new("file", tr("Subtitle file (SRT, VTT, ASS)", "File phụ đề (SRT, VTT, ASS)"), Input::File(SUBTITLES), "").when("source", &["file"]).transient(),
    ];
    for mut field in listen::fields("subtitles") {
        match field.key {
            "format" => continue,
            // Chữ trên hình phải đọc kịp, nên mỗi lần hiện ít chữ hơn file SRT.
            "line" => field.default = "40".into(),
            _ => {}
        }
        fields.push(field.when("source", &["speech"]));
    }
    fields.extend([
        Field::choice(
            "size",
            tr("Text size", "Cỡ chữ"),
            &[("small", tr("Small", "Nhỏ")), ("medium", tr("Medium", "Vừa")), ("large", tr("Large", "Lớn")), ("huge", tr("Very large", "Rất lớn"))],
            "medium",
        ),
        Field::choice("color", tr("Text colour", "Màu chữ"), &[("white", tr("White", "Trắng")), ("yellow", tr("Yellow", "Vàng")), ("custom", tr("Another colour", "Màu khác"))], "white"),
        Field::new("custom", tr("Colour", "Mã màu"), Input::Text("#FFE14D"), "#FFE14D").when("color", &["custom"]),
        Field::choice("style", tr("Behind the text", "Phía sau chữ"), &[("outline", tr("Black outline", "Viền đen quanh chữ")), ("box", tr("Dark box", "Khung nền tối"))], "outline"),
        Field::choice("position", tr("Position", "Vị trí"), &[("bottom", tr("Bottom", "Dưới")), ("middle", tr("Middle", "Giữa")), ("top", tr("Top", "Trên"))], "bottom"),
        Field::number("margin", tr("Distance from the edge", "Cách mép"), (0.0, 45.0, 1.0), "%", 6.0).when("position", &["bottom", "top"]),
    ]);
    fields
}

/// Phụ đề mang cùng tên, nằm cạnh video.
fn neighbour(video: &Path) -> Option<PathBuf> {
    SUBTITLES.iter().map(|e| video.with_extension(e)).find(|p| p.is_file())
}

pub fn run(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let color = color(values)?;
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / files.len() as f64, (index + 1) as f64 / files.len() as f64);
        let result = burn(file, values, color, share, control);
        control.check()?;
        results.push(result);
        control.set_progress(share.1);
    }
    Ok(Report::collect(files, results))
}

fn burn(file: &Path, values: &Values, color: [u8; 3], share: (f64, f64), control: &Control) -> Result<Report> {
    let media = Media::open(file)?;
    let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
    let (width, height) = video.display_size();
    let given = match values.text("source") {
        "beside" => Some(neighbour(file).context(tr("There is no subtitle file with the same name next to this video.", "Không có file phụ đề cùng tên nằm cạnh video này."))?),
        "file" => Some(values.path("file").context(tr("Choose the subtitle file first.", "Hãy chọn file phụ đề trước."))?),
        _ => None,
    };
    let mut middle = share.0;
    let script = match given {
        // File ASS đã có kiểu chữ riêng của người làm ra nó.
        Some(path) if extension_of(&path) == "ass" => crate::text::decode(&std::fs::read(&path).with_context(|| path.display().to_string())?),
        given => {
            let lines = match given {
                Some(path) => {
                    let lines = parse(&crate::text::read(&path).with_context(|| path.display().to_string())?);
                    ensure!(!lines.is_empty(), "{}: {}", output::name(&path), tr("no subtitles in this file", "không có phụ đề nào trong file này"));
                    lines
                }
                None => {
                    middle = share.0 + (share.1 - share.0) * 0.5;
                    let mut lines = listen::listen(file, true, values, (share.0, middle), control)?;
                    // Câu trước còn hiện khi câu sau bắt đầu thì hai câu chồng lên nhau.
                    for index in 1..lines.len() {
                        lines[index - 1].end = lines[index - 1].end.min(lines[index].start);
                    }
                    lines
                }
            };
            if lines.is_empty() {
                return Ok(Report { notes: vec![format!("{}: {}", output::name(file), tr("no speech was heard", "không nghe thấy tiếng nói"))], ..Report::default() });
            }
            script(&lines, (width, height), values, color)
        }
    };
    Ok(Report { files: vec![encode(&media, &script, (middle, share.1), control)?], ..Report::default() })
}

/// Video mới có sẵn các dòng này trên hình, kiểu chữ mặc định.
pub fn draw(media: &Media, lines: &[Line], share: (f64, f64), control: &Control) -> Result<PathBuf> {
    let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
    encode(media, &script(lines, video.display_size(), &Values::defaults(&fields(&[])), [255; 3]), share, control)
}

fn encode(media: &Media, script: &str, share: (f64, f64), control: &Control) -> Result<PathBuf> {
    let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
    let work = Work::new(script)?;
    let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
    command.current_dir(&work.0).args(["-loglevel", "error", "-i"]).arg(&media.path);
    command.args(["-map", &format!("0:{}", video.index), "-map", "0:a:0?", "-vf", &format!("scale=trunc(iw*sar/2)*2:trunc(ih/2)*2,setsar=1,{FILTER}")]).args(H264);
    match media.audio().next() {
        Some(audio) if ["aac", "mp3"].contains(&audio.codec.as_str()) => command.args(["-c:a", "copy"]),
        _ => command.args(["-c:a", "aac", "-b:a", "256k"]),
    };
    let draft = Draft::new(beside(&media.path, tr("_subtitled", "_phụ đề"), "mp4"));
    ffmpeg::run(command.args(["-movflags", "+faststart"]).arg(&draft.temporary), media.duration, share, control)?;
    draft.keep()
}

const FILTER: &str = "ass=f=text.ass";

/// Thư mục tạm chứa phụ đề. ffmpeg chạy ngay trong đó, vì đường dẫn Windows đặt trong tên bộ lọc phải thoát ký tự rất rắc rối.
struct Work(PathBuf);

impl Work {
    fn new(script: &str) -> Result<Work> {
        let work = Work(temporary_file("captions"));
        std::fs::create_dir_all(&work.0)?;
        std::fs::write(work.0.join("text.ass"), script)?;
        Ok(work)
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Khung hình ở giữa video, để xem trước.
pub fn frame(file: &Path) -> Result<RgbaImage> {
    let media = Media::open(file)?;
    let video = media.video().context(tr("There is no picture.", "File không có hình."))?;
    let picture = fc_engine::platform::TemporaryFile(temporary_file("frame.png"));
    fc_cut::images::snapshot(&media, video.index, media.duration / 2.0, &picture.0, &Control::default())?;
    Ok(image::open(&picture.0)?.into_rgba8())
}

/// Khung hình với một câu mẫu.
pub fn preview(picture: &RgbaImage, values: &Values) -> Option<RgbaImage> {
    let line = Line { start: 0.0, end: 10.0, text: tr("Your subtitles will look like this", "Phụ đề của bạn sẽ trông như thế này").into(), paragraph: false };
    let work = Work::new(&script(&[line], picture.dimensions(), values, color(values).ok()?)).ok()?;
    picture.save(work.0.join("frame.png")).ok()?;
    let mut command: Command = ffmpeg::command(&ffmpeg::ffmpeg().ok()?);
    command.current_dir(&work.0).args(["-loglevel", "error", "-i", "frame.png", "-vf", FILTER, "-update", "1", "drawn.png"]);
    command.status().ok().filter(|s| s.success())?;
    Some(image::open(work.0.join("drawn.png")).ok()?.into_rgba8())
}

fn color(values: &Values) -> Result<[u8; 3]> {
    match values.text("color") {
        "yellow" => Ok([255, 225, 77]),
        "custom" => crate::retouch::parse_color(values.text("custom")),
        _ => Ok([255; 3]),
    }
}

/// Phụ đề dạng ASS cho khung hình cỡ này.
fn script(lines: &[Line], (width, height): (u32, u32), values: &Values, [red, green, blue]: [u8; 3]) -> String {
    let share = match values.text("size") {
        "small" => 0.035,
        "large" => 0.062,
        "huge" => 0.08,
        _ => 0.047,
    };
    // Theo diện tích khung hình, để video ngang và dọc cùng độ phân giải có chữ to như nhau.
    let size = (width as f64 * height as f64).sqrt() * share;
    let boxed = values.is("style", "box");
    let alignment = match values.text("position") {
        "top" => 8,
        "middle" => 5,
        _ => 2,
    };
    let (border, outline, shadow) = if boxed { (4, 0.0, size * 0.22) } else { (1, size * 0.07, size * 0.03) };
    let mut text = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: {width}\nPlayResY: {height}\nWrapStyle: 0\nScaledBorderAndShadow: yes\n\n\
         [V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
         Style: Default,Arial,{size:.1},&H00{blue:02X}{green:02X}{red:02X},&H00FFFFFF,&H00000000,&H{:02X}000000,-1,0,0,0,100,100,0,0,{border},{outline:.1},{shadow:.1},{alignment},{side:.0},{side:.0},{:.0},1\n\n\
         [Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        if boxed { 0x60 } else { 0x80 },
        height as f64 * values.number("margin") / 100.0,
        side = width as f64 * 0.06,
    );
    for line in lines.iter().filter(|l| l.end > l.start) {
        text += &format!("Dialogue: 0,{},{},Default,,0,0,0,,{}\n", clock(line.start), clock(line.end), escape(&line.text));
    }
    text
}

fn clock(seconds: f64) -> String {
    let hundredths = (seconds.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", hundredths / 360_000, hundredths / 6000 % 60, hundredths / 100 % 60, hundredths % 100)
}

/// `{` mở đầu mã lệnh của ASS, còn `\` thì đi với chữ sau nó: chèn một ký tự không bề ngang vào giữa.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\u{2060}").replace('{', "\\{").replace('}', "\\}").replace('\n', "\\N")
}

/// Đọc SRT và VTT. Bỏ các thẻ như `<i>` và `{\an8}`.
pub fn parse(text: &str) -> Vec<Line> {
    let mut found: Vec<Line> = Vec::new();
    let mut inside = false;
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if let Some((start, end)) = line.split_once("-->").and_then(|(start, end)| Some((time(start)?, time(end.split_whitespace().next()?)?))) {
            found.push(Line { start, end, text: String::new(), paragraph: false });
            inside = true;
        } else if line.is_empty() {
            inside = false;
        } else if let Some(cue) = found.last_mut().filter(|_| inside) {
            let line = without_tags(line);
            if !line.is_empty() {
                cue.text += &format!("{}{line}", if cue.text.is_empty() { "" } else { "\n" });
            }
        }
    }
    found.retain(|cue| !cue.text.is_empty());
    found
}

/// `01:02:03,500`, hoặc `02:03.500` của VTT.
fn time(text: &str) -> Option<f64> {
    text.trim().replace(',', ".").split(':').try_fold(0.0, |total, part| Some(total * 60.0 + part.parse::<f64>().ok().filter(|n| n.is_finite())?))
}

fn without_tags(line: &str) -> String {
    let mut result = String::new();
    let mut rest = line;
    while let Some(start) = rest.find(['<', '{']) {
        let close = if rest[start..].starts_with('<') { '>' } else { '}' };
        let tag = rest[start + 1..].starts_with(|c: char| c == '/' || c == '\\' || c.is_ascii_alphabetic());
        // "3 < 5" không phải thẻ.
        let end = rest[start..].find(close).filter(|_| tag).map_or(start + 1, |e| start + e + 1);
        result += &rest[..start];
        if end == start + 1 {
            result += &rest[start..end];
        }
        rest = &rest[end..];
    }
    (result + rest).trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitle_files_are_read() {
        let srt = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Xin chào</i>\r\ncác bạn\r\n\r\n2\r\n01:00:00,000 --> 01:00:01,000 X1:0\r\n{\\an8}3 < 5\r\n\r\n3\r\n00:00:09,000 --> 00:00:10,000\r\n\r\n";
        let line = |start, end, text: &str| Line { start, end, text: text.into(), paragraph: false };
        assert_eq!(parse(srt), [line(1.0, 2.5, "Xin chào\ncác bạn"), line(3600.0, 3601.0, "3 < 5")]);
        assert_eq!(parse("WEBVTT\n\nNOTE ghi chú\n\nmở đầu\n00:01.000 --> 00:02.000 align:start\n<v An>Chào</v>\n"), [line(1.0, 2.0, "Chào")]);
        assert!(parse("không phải phụ đề").is_empty());
        assert_eq!(clock(3725.456), "1:02:05.46");
        assert_eq!(escape("a{b}\\N\nc"), "a\\{b\\}\\\u{2060}N\\Nc");
    }

    #[test]
    fn text_lands_where_it_should() {
        let folder = tempfile::tempdir().unwrap();
        // Tên file đủ các ký tự làm hỏng bộ lọc của ffmpeg.
        let video = folder.path().join("phim [1], 'thử'.mp4");
        let mut command = ffmpeg::command(&ffmpeg::ffmpeg().unwrap());
        command.args(["-loglevel", "error", "-f", "lavfi", "-i", "color=c=blue:s=640x360:r=25:d=2", "-f", "lavfi", "-i", "sine=440:d=2", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac"]);
        assert!(command.arg(&video).status().unwrap().success());
        std::fs::write(video.with_extension("srt"), "1\n00:00:00,000 --> 00:00:02,000\nXin chào các bạn, đây là phụ đề\n").unwrap();

        let fields = fields(std::slice::from_ref(&video));
        let mut values = Values::defaults(&fields);
        assert!(values.is("source", "beside"));
        // Số điểm chữ màu vàng ở phần ba trên và phần ba dưới của khung hình.
        let count = |picture: &RgbaImage| {
            let third = picture.height() / 3;
            let yellow = |p: &image::Rgba<u8>| p[0] > 200 && p[1] > 180 && p[2] < 120;
            let within = |from: u32, to: u32| picture.enumerate_pixels().filter(|(_, y, p)| (from..to).contains(y) && yellow(p)).count();
            (within(0, third), within(third * 2, picture.height()))
        };
        for (position, style) in [("bottom", "outline"), ("top", "box")] {
            for (key, value) in [("color", "yellow"), ("position", position), ("style", style)] {
                values.set(&fields, key, value).unwrap();
            }
            let report = run(std::slice::from_ref(&video), &values, &Control::default()).unwrap();
            assert!(report.errors.is_empty(), "{:?}", report.errors);
            let written = Media::open(&report.files[0]).unwrap();
            assert_eq!((written.video().unwrap().display_size(), written.audio().count()), ((640, 360), 1));
            for picture in [frame(&report.files[0]).unwrap(), preview(&frame(&video).unwrap(), &values).unwrap()] {
                let (top, bottom) = count(&picture);
                let (there, empty) = if position == "top" { (top, bottom) } else { (bottom, top) };
                assert!(there > 300 && empty == 0, "{position} {style}: {top} {bottom}");
            }
        }

        std::fs::remove_file(video.with_extension("srt")).unwrap();
        let report = run(std::slice::from_ref(&video), &values, &Control::default()).unwrap();
        assert!(report.files.is_empty() && report.errors.len() == 1);
        values.set(&fields, "color", "custom").unwrap();
        values.set(&fields, "custom", "đỏ").unwrap();
        assert!(run(&[video], &values, &Control::default()).is_err());
    }
}
