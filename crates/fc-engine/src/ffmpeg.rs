//! Dựng tham số và chạy ffmpeg.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use fc_model::{HardwareAcceleration, OutputType, Preset, keys};

use crate::error::JobError;
use crate::platform::{self, KillOnClose};

const PROGRAM: &str = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };

#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Plain(OsString),
    /// Chuỗi tham số do người dùng tự viết, chuyển nguyên văn cho ffmpeg.
    Raw(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pass {
    pub args: Vec<Arg>,
    /// Phần tiến độ tổng mà lượt chạy này chiếm.
    pub weight: f32,
    pub temporary: Option<PathBuf>,
}

/// Ưu tiên bản đi kèm ứng dụng, sau đó tới PATH.
pub fn locate() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("FILECONVERTER_FFMPEG").map(PathBuf::from) {
        return path.is_file().then_some(path);
    }
    let bundled = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(PROGRAM)));
    let in_path = std::env::var_os("PATH").into_iter().flat_map(|path| {
        std::env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .map(|dir| dir.join(PROGRAM))
            .collect::<Vec<_>>()
    });
    // Ứng dụng mở từ Finder không có PATH của người dùng, nên nhìn thêm chỗ Homebrew đặt chương trình.
    let homebrew = if cfg!(target_os = "macos") { Some("/opt/homebrew/bin/ffmpeg") } else if cfg!(unix) { Some("/home/linuxbrew/.linuxbrew/bin/ffmpeg") } else { None }.map(PathBuf::from);
    bundled.into_iter().chain(in_path).chain(homebrew).find(|candidate| candidate.is_file())
}

struct ArgList(Vec<Arg>);

impl ArgList {
    fn words(&mut self, words: &str) -> &mut Self {
        self.0.extend(words.split_whitespace().map(|w| Arg::Plain(w.into())));
        self
    }

    fn arg(&mut self, arg: impl Into<OsString>) -> &mut Self {
        self.0.push(Arg::Plain(arg.into()));
        self
    }

    fn filter(&mut self, filter: &str) -> &mut Self {
        if !filter.is_empty() {
            self.words("-vf").arg(filter);
        }
        self
    }
}

pub fn build_passes(
    preset: &Preset,
    input: &Path,
    output: &Path,
    acceleration: HardwareAcceleration,
) -> Result<Vec<Pass>> {
    let mut list = ArgList(Vec::new());

    if preset.get_bool(keys::ENABLE_CUSTOM_COMMAND) {
        list.words("-i").arg(input);
        list.0.push(Arg::Raw(preset.get(keys::CUSTOM_COMMAND).unwrap_or_default().to_owned()));
        list.arg(output);
        return Ok(vec![Pass { args: list.0, weight: 1.0, temporary: None }]);
    }

    let bitrate = preset.get_i32(keys::AUDIO_BITRATE);
    let quality = preset.get_i32(keys::VIDEO_QUALITY);
    let channels = match preset.get_i32(keys::AUDIO_CHANNEL_COUNT) {
        n if n > 0 => format!("-ac {n}"),
        _ => String::new(),
    };
    let audio = |codec: String| {
        if preset.get_bool(keys::ENABLE_AUDIO) { codec } else { "-an".to_owned() }
    };
    let transform = transform_filter(preset, acceleration);

    // Thẻ ID3 mà Windows đọc được.
    const MP3_TAGS: &str = "-id3v2_version 3 -write_id3v1 1";

    // Đặt mục lục lên đầu file, để xem được ngay khi đang tải từ trên mạng.
    const FAST_START: &str = "-movflags +faststart";

    let is_h264 = preset.output().is_h264();
    if is_h264 && acceleration == HardwareAcceleration::Cuda {
        list.words("-hwaccel cuda -hwaccel_output_format cuda");
    }
    list.words("-i").arg(input);

    match preset.output() {
        OutputType::Aac => {
            list.words(&format!("-c:a aac -q:a {} {channels} -write_apetag 1", aac_quality(bitrate)));
        }
        OutputType::M4a => {
            // Giữ ảnh bìa nhưng bỏ hình của video ("V" là luồng hình không phải ảnh bìa).
            let cover = "-map 0:a:0 -map 0:v? -map -0:V? -c:v copy -disposition:v attached_pic";
            list.words(&format!("{cover} -c:a aac -q:a {} {channels} {FAST_START}", aac_quality(bitrate)));
        }
        OutputType::Opus => {
            // libopus chỉ nhận các cách xếp kênh chuẩn, không nhận 5.1(side) thường gặp trong phim.
            let layouts = "-af aformat=channel_layouts=mono|stereo|3.0|quad|5.0|5.1|6.1|7.1";
            let bitrate = bitrate.clamp(6, 256);
            list.words(&format!("-map 0:a:0 -c:a libopus -b:a {bitrate}k {channels} {layouts}"));
        }
        OutputType::Flac => {
            list.words(&format!("-compression_level 12 {channels}"));
        }
        OutputType::Mp3 => {
            let rate = if preset.get(keys::AUDIO_ENCODING_MODE) == Some("Mp3CBR") {
                format!("-b:a {bitrate}k")
            } else {
                format!("-q:a {}", mp3_quality(bitrate))
            };
            list.words(&format!("-c:a libmp3lame {rate} {channels} {MP3_TAGS}"));
        }
        OutputType::Ogg => {
            list.words(&format!("-vn -c:a libvorbis -q:a {} {channels}", vorbis_quality(bitrate)));
        }
        OutputType::Wav => {
            let codec = match preset.get(keys::AUDIO_ENCODING_MODE) {
                // WAV chỉ hỗ trợ 8 bit không dấu.
                Some("Wav8") => "pcm_u8",
                Some("Wav24") => "pcm_s24le",
                Some("Wav32") => "pcm_s32le",
                _ => "pcm_s16le",
            };
            list.words(&format!("-c:a {codec} {channels}"));
        }
        OutputType::Avi => {
            let audio = audio(format!("-c:a libmp3lame -q:a {}", mp3_quality(bitrate)));
            let quality = (31 - quality).clamp(1, 31);
            list.words(&format!("-c:v mpeg4 -vtag xvid -q:v {quality} {audio}"))
                .filter(&transform)
                .words(MP3_TAGS);
        }
        OutputType::Mkv | OutputType::Mov | OutputType::Mp4 => {
            let audio = audio(format!("-c:a aac -q:a {}", aac_quality(bitrate)));
            let speed = preset.get(keys::VIDEO_ENCODING_SPEED).unwrap_or("Medium");
            let crf = (51 - quality).clamp(0, 51);
            let video = match acceleration {
                HardwareAcceleration::Off => {
                    format!("-c:v libx264 -preset {} -crf {crf}", speed.to_lowercase())
                }
                HardwareAcceleration::Cuda => {
                    format!("-c:v h264_nvenc -preset {} -rc constqp -qp {crf}", nvenc_preset(speed))
                }
                HardwareAcceleration::Amf => format!(
                    "-c:v h264_amf -usage transcoding -quality {} -qp_i {crf} -qp_p {crf} -qp_b {}",
                    amf_quality(speed),
                    (crf + 2).min(51)
                ),
            };
            list.words(&format!("{video} {audio}")).filter(&transform);
            if preset.output() != OutputType::Mkv {
                list.words(FAST_START);
            }
        }
        OutputType::Ogv => {
            let audio = audio(format!("-c:a libvorbis -q:a {}", vorbis_quality(bitrate)));
            list.words(&format!("-c:v libtheora -q:v {quality} {audio}")).filter(&transform);
        }
        OutputType::Webm => {
            let audio = audio(format!("-c:a libvorbis -q:a {}", vorbis_quality(bitrate)));
            let video = if quality >= 63 {
                "-lossless 1".to_owned()
            } else {
                format!("-crf {} -b:v 0", 63 - quality)
            };
            // Mặc định libvpx chạy gần như đơn luồng; row-mt tận dụng nhiều nhân, chất lượng tương đương.
            list.words(&format!("-c:v libvpx-vp9 {video} -row-mt 1 -tile-columns 2 {audio}"))
                .filter(&transform);
        }
        OutputType::Gif => return Ok(gif_passes(preset, input, output, &transform)),
        other => bail!("ffmpeg does not handle {}", other.name()),
    }

    list.arg(output);
    Ok(vec![Pass { args: list.0, weight: 1.0, temporary: None }])
}

/// Hai lượt: dựng bảng màu, rồi mã hoá GIF bằng bảng màu đó.
fn gif_passes(preset: &Preset, input: &Path, output: &Path, transform: &str) -> Vec<Pass> {
    let fps = preset.get_i32(keys::VIDEO_FPS).max(1);
    let mut filter = format!("fps={fps}");
    if !transform.is_empty() {
        filter = format!("{transform},{filter}");
    }
    let palette = crate::platform::temporary_file("palette.png");

    let mut first = ArgList(Vec::new());
    first.words("-i").arg(input).filter(&format!("{filter},palettegen")).arg(&palette);

    let mut second = ArgList(Vec::new());
    second.words("-i").arg(input).words("-i").arg(&palette);
    second.words("-lavfi").arg(format!("{filter}[x];[x][1:v]paletteuse")).arg(output);

    vec![
        Pass { args: first.0, weight: 0.4, temporary: Some(palette) },
        Pass { args: second.0, weight: 0.6, temporary: None },
    ]
}

fn number(value: f32) -> String {
    let text = format!("{value:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

fn transform_filter(preset: &Preset, acceleration: HardwareAcceleration) -> String {
    let scale = match preset.get_f32(keys::VIDEO_SCALE) {
        s if s > 0.0 => s,
        _ => 1.0,
    };
    let is_h264 = preset.output().is_h264();
    let cuda = is_h264 && acceleration == HardwareAcceleration::Cuda;
    let factor = number(scale);
    let mut filters: Vec<String> = Vec::new();

    if is_h264 {
        // H.264 yêu cầu kích thước chẵn.
        let size = format!("trunc(iw*{factor}/2)*2:trunc(ih*{factor}/2)*2");
        filters.push(if cuda {
            format!("scale_cuda={size}:format=yuv420p")
        } else {
            format!("scale={size}")
        });
    } else if (scale - 1.0).abs() >= 0.005 {
        filters.push(format!("scale=iw*{factor}:ih*{factor}"));
    }

    // Góc xoay tính ngược chiều kim đồng hồ.
    let rotation = match preset.get_f32(keys::VIDEO_ROTATION).round() as i32 {
        90 => Some("transpose=2"),
        180 => Some("vflip,hflip"),
        270 => Some("transpose=1"),
        _ => None,
    };
    if let Some(rotation) = rotation {
        if cuda {
            // Bộ lọc xoay chạy trên CPU: đưa khung hình về RAM trước.
            filters.push(format!("hwdownload,format=yuv420p,{rotation}"));
        } else {
            filters.push(rotation.to_owned());
        }
    }

    if is_h264 && !cuda {
        // Tương thích với hầu hết trình phát.
        filters.push("format=yuv420p".to_owned());
    } else if preset.output() == OutputType::Webm {
        // Video 10 bit hay 4:4:4 thành loại VP9 mà nhiều trình duyệt không phát được. Nền trong suốt thì vẫn giữ.
        filters.push("format=yuv420p|yuva420p".to_owned());
    } else if preset.output() == OutputType::Ogv {
        filters.push("format=yuv420p".to_owned());
    }
    filters.join(",")
}

/// Chọn mức gần nhất, nên bitrate lạ trong preset cũ không làm hỏng lượt chuyển đổi.
fn nearest<T: Copy>(table: &[(i32, T)], bitrate: i32) -> T {
    table.iter().min_by_key(|(rate, _)| (rate - bitrate).abs()).expect("bảng không rỗng").1
}

fn mp3_quality(bitrate: i32) -> i32 {
    nearest(
        &[(245, 0), (225, 1), (190, 2), (175, 3), (165, 4), (130, 5), (115, 6), (100, 7), (85, 8), (65, 9)],
        bitrate,
    )
}

fn vorbis_quality(bitrate: i32) -> i32 {
    nearest(
        &[
            (500, 10), (320, 9), (256, 8), (224, 7), (192, 6), (160, 5), (128, 4), (112, 3), (96, 2),
            (80, 1), (64, 0), (48, -1), (32, -2),
        ],
        bitrate,
    )
}

fn aac_quality(bitrate: i32) -> &'static str {
    nearest(
        &[
            (460, "3.9"), (340, "3"), (256, "2.2"), (224, "1.9"), (192, "1.6"), (155, "1.3"), (128, "1"),
            (112, "0.9"), (96, "0.75"), (80, "0.6"), (64, "0.45"), (48, "0.3"), (32, "0.2"), (16, "0.1"),
        ],
        bitrate,
    )
}

fn nvenc_preset(speed: &str) -> &'static str {
    match speed {
        "UltraFast" => "p1",
        "SuperFast" => "p2",
        "VeryFast" => "p3",
        "Slow" => "p5",
        "Slower" => "p6",
        "VerySlow" => "p7",
        _ => "p4",
    }
}

fn amf_quality(speed: &str) -> &'static str {
    match speed {
        "Medium" | "Slow" => "balanced",
        "Slower" | "VerySlow" => "quality",
        _ => "speed",
    }
}

/// Danh sách phát đội lốt phim hay nhạc. ffmpeg mở theo mọi địa chỉ ghi bên trong: file khác trên máy, hoặc máy khác trong
/// mạng (và gửi cả tên đăng nhập Windows tới đó).
pub fn is_playlist(path: &Path) -> bool {
    // ffmpeg chạy kịch bản AviSynth và VapourSynth nếu máy có cài.
    if matches!(fc_model::paths::extension_of(path).as_str(), "avs" | "avsi" | "vpy") {
        return true;
    }
    // ffmpeg đoán loại file trong tối đa chừng này byte.
    let mut head = Vec::new();
    if !path.is_file() || std::fs::File::open(path).and_then(|f| f.take(1 << 20).read_to_end(&mut head)).is_err() {
        return false;
    }
    let mut head = &head[..];
    // Thẻ ID3 đứng trước thì ffmpeg bỏ qua rồi mới đoán.
    while let [b'I', b'D', b'3', _, _, flags, a, b, c, d, ..] = *head {
        let size = [a, b, c, d].iter().fold(0, |all, byte| all << 7 | (byte & 0x7f) as usize) + if flags & 0x10 != 0 { 20 } else { 10 };
        head = head.get(size..).unwrap_or_default();
    }
    let text = &head[..head.iter().position(|b| *b == 0).unwrap_or(head.len())];
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(text).trim_ascii_start();
    let has = |word: &[u8]| text.windows(word.len()).any(|w| w.eq_ignore_ascii_case(word));
    let session = text.starts_with(b"v=0") && has(b"c=IN IP");
    text.starts_with(b"#EXTM3U") || text.starts_with(b"ffconcat version") || session || text.starts_with(b"<") && (has(b"<MPD") || has(b"<CompositionPlaylist"))
}

/// Không đưa danh sách phát cho ffmpeg. File có `-f` đứng trước là do ta tự ghi, và địa chỉ http là do người dùng nhập.
pub fn check_inputs(command: &Command) -> Result<()> {
    let mut known = false;
    let mut words = command.get_args();
    while let Some(word) = words.next() {
        if word == "-f" {
            known = true;
            words.next();
        } else if word == "-i" {
            let input = words.next().map(Path::new);
            if let Some(input) = input.filter(|i| !known && is_playlist(i)) {
                bail!("{}: {}", input.display(), tr("This is a playlist, not a video or a sound file.", "Đây là danh sách phát, không phải phim hay âm thanh."));
            }
            known = false;
        }
    }
    Ok(())
}

fn command(ffmpeg: &Path) -> Command {
    let mut command = Command::new(ffmpeg);
    platform::hide_window(&mut command).args(["-hide_banner", "-nostdin"]);
    command
}

pub fn run(
    ffmpeg: &Path,
    passes: &[Pass],
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(f32),
) -> Result<()> {
    let result = run_passes(ffmpeg, passes, canceled, progress);
    for temporary in passes.iter().filter_map(|p| p.temporary.as_ref()) {
        let _ = std::fs::remove_file(temporary);
    }
    result
}

fn run_passes(
    ffmpeg: &Path,
    passes: &[Pass],
    canceled: &dyn Fn() -> bool,
    progress: &dyn Fn(f32),
) -> Result<()> {
    let mut done = 0.0;
    for pass in passes {
        let mut command = command(ffmpeg);
        // -n: không bao giờ ghi đè file có sẵn.
        command.args(["-nostats", "-n", "-progress", "pipe:1"]);
        for arg in &pass.args {
            match arg {
                Arg::Plain(arg) => command.arg(arg),
                #[cfg(windows)]
                Arg::Raw(raw) => std::os::windows::process::CommandExt::raw_arg(&mut command, raw),
                #[cfg(not(windows))]
                Arg::Raw(raw) => command.args(split_words(raw)),
            };
        }
        run_command(command, canceled, &|p| progress(done + p * pass.weight))?;
        done += pass.weight;
    }
    Ok(())
}

/// Tách chuỗi tham số do người dùng viết thành từng tham số, theo dấu cách nằm ngoài dấu nháy.
#[cfg(any(test, not(windows)))]
fn split_words(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut characters = text.chars().peekable();
    while let Some(c) = characters.next() {
        match quote {
            None if c.is_whitespace() => words.extend(word.take()),
            None if matches!(c, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            Some(q) if q == c => quote = None,
            // Dấu "\\" chỉ có nghĩa khi đứng trước dấu nháy; bộ lọc của ffmpeg dùng nó cho việc khác.
            _ if c == '\\' && characters.peek() == Some(&'"') => word.get_or_insert_default().extend(characters.next()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
}

fn run_command(mut command: Command, canceled: &dyn Fn() -> bool, progress: &dyn Fn(f32)) -> Result<()> {
    check_inputs(&command)?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("cannot start ffmpeg")?;
    // Nếu ứng dụng bị tắt ngang, ffmpeg cũng dừng theo.
    let _guard = KillOnClose::attach(&child);

    let duration_us = AtomicU64::new(0);
    let position_us = AtomicU64::new(0);
    let stdout = child.stdout.take().expect("stdout đã được nối");
    let stderr = child.stderr.take().expect("stderr đã được nối");

    let (status, log) = std::thread::scope(|scope| {
        scope.spawn(|| {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Some(value) = line.strip_prefix("out_time_us=") {
                    if let Ok(value) = value.trim().parse() {
                        position_us.store(value, Ordering::Relaxed);
                    }
                }
            }
        });
        let log = scope.spawn(|| read_log(stderr, &duration_us));

        let status = loop {
            if canceled() {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(Ok(status)),
                Ok(None) => {}
                Err(error) => {
                    let _ = child.kill();
                    break Some(Err(error));
                }
            }
            let duration = duration_us.load(Ordering::Relaxed);
            if duration > 0 {
                let position = position_us.load(Ordering::Relaxed);
                progress((position as f32 / duration as f32).clamp(0.0, 1.0));
            }
            std::thread::sleep(Duration::from_millis(15));
        };
        (status, log.join().unwrap_or_default())
    });

    match status {
        None => Err(JobError::Canceled.into()),
        Some(status) if status.as_ref().is_ok_and(|s| s.success()) => Ok(()),
        Some(status) => {
            status?;
            bail!("ffmpeg: {}", summarize(&log))
        }
    }
}

fn read_log(stderr: impl Read, duration_us: &AtomicU64) -> Vec<String> {
    let mut tail: Vec<String> = Vec::new();
    let mut reader = BufReader::new(stderr);
    let mut buffer = Vec::new();
    while reader.read_until(b'\n', &mut buffer).is_ok_and(|n| n > 0) {
        let line = String::from_utf8_lossy(&buffer).trim().to_owned();
        buffer.clear();
        if let Some(duration) = line.strip_prefix("Duration: ").and_then(parse_duration) {
            duration_us.fetch_max(duration, Ordering::Relaxed);
        }
        if !line.is_empty() {
            if tail.len() == 50 {
                tail.remove(0);
            }
            tail.push(line);
        }
    }
    tail
}

/// `HH:MM:SS.xx, start: ...` sang micro giây.
fn parse_duration(text: &str) -> Option<u64> {
    let mut parts = text.split(',').next()?.trim().split(':');
    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    Some(((hours * 3600.0 + minutes * 60.0 + seconds) * 1e6) as u64)
}

/// Chọn dòng đầu tiên nói về lỗi: các dòng sau thường chỉ là hệ quả.
fn summarize(log: &[String]) -> String {
    const MARKERS: [&str; 7] = ["Error", "Invalid", "No such", "not found", "Unknown", "does not contain", "matches no streams"];
    log.iter()
        .find(|line| MARKERS.iter().any(|m| line.contains(m)))
        .or_else(|| log.last())
        .cloned()
        .unwrap_or_else(|| "unknown error".to_owned())
}

/// ffmpeg dừng vì file nguồn không có luồng nào hợp với file đích.
pub fn found_no_stream(error: &anyhow::Error) -> bool {
    let message = error.to_string();
    message.contains("does not contain any stream") || message.contains("matches no streams")
}

/// Nhờ ffmpeg đọc một ảnh mà Rust và Windows không đọc được; trả về dữ liệu PNG.
pub fn decode_still(ffmpeg: &Path, input: &Path) -> Result<Vec<u8>> {
    decode_with(ffmpeg, input, &[])
}

/// AVIF trong suốt lưu alpha ở luồng thứ hai, nên phải ghép lại; lỗi nếu ảnh không có luồng đó.
pub fn decode_avif_with_alpha(ffmpeg: &Path, input: &Path) -> Result<Vec<u8>> {
    let graph = "[0:v:0]format=gbrp[c];[0:v:1]format=gray[a];[c][a]alphamerge";
    decode_with(ffmpeg, input, &["-filter_complex", graph])
}

/// Ghép đủ các ô của ảnh HEIC theo bố cục đã đọc.
pub fn decode_heic(ffmpeg: &Path, input: &Path, layout: &crate::heif::Layout) -> Result<Vec<u8>> {
    decode_with(ffmpeg, input, &["-filter_complex", &layout.graph()])
}

fn decode_with(ffmpeg: &Path, input: &Path, filter: &[&str]) -> Result<Vec<u8>> {
    let mut command = command(ffmpeg);
    command
        .args(["-v", "error"])
        // Có bộ lọc riêng thì việc xoay cũng nằm trong đó.
        .args(if filter.is_empty() { &[][..] } else { &["-noautorotate"] })
        .arg("-i")
        .arg(input)
        .args(filter)
        .args(["-frames:v", "1", "-c:v", "png", "-f", "image2pipe", "-"])
        .stdin(Stdio::null());
    check_inputs(&command)?;
    let output = command.output().context("cannot start ffmpeg")?;
    if !output.status.success() || output.stdout.is_empty() {
        let log: Vec<String> =
            String::from_utf8_lossy(&output.stderr).lines().map(str::to_owned).collect();
        bail!("ffmpeg: {}", summarize(&log));
    }
    Ok(output.stdout)
}

/// Mã hoá AVIF từ một file PNG trung gian. `quality` từ 0 đến 100.
pub fn encode_avif(
    ffmpeg: &Path,
    png: &Path,
    output: &Path,
    quality: i32,
    has_alpha: bool,
    canceled: &dyn Fn() -> bool,
) -> Result<()> {
    let quality = quality.clamp(0, 100);
    let crf = ((100 - quality) * 63 + 50) / 100;
    let format = if quality >= 90 { "yuv444p" } else { "yuv420p" };
    let color = format!("scale=out_color_matrix=bt709:out_range=pc,format={format}");

    let mut command = command(ffmpeg);
    command.args(["-nostats", "-n", "-i"]).arg(png);
    if has_alpha {
        // AVIF lưu kênh trong suốt thành một luồng riêng. Luồng này thừa hưởng ma trận màu RGB của PNG,
        // thứ mà AV1 không chấp nhận cho ảnh xám, nên phải khai báo lại.
        let tags = "setparams=colorspace=bt709:range=pc";
        let graph = format!("[0:v]split[c][m];[c]{color}[color];[m]alphaextract,format=gray,{tags}[alpha]");
        command.args(["-filter_complex", &graph, "-map", "[color]", "-map", "[alpha]"]);
    } else {
        command.args(["-vf", &color]);
    }
    command.args([
        "-c:v", "libaom-av1", "-still-picture", "1", "-crf", &crf.to_string(), "-b:v", "0",
        "-cpu-used", "6", "-row-mt", "1", "-frames:v", "1",
        "-color_range", "pc", "-colorspace", "bt709", "-color_primaries", "bt709",
        "-color_trc", "iec61966-2-1",
    ]);
    command.arg(output);
    run_command(command, canceled, &|_| {})
}

/// Mã hoá JPEG XL từ một file PNG trung gian. `quality` từ 0 đến 100; 100 là không mất dữ liệu.
pub fn encode_jxl(ffmpeg: &Path, png: &Path, output: &Path, quality: i32, canceled: &dyn Fn() -> bool) -> Result<()> {
    let mut command = command(ffmpeg);
    command.args(["-nostats", "-n", "-i"]).arg(png);
    command.args(["-c:v", "libjxl", "-distance", &format!("{:.3}", jxl_distance(quality)), "-effort", "7"]);
    command.args(["-frames:v", "1", "-update", "1"]).arg(output);
    run_command(command, canceled, &|_| {})
}

/// Cùng thang chất lượng với công cụ `cjxl`.
fn jxl_distance(quality: i32) -> f32 {
    let q = quality.clamp(0, 100) as f32;
    if q >= 100.0 {
        0.0
    } else if q >= 30.0 {
        0.1 + (100.0 - q) * 0.09
    } else {
        (53.0 / 3000.0 * q * q - 23.0 / 20.0 * q + 25.0).min(15.0)
    }
}

/// Nén từng ô ảnh bằng HEVC vào một file MP4 tạm, để `heif` đóng gói lại.
pub fn encode_hevc_tiles(
    ffmpeg: &Path,
    png: &Path,
    output: &Path,
    quality: i32,
    tiling: &crate::heif::Tiling,
    canceled: &dyn Fn() -> bool,
) -> Result<()> {
    let crf = 10 + (100 - quality.clamp(0, 100)) * 2 / 5;
    let mut command = command(ffmpeg);
    command.args(["-nostats", "-y", "-i"]).arg(png).args(["-vf", &tiling.filter()]);
    command.args([
        "-c:v", "libx265", "-preset", "medium", "-crf", &crf.to_string(), "-tag:v", "hvc1",
        "-x265-params", "log-level=error:info=0:keyint=1:min-keyint=1",
        "-frames:v", &tiling.count().to_string(), "-fps_mode", "passthrough",
        "-color_range", "pc", "-colorspace", "smpte170m", "-color_primaries", "bt709", "-color_trc", "iec61966-2-1",
        "-f", "mp4",
    ]);
    command.arg(output);
    run_command(command, canceled, &|_| {})
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ffmpeg đoán loại theo nội dung, nên một "phim" có thể là danh sách trỏ tới máy khác.
    #[test]
    fn playlists_are_refused() {
        let folder = tempfile::tempdir().unwrap();
        let write = |name: &str, bytes: &[u8]| {
            let path = folder.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        };
        let tagged = [b"ID3\x03\0\0\0\0\0\x02xx".as_slice(), b"#EXTM3U\n"].concat();
        let lists: [(&str, &[u8]); 7] = [
            ("a.mp4", b"#EXTM3U\n//may-khac/x.ts"),
            ("b.mp3", &tagged),
            ("c.mkv", b"ffconcat version 1.0\nfile x"),
            ("d.mp4", b"<?xml version='1.0'?><!-- x --><mpd profiles='urn:mpeg:dash:profile:isoff-main:2011'>"),
            ("e.mp4", b"v=0\r\nc=IN IP4 10.0.0.1\r\n"),
            ("f.avs", b"DirectShowSource(1)"),
            ("g.mp4", b"\xef\xbb\xbf#EXTM3U\n"),
        ];
        for (name, bytes) in lists {
            let path = write(name, bytes);
            assert!(is_playlist(&path), "{name}");
            let mut command = Command::new("ffmpeg");
            assert!(check_inputs(command.arg("-i").arg(&path)).is_err(), "{name}");
        }
        for (name, bytes) in [("a.srt", &b"1\n00:00:01,000 --> 00:00:02,000\n#EXTM3U <MPD\n"[..]), ("a.wav", b"RIFF\0\0\0\0WAVE"), ("rong.mp4", b"")] {
            assert!(!is_playlist(&write(name, bytes)), "{name}");
        }
        // Danh sách do chính ứng dụng ghi, và địa chỉ người dùng nhập, vẫn chạy.
        let mut command = Command::new("ffmpeg");
        command.args(["-f", "concat", "-safe", "0", "-i"]).arg(write("list.txt", b"ffconcat version 1.0\n")).args(["-i", "https://example.com/a.m3u8"]);
        assert!(check_inputs(&command).is_ok());
    }

    #[test]
    fn custom_arguments_are_split() {
        let words = split_words(r#"-vf "scale=1280:-2, eq=1" -metadata title='a b'  -x "" say\"hi "#);
        assert_eq!(words, ["-vf", "scale=1280:-2, eq=1", "-metadata", "title=a b", "-x", "", "say\"hi"]);
    }

    fn flat(pass: &Pass) -> String {
        pass.args
            .iter()
            .map(|a| match a {
                Arg::Plain(a) => a.to_string_lossy().into_owned(),
                Arg::Raw(a) => format!("RAW<{a}>"),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn build(preset: &Preset, acceleration: HardwareAcceleration) -> String {
        let passes = build_passes(preset, Path::new("in put.x"), Path::new("out.y"), acceleration).unwrap();
        assert_eq!(passes.len(), 1);
        flat(&passes[0])
    }

    #[test]
    fn mp4_software_and_hardware() {
        let mut preset = Preset::new("x", OutputType::Mp4);
        assert_eq!(
            build(&preset, HardwareAcceleration::Off),
            "-i in put.x -c:v libx264 -preset medium -crf 23 -c:a aac -q:a 1 \
             -vf scale=trunc(iw*1/2)*2:trunc(ih*1/2)*2,format=yuv420p -movflags +faststart out.y"
        );
        assert!(!build(&Preset::new("x", OutputType::Mkv), HardwareAcceleration::Off).contains("faststart"));
        assert!(build(&Preset::new("x", OutputType::Webm), HardwareAcceleration::Off).ends_with("-vf format=yuv420p|yuva420p out.y"));
        preset.set(keys::VIDEO_ROTATION, "90");
        preset.set(keys::VIDEO_SCALE, "0.75");
        preset.set_bool(keys::ENABLE_AUDIO, false);
        let args = build(&preset, HardwareAcceleration::Cuda);
        assert!(args.starts_with("-hwaccel cuda"), "{args}");
        assert!(args.contains("h264_nvenc -preset p4 -rc constqp -qp 23 -an"), "{args}");
        assert!(args.contains("hwdownload,format=yuv420p,transpose=2"), "{args}");
        assert!(args.contains("iw*0.75/2"), "{args}");
    }

    #[test]
    fn audio() {
        let mut preset = Preset::new("x", OutputType::Mp3);
        assert!(build(&preset, HardwareAcceleration::Off).contains("libmp3lame -q:a 2 -id3v2"));
        preset.set(keys::AUDIO_ENCODING_MODE, "Mp3CBR");
        preset.set(keys::AUDIO_CHANNEL_COUNT, "1");
        assert!(build(&preset, HardwareAcceleration::Off).contains("-b:a 190k -ac 1"));
    }

    #[test]
    fn custom_command_is_raw() {
        let mut preset = Preset::new("x", OutputType::Mp4);
        preset.set_bool(keys::ENABLE_CUSTOM_COMMAND, true);
        preset.set(keys::CUSTOM_COMMAND, "-vf \"scale=-2:720\"");
        assert_eq!(build(&preset, HardwareAcceleration::Off), "-i in put.x RAW<-vf \"scale=-2:720\"> out.y");
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("00:01:02.50, start: 0.0"), Some(62_500_000));
        assert_eq!(parse_duration("N/A, start"), None);
    }
}
