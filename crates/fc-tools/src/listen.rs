//! Nghe và chép lời thành phụ đề hoặc văn bản, bằng tinyasr (nhẹ) hoặc whisper.cpp.

mod tiny;

pub use tiny::width;

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use fc_model::lang::{self, Language};
use fc_capture::tr;
use fc_cut::{Media, run as ffmpeg};
use fc_engine::platform::{self, KillOnClose, TemporaryFile, temporary_file};

use crate::output::{self, Draft, beside};
use crate::{Control, Field, Input, Report, Values, components};

pub const LANGUAGES: &[(&str, &str)] = &[
    ("vi", "Tiếng Việt"),
    ("en", "English"),
    ("auto", ""),
    ("zh", "中文"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("id", "Bahasa Indonesia"),
    ("ms", "Bahasa Melayu"),
    ("pt", "Português"),
    ("fr", "Français"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("it", "Italiano"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("th", "ไทย"),
];

/// Tiếng của người dùng, đoán theo ngôn ngữ giao diện.
fn spoken_here() -> &'static str {
    lang::current().spoken()
}

/// Mọi tiếng nghe được: tiếng của người dùng, tiếng Anh, rồi tới các tiếng khác.
fn listed() -> Vec<(&'static str, &'static str)> {
    let mut list = LANGUAGES.to_vec();
    list.sort_by_key(|(code, _)| if *code == spoken_here() { 0 } else if *code == "en" { 1 } else if *code == "auto" { 2 } else { 3 });
    list
}

/// Người đã tải Whisper từ trước thì vẫn dùng tiếp, khỏi phải tải thêm.
fn usual_engine() -> &'static str {
    let whisper = components::find("speech").is_some_and(|c| components::state(c) == components::State::Ready);
    if whisper && !tiny::any_ready() { "whisper" } else { "tinyasr" }
}

/// Thành phần mà các lựa chọn này cần.
pub fn component(values: &Values) -> &'static str {
    if values.is("engine", "whisper") { "speech" } else { tiny::component(values.text("language")) }
}

pub fn fields(id: &str) -> Vec<Field> {
    let languages: Vec<_> = listed().into_iter().map(|(code, name)| (code, if code == "auto" { tr("Detect", "Tự nhận ra") } else { name })).collect();
    let mut fields = vec![
        // Người dùng thường cần chép lời tiếng của mình. Giao diện tiếng Anh thì dùng cho mọi nơi nên để tự nhận ra.
        Field::choice("language", tr("Spoken language", "Ngôn ngữ đang nói"), &languages, if lang::current() == Language::English { "auto" } else { spoken_here() }),
        Field::choice(
            "engine",
            tr("AI model", "Mô hình AI"),
            &[
                ("tinyasr", tr("tinyasr: small and fast, about 40 MB per language", "tinyasr: nhẹ và nhanh, khoảng 40 MB mỗi tiếng")),
                ("whisper", tr("Whisper: large and slower, one model for every language, 557 MB", "Whisper: nặng và chậm hơn, một mô hình cho mọi tiếng, 557 MB")),
            ],
            usual_engine(),
        ),
    ];
    if id == "subtitles" {
        fields.push(Field::choice("format", tr("Format", "Định dạng"), &[("srt", "SRT"), ("vtt", "VTT")], "srt"));
        fields.push(Field::number("line", tr("Longest subtitle (0 = whole sentences)", "Phụ đề dài nhất (0 = cả câu)"), (0.0, 200.0, 1.0), tr("characters", "ký tự"), 70.0));
    } else {
        fields.push(Field::switch("times", tr("Write the time of each line", "Ghi giờ ở đầu mỗi dòng"), false));
    }
    fields.push(Field::new("words", tr("Names and terms to recognize (optional)", "Tên riêng, thuật ngữ cần nghe đúng (không bắt buộc)"), Input::Text(tr("Jane Smith, Garmin...", "Nguyễn Văn A, Garmin...")), ""));
    fields
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / files.len() as f64, (index + 1) as f64 / files.len() as f64);
        let result = listen(file, id == "subtitles", values, share, control).and_then(|lines| write(id, file, &lines, files.len() > 1, values));
        control.check()?;
        results.push(result);
        control.set_progress(share.1);
    }
    Ok(Report::collect(files, results))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// Mở đầu một đoạn văn mới.
    pub paragraph: bool,
}

/// Người đang nói trong một quãng, nếu biết.
pub type Who<'a> = &'a dyn Fn(f64, f64) -> Option<usize>;

pub fn listen(file: &Path, subtitles: bool, values: &Values, share: (f64, f64), control: &Control) -> Result<Vec<Line>> {
    hear(file, subtitles, None, values, share, control)
}

/// Như `listen`; khi biết ai nói lúc nào thì câu của người này không dính sang câu của người khác.
pub fn hear(file: &Path, subtitles: bool, who: Option<Who>, values: &Values, share: (f64, f64), control: &Control) -> Result<Vec<Line>> {
    // Thiếu mô hình thì báo ngay, khỏi mất công tách tiếng.
    let folder = components::require(component(values))?;
    let media = Media::open(file)?;
    if media.audio().next().is_none() {
        bail!(tr("There is no sound in this file.", "File này không có tiếng."));
    }
    let middle = share.0 + (share.1 - share.0) * 0.05;
    let small = !values.is("engine", "whisper");
    let sound = TemporaryFile(temporary_file(if small { "speech.pcm" } else { "speech.wav" }));
    let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
    command.args(["-loglevel", "error", "-i"]).arg(&media.path).args(["-map", "0:a:0", "-af", "aresample=async=1:first_pts=0", "-ac", "1", "-ar", "16000", "-c:a", "pcm_s16le", "-f", if small { "s16le" } else { "wav" }]).arg(&sound.0);
    ffmpeg::run(&mut command, media.duration, (share.0, middle), control)?;

    let threads = std::thread::available_parallelism().map_or(4, usize::from).div_ceil(2).clamp(2, 12);
    if small {
        return tiny::listen(&sound.0, media.duration, threads, subtitles, who, values, |done| control.set_progress(middle + (share.1 - middle) * done), control);
    }

    // `-of` không ghi file nào cả; thiếu nó thì khi đọc từ đầu vào, chương trình không in kết quả ra.
    // Chạy ngay trong thư mục của nó với tên file ASCII, tiếng đưa qua đầu vào: chương trình này không mở được đường dẫn có dấu.
    let mut command = Command::new(program(&folder)?);
    command.current_dir(&folder).args(["-m", "model.bin", "-f", "-", "-of", "unused", "-np", "-t", &threads.to_string(), "-l", values.text("language")]);
    // Bỏ qua đoạn không có tiếng nói; nếu không mô hình hay bịa ra lời ở đoạn nhạc hoặc im lặng.
    command.args(["--vad", "-vm", "voice.bin"]);
    let longest = values.number("line") as u32;
    if subtitles && longest > 0 {
        command.args(["-ml", &longest.to_string(), "-sow"]);
    }
    let words = values.text("words").trim();
    if !words.is_empty() {
        command.args(["--prompt", &through_ansi(words)]);
    }
    let mut child = platform::run_quietly(&mut command)
        .stdin(File::open(&sound.0)?)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("whisper-cli")?;
    let _job = KillOnClose::attach(&child);
    let mut errors = child.stderr.take().context("no error pipe")?;
    let log = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let output = child.stdout.take().context("no output pipe")?;
    let lines: Arc<Mutex<Vec<Line>>> = Arc::default();
    let shared = Arc::clone(&lines);
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(output).split(b'\n').map_while(Result::ok) {
            if let Some(line) = parse_line(&String::from_utf8_lossy(&line)) {
                shared.lock().unwrap_or_else(|e| e.into_inner()).push(line);
            }
        }
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if control.is_canceled() {
            let _ = child.kill();
        }
        let heard = lines.lock().unwrap_or_else(|e| e.into_inner()).last().map_or(0.0, |l| l.end);
        control.set_progress(middle + (share.1 - middle) * (heard / media.duration.max(0.1)).min(0.99));
        std::thread::sleep(Duration::from_millis(100));
    };
    let _ = reader.join();
    let log = log.join().unwrap_or_default();
    control.check()?;
    if !status.success() {
        // 0xC0000135: thiếu DLL của Visual C++.
        if cfg!(windows) && status.code() == Some(0xC000_0135_u32 as i32) {
            bail!("{} https://aka.ms/vs/17/release/vc_redist.x64.exe", tr("This computer needs Microsoft Visual C++ Redistributable (free, from Microsoft):", "Máy cần cài Microsoft Visual C++ Redistributable (miễn phí, của Microsoft):"));
        }
        let line = log.lines().rev().find(|l| l.contains("error")).or(log.lines().last()).unwrap_or_default();
        bail!("whisper: {line} ({status})");
    }
    let lines = std::mem::take(&mut *lines.lock().unwrap_or_else(|e| e.into_inner()));
    Ok(tidy(lines))
}

#[cfg(windows)]
fn program(folder: &Path) -> Result<PathBuf> {
    Ok(folder.join("whisper-cli.exe"))
}

/// Trên macOS và Linux chương trình đi kèm ứng dụng, vì tác giả không phát hành bản dựng sẵn.
#[cfg(not(windows))]
fn program(_: &Path) -> Result<PathBuf> {
    let chosen = std::env::var_os("FILECONVERTER_WHISPER").map(PathBuf::from);
    let bundled = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("whisper-cli")));
    chosen.into_iter().chain(bundled).find(|p| p.is_file()).context("whisper-cli was not found")
}

#[cfg(not(windows))]
fn through_ansi(text: &str) -> String {
    text.to_owned()
}

/// whisper-cli nhận tham số theo bảng mã của Windows nhưng hiểu chúng là UTF-8. Đọc các byte UTF-8 như chữ của bảng mã ấy,
/// thì khi Windows đổi ngược lại, chương trình nhận được đúng các byte ban đầu.
#[cfg(windows)]
fn through_ansi(text: &str) -> String {
    use windows::Win32::Globalization::{CP_ACP, MultiByteToWideChar, WideCharToMultiByte};
    let mut wide = vec![0u16; text.len() + 1];
    let count = unsafe { MultiByteToWideChar(CP_ACP, Default::default(), text.as_bytes(), Some(&mut wide)) }.max(0) as usize;
    let mut back = vec![0u8; text.len() * 2 + 1];
    let length = unsafe { WideCharToMultiByte(CP_ACP, 0, &wide[..count], Some(&mut back), None, None) }.max(0) as usize;
    match String::from_utf16(&wide[..count]) {
        Ok(result) if back[..length] == *text.as_bytes() => result,
        _ => text.to_owned(),
    }
}

/// `[00:00:01.000 --> 00:00:03.500]   Xin chào`
fn parse_line(line: &str) -> Option<Line> {
    let (times, text) = line.trim_start().strip_prefix('[')?.split_once(']')?;
    let (start, end) = times.split_once("-->")?;
    let time = |text: &str| -> Option<f64> { text.trim().split(':').try_fold(0.0, |total, part| Some(total * 60.0 + part.parse::<f64>().ok()?)) };
    let text = text.trim();
    (!text.is_empty()).then_some(())?;
    Some(Line { start: time(start)?, end: time(end)?, text: text.to_owned(), paragraph: false })
}

/// Bỏ ghi chú như "[Âm nhạc]" và những dòng bị lặp liền nhau nhiều lần (mô hình bị kẹt).
fn tidy(lines: Vec<Line>) -> Vec<Line> {
    let mut result: Vec<Line> = Vec::new();
    let mut repeated = 0;
    for line in lines {
        let note = [('[', ']'), ('(', ')'), ('♪', '♪'), ('*', '*')].iter().any(|(a, b)| line.text.starts_with(*a) && line.text.ends_with(*b));
        if note || line.end <= line.start && line.text.chars().count() < 2 {
            continue;
        }
        match result.last_mut() {
            Some(last) if last.text == line.text && line.start - last.end < 1.0 => {
                repeated += 1;
                if repeated >= 2 {
                    last.end = line.end;
                    continue;
                }
            }
            _ => repeated = 0,
        }
        result.push(line);
    }
    result
}

pub fn clock(seconds: f64, separator: char) -> String {
    let ms = (seconds.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}{separator}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Trình phát cũ và Notepad cần dấu đầu file để biết là UTF-8; VTT thì chuẩn đã là UTF-8.
pub fn write_text(path: &Path, text: &str, extension: &str) -> Result<()> {
    let mark = if extension == "vtt" { "" } else { "\u{feff}" };
    Ok(std::fs::write(path, format!("{mark}{}", text.replace('\n', "\r\n")))?)
}

fn write(id: &str, file: &Path, lines: &[Line], several: bool, values: &Values) -> Result<Report> {
    if lines.is_empty() {
        return Ok(Report { notes: vec![format!("{}: {}", output::name(file), tr("no speech was heard", "không nghe thấy tiếng nói"))], ..Report::default() });
    }
    let (text, extension) = if id == "subtitles" {
        subtitle(lines, values.text("format"))
    } else {
        (transcript(lines, values.on("times")), "txt")
    };
    let draft = Draft::new(beside(file, "", extension));
    write_text(&draft.temporary, &text, extension)?;
    let text = if several { format!("== {} ==\n{text}", output::name(file)) } else { text };
    Ok(Report { files: vec![draft.keep()?], text, ..Report::default() })
}

/// Phụ đề dài thì chia làm hai dòng gần bằng nhau.
fn fold(text: &str) -> String {
    let length = text.chars().count();
    if length <= 42 || text.contains('\n') {
        return text.to_owned();
    }
    let spaces = text.char_indices().enumerate().filter(|(_, (_, c))| *c == ' ');
    match spaces.min_by_key(|(place, _)| place.abs_diff(length / 2)) {
        Some((_, (index, _))) => format!("{}\n{}", &text[..index], &text[index + 1..]),
        None => text.to_owned(),
    }
}

pub fn subtitle(lines: &[Line], format: &str) -> (String, &'static str) {
    if format == "vtt" {
        let cues = lines.iter().map(|l| format!("{} --> {}\n{}\n", clock(l.start, '.'), clock(l.end, '.'), fold(&l.text)));
        (format!("WEBVTT\n\n{}", cues.collect::<Vec<_>>().join("\n")), "vtt")
    } else {
        let cues = lines.iter().enumerate().map(|(i, l)| format!("{}\n{} --> {}\n{}\n", i + 1, clock(l.start, ','), clock(l.end, ','), fold(&l.text)));
        (cues.collect::<Vec<_>>().join("\n"), "srt")
    }
}

/// Chữ Hán, chữ Nhật và dấu câu của chúng viết liền nhau, không có dấu cách.
pub fn is_unspaced(c: char) -> bool {
    matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{ff00}'..='\u{ff60}')
}

/// Nối thành đoạn văn; xuống đoạn mới khi người nói ngừng lâu và đã hết câu.
fn transcript(lines: &[Line], times: bool) -> String {
    if times {
        return lines.iter().map(|l| format!("[{}] {}\n", &clock(l.start, '.')[..8], l.text)).collect();
    }
    let mut text = String::new();
    let mut length = 0;
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            let ended = text.ends_with(['.', '?', '!', '…', '。']);
            let pause = line.start - lines[index - 1].end;
            if line.paragraph || ended && (pause > 1.5 || length > 600) {
                text.push_str("\n\n");
                length = 0;
            } else if !(text.ends_with(is_unspaced) && line.text.starts_with(is_unspaced)) {
                text.push(' ');
            }
        }
        text.push_str(&line.text);
        length += line.text.chars().count();
    }
    text.push('\n');
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(start: f64, end: f64, text: &str) -> Line {
        Line { start, end, text: text.into(), paragraph: false }
    }

    #[test]
    fn output_is_read() {
        assert_eq!(parse_line("[00:01:02.500 --> 01:00:03.000]   Xin chào.\r"), Some(line(62.5, 3603.0, "Xin chào.")));
        assert_eq!(parse_line("[00:00:00.000 --> 00:00:01.000]   "), None);
        assert_eq!(parse_line("whisper_init: ..."), None);
        let kept = tidy(vec![line(0.0, 1.0, "[Âm nhạc]"), line(1.0, 2.0, "a"), line(2.0, 3.0, "b"), line(3.0, 4.0, "b"), line(4.0, 5.0, "b"), line(5.0, 6.0, "b")]);
        assert_eq!(kept, [line(1.0, 2.0, "a"), line(2.0, 3.0, "b"), line(3.0, 6.0, "b")]);
    }

    #[test]
    fn names_reach_the_program() {
        assert_eq!(through_ansi("Garmin, FPT"), "Garmin, FPT");
        let name = "Nguyễn Văn Ước, Đỗ Mỹ Ý";
        // Chỉ đúng khi bảng mã của máy đổi được đi và về; nếu không thì giữ nguyên chữ.
        let sent = through_ansi(name);
        assert!(sent == name || sent.chars().count() == name.len());
    }

    #[test]
    fn results_are_written() {
        let lines = [line(0.0, 1.5, "Xin chào."), line(3661.25, 3662.0, "Tạm biệt")];
        assert_eq!(subtitle(&lines, "srt").0, "1\n00:00:00,000 --> 00:00:01,500\nXin chào.\n\n2\n01:01:01,250 --> 01:01:02,000\nTạm biệt\n");
        assert_eq!(fold("Hôm nay chúng ta cùng xem ba chiếc tủ lạnh mới rất tiết kiệm điện"), "Hôm nay chúng ta cùng xem ba chiếc\ntủ lạnh mới rất tiết kiệm điện");
        assert!(subtitle(&lines, "vtt").0.starts_with("WEBVTT\n\n00:00:00.000 --> 00:00:01.500\n"));
        assert_eq!(transcript(&lines, false), "Xin chào.\n\nTạm biệt\n");
        let mut next = line(1.6, 2.0, "你好。");
        assert_eq!(transcript(&[line(0.0, 1.5, "天气很好。"), next.clone()], false), "天气很好。你好。\n");
        next.paragraph = true;
        assert_eq!(transcript(&[line(0.0, 1.5, "天气很好"), next], false), "天气很好\n\n你好。\n");
        assert_eq!(transcript(&lines, true), "[00:00:00] Xin chào.\n[01:01:01] Tạm biệt\n");
    }
}
