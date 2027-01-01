//! Sách và tài liệu thành audiobook, đọc bằng giọng AI chạy trên máy.
//!
//! Cả cuốn sách được chia thành những phần chừng nửa phút. Phần nào đọc xong thì cất ngay vào thư mục làm việc, nên bị
//! huỷ, tắt máy hay mất điện giữa chừng thì lần sau đọc tiếp từ đó.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use fc_book::{Book, BookError, Section};
use fc_capture::tr;
use fc_cut::run as ffmpeg;
use fc_engine::books;
use fc_engine::platform::{ComGuard, KeepAwake};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use crate::media::clock;
use crate::narrate::voices::{Language, Voice};
use crate::narrate::{Gap, Reader};
use crate::neural::cores;
use crate::output::{Draft, beside, clean_name, name, stem, unused};
use crate::system::{free_memory, lock_file};
use crate::text::on_apartment;
use crate::{Control, Field, Report, Values};

/// Đổi khi cách đọc thay đổi, để không ghép tiếng cũ với tiếng mới.
const VERSION: &str = "1";
/// Số âm vị mỗi phần, chừng nửa phút tiếng.
const PART: usize = 450;
/// Bản đọc thử: chừng một phút.
const SAMPLE: usize = 900;
/// Nhiều luồng hơn cho một bộ đọc gần như không nhanh thêm; chạy nhiều bộ đọc cùng lúc thì có.
const THREADS: usize = 2;
const KEPT_DAYS: u64 = 14;

pub fn fields(files: &[PathBuf]) -> Vec<Field> {
    let guess = match files.first() {
        Some(file) => language_of(file),
        None => Language::offered().first().copied(),
    };
    let choices = Language::choices();
    let mut options: Vec<(&str, &str)> = choices.iter().map(|(id, name)| (*id, name.as_str())).collect();
    if guess.is_none() {
        options.insert(0, ("", tr("Choose the language...", "Hãy chọn ngôn ngữ...")));
    }
    let mut fields = vec![Field::choice("language", tr("Language of the book", "Ngôn ngữ của sách"), &options, guess.map_or("", |l| l.id)).transient()];
    for language in Language::offered() {
        let voices: Vec<(&str, String)> = language.voices.iter().map(|v| (v.id, v.label())).collect();
        let voices: Vec<(&str, &str)> = voices.iter().map(|(id, label)| (*id, label.as_str())).collect();
        fields.push(Field::choice(language.field, tr("Voice", "Giọng đọc"), &voices, voices[0].0).when("language", std::slice::from_ref(&language.id)));
    }
    fields.push(Field::number("speed", tr("Speed", "Tốc độ"), (0.5, 2.0, 0.1), "x", 1.0));
    fields.push(Field::choice(
        "format",
        tr("Save as", "Lưu thành"),
        &[
            ("m4b", tr("M4B, one file with chapters and a cover", "M4B, một file có chương và ảnh bìa")),
            ("mp3", tr("MP3, one file", "MP3, một file")),
            ("mp3-chapters", tr("MP3, one file per chapter", "MP3, mỗi chương một file")),
        ],
        "m4b",
    ));
    fields.push(Field::switch("sample", tr("Only read about one minute, to try the voice", "Chỉ đọc thử khoảng một phút để nghe giọng"), false).transient());
    fields
}

/// Thành phần phải tải cho ngôn ngữ đã chọn.
pub fn component(values: &Values) -> Option<&'static str> {
    Language::find(values.text("language")).map(Language::component)
}

/// Tài liệu phải nhờ Office mới mở được thì không mở chỉ để đoán: đoán theo ngôn ngữ của ứng dụng.
fn language_of(file: &Path) -> Option<&'static Language> {
    if !fc_book::can_read(&fc_model::paths::extension_of(file)) {
        return Language::find(Language::offered().first()?.id);
    }
    match fc_book::read(file, &fc_book::Control { progress: &|_| {}, canceled: &|| false }) {
        // Sách không ghi ngôn ngữ thì đoán theo chữ.
        Ok(book) if book.meta.language.trim().is_empty() => {
            let sections = book.sections();
            let text: Vec<&str> = sections.iter().flat_map(|s| &s.paragraphs).map(|p| p.text.as_str()).take(200).collect();
            Language::of_book(crate::text::language_of(&text.join("\n")))
        }
        Ok(book) => Language::of_book(&book.meta.language),
        // Lỗi của file sẽ hiện ra khi chạy.
        Err(_) => Language::offered().first().copied(),
    }
}

pub fn run(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let language = Language::find(values.text("language")).context(tr("Choose the language of the book first.", "Hãy chọn ngôn ngữ của sách trước."))?;
    let voice = language.voices.iter().find(|v| values.is(language.field, v.id)).unwrap_or(&language.voices[0]);
    let _awake = KeepAwake::new(false);
    clean_up();
    let mut results = Vec::new();
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / files.len() as f64, (index + 1) as f64 / files.len() as f64);
        let result = read_book(file, language, voice, values, share, control);
        control.check()?;
        results.push(result);
        control.set_progress(share.1);
    }
    Ok(Report::collect(files, results))
}

/// Một phần đọc liền một mạch: âm vị và khoảng nghỉ sau nó, tính bằng giây.
#[derive(Clone, Debug, Default, PartialEq)]
struct Part {
    section: usize,
    pieces: Vec<(String, f64)>,
}

impl Part {
    fn size(&self) -> usize {
        self.pieces.iter().map(|(s, _)| s.chars().count()).sum()
    }
}

fn read_book(file: &Path, language: &Language, voice: &Voice, values: &Values, share: (f64, f64), control: &Control) -> Result<Report> {
    let at = |part: f64| share.0 + (share.1 - share.0) * part;
    let ffmpeg = ffmpeg::ffmpeg()?;
    let book = on_apartment(|| books::read(file, true, &fc_book::Control { progress: &|p| control.set_progress(at(0.01 * f64::from(p))), canceled: &|| control.is_canceled() })).map_err(explain)?;
    let title = if book.meta.title.is_empty() { stem(file) } else { book.meta.title.clone() };
    let mut sections = book.sections();
    if sections.is_empty() {
        bail!(tr("There is no text to read.", "Không có chữ để đọc."));
    }
    let sample = values.on("sample");
    if sample {
        shorten(&mut sections);
    }
    let mut reader = voice.open(THREADS)?;
    let parts = split(&sections, reader.as_mut(), if sample { PART / 2 } else { PART }, control)?;
    if parts.is_empty() {
        bail!(tr("There is no text to read.", "Không có chữ để đọc."));
    }
    control.set_progress(at(0.02));

    let work = Workplace::open(voice.id, &parts)?;
    let kept = work.sounds(parts.len()).iter().flatten().count();
    read_parts(&parts, reader, &|| voice.open(THREADS), &work, &ffmpeg, (at(0.02), at(0.93)), control)?;
    let sounds: Vec<Sound> = work.sounds(parts.len()).into_iter().collect::<Option<_>>().context("a part is missing")?;

    let tags = Tags { title: &title, book: &book, voice, speed: values.number("speed").clamp(0.5, 2.0), language };
    let cover = book.cover_picture().and_then(|data| write_cover(&data, &work.folder));
    let share = (at(0.93), at(1.0));
    let mut report = Report::default();
    if !sample && values.is("format", "mp3-chapters") {
        report.files.push(write_chapters(file, &sections, &sounds, &tags, cover.as_deref(), &work, &ffmpeg, share, control)?);
    } else {
        let (suffix, extension) = if sample { (tr("_sample", "_đọc thử"), "mp3") } else { ("", if values.is("format", "m4b") { "m4b" } else { "mp3" }) };
        let draft = Draft::new(beside(file, suffix, extension));
        let chapters: Vec<(String, f64)> = if sample { Vec::new() } else { chapters(&sections, &sounds, &title) };
        encode(&sounds, &chapters, &tags, cover.as_deref(), None, &draft.temporary, &work, &ffmpeg, share, control)?;
        report.files.push(draft.keep()?);
    }
    let length: f64 = sounds.iter().map(Sound::seconds).sum::<f64>() / tags.speed;
    let mut note = format!("{}: {}", name(&report.files[0]), clock(length));
    if !sample && sections.len() > 1 {
        note.push_str(&format!(", {} {}", tr("chapters:", "số chương:"), sections.len()));
    }
    report.notes.push(note);
    if kept > 0 {
        report.notes.push(tr("Continued from the part read last time.", "Đã đọc tiếp từ phần làm dở lần trước.").into());
    }
    if let Some(other) = Language::of_book(&book.meta.language).filter(|l| l.component() != language.component()) {
        report.notes.push(format!("{}: {} {}", name(file), tr("the text looks like", "chữ trong file có vẻ là"), other.name()));
    }
    work.finish();
    Ok(report)
}

fn explain(error: anyhow::Error) -> anyhow::Error {
    match error.downcast_ref() {
        Some(BookError::Protected) => anyhow!(tr("This book is protected against copying (DRM), so it cannot be opened here.", "Sách này bị khoá bản quyền (DRM) nên không mở được ở đây.")),
        Some(BookError::NoText) => anyhow!(tr("This document has no text, only scanned pages. Copy the text with OCR first.", "Tài liệu này không có chữ, chỉ có trang scan. Hãy lấy chữ bằng OCR trước.")),
        _ => error,
    }
}

/// Bản đọc thử bỏ qua trang bản quyền, lời đề tặng: bắt đầu từ chương dài đầu tiên. Tài liệu ngắn thì đọc từ đầu.
fn shorten(sections: &mut Vec<Section>) {
    let length = |s: &Section| s.paragraphs.iter().map(|p| p.text.chars().count()).sum::<usize>();
    let start = sections.iter().position(|s| !s.title.is_empty() && length(s) > SAMPLE).or_else(|| sections.iter().position(|s| length(s) > SAMPLE)).unwrap_or(0);
    sections.drain(..start);
    let mut left = SAMPLE;
    for section in sections.iter_mut() {
        section.paragraphs.retain_mut(|paragraph| {
            let size = paragraph.text.chars().count();
            if left == 0 {
                return false;
            }
            if size > left {
                // Đoạn cuối quá dài thì dừng ở cuối câu.
                let mut kept = String::new();
                for sentence in crate::narrate::chunks::sentences(&paragraph.text) {
                    if !kept.is_empty() && kept.chars().count() + sentence.chars().count() > left {
                        break;
                    }
                    kept.push_str(&sentence);
                    kept.push(' ');
                }
                paragraph.text = kept.trim_end().to_owned();
            }
            left = left.saturating_sub(size);
            true
        });
    }
    sections.retain(|s| !s.paragraphs.is_empty());
}

/// Đổi cả cuốn sách thành âm vị rồi chia phần. Phần nào cũng nằm gọn trong một chương.
fn split(sections: &[Section], reader: &mut dyn Reader, limit: usize, control: &Control) -> Result<Vec<Part>> {
    let mut parts: Vec<Part> = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        let mut open = Part { section: index, ..Part::default() };
        for paragraph in &section.paragraphs {
            control.check()?;
            // PDF làm trên máy Mac hay tách rời chữ và dấu.
            let mut pieces = reader.pieces(&paragraph.text.nfc().collect::<String>())?;
            let Some(last) = pieces.last_mut() else { continue };
            last.gap = Gap::Paragraph;
            let count = pieces.len();
            for (at, piece) in pieces.into_iter().enumerate() {
                let pause = if paragraph.heading && at + 1 == count { 1.2 } else { piece.gap.seconds() };
                open.pieces.push((piece.sounds, pause));
                if open.size() >= limit {
                    parts.push(std::mem::replace(&mut open, Part { section: index, ..Part::default() }));
                }
            }
        }
        if !open.pieces.is_empty() {
            parts.push(open);
        }
        if let Some(last) = parts.last_mut().filter(|p| p.section == index).and_then(|p| p.pieces.last_mut()) {
            last.1 = 1.8;
        }
    }
    Ok(parts)
}

/// Một phần đã đọc xong.
#[derive(Clone, Debug)]
struct Sound {
    path: PathBuf,
    samples: u64,
    rate: u32,
    section: usize,
}

impl Sound {
    fn seconds(&self) -> f64 {
        self.samples as f64 / f64::from(self.rate)
    }
}

/// Thư mục cất các phần đã đọc của một cuốn sách. Tên thư mục suy từ giọng và toàn bộ lời đọc, nên sách sửa đi là làm lại.
struct Workplace {
    folder: PathBuf,
    sections: Vec<usize>,
    /// Giữ khoá để hai cửa sổ không cùng đọc một cuốn.
    lock: Option<File>,
}

fn store() -> Result<PathBuf> {
    Ok(fc_model::settings::user_settings_path().context("the settings folder is unknown")?.with_file_name("Audiobooks"))
}

const LOCK: &str = ".lock";

/// Xoá những cuốn làm dở đã bỏ lâu ngày.
fn clean_up() {
    let old = |path: &Path| fs::metadata(path.join(LOCK)).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > Duration::from_secs(KEPT_DAYS * 86_400)));
    for entry in store().and_then(|s| Ok(fs::read_dir(s)?)).into_iter().flatten().flatten() {
        // Mở được khoá nghĩa là không ai đang dùng.
        if old(&entry.path()) && lock_file(&entry.path().join(LOCK), false).is_ok() {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

impl Workplace {
    fn open(voice: &str, parts: &[Part]) -> Result<Workplace> {
        Workplace::open_in(&store()?, voice, parts)
    }

    fn open_in(store: &Path, voice: &str, parts: &[Part]) -> Result<Workplace> {
        let mut hash = Sha256::new();
        hash.update(format!("{VERSION}\n{voice}\n"));
        for part in parts {
            hash.update(format!("#{}\n", part.section));
            for (sounds, pause) in &part.pieces {
                hash.update(format!("{sounds}\n{pause}\n"));
            }
        }
        let key: String = hash.finalize().iter().take(10).map(|b| format!("{b:02x}")).collect();
        let folder = store.join(key);
        fs::create_dir_all(&folder).with_context(|| format!("{} {}", tr("Cannot write to", "Không ghi được vào"), folder.display()))?;
        let lock = lock_file(&folder.join(LOCK), true);
        let mut lock = lock.map_err(|_| anyhow!(tr("Another window is already reading this book with this voice.", "Một cửa sổ khác đang đọc cuốn này bằng giọng này.")))?;
        // Ghi để cập nhật ngày sửa, dùng khi dọn những cuốn bỏ dở.
        lock.write_all(b"1")?;
        Ok(Workplace { folder, sections: parts.iter().map(|p| p.section).collect(), lock: Some(lock) })
    }

    /// Tên file ghi luôn số mẫu và tần số, khỏi phải mở ra xem.
    fn sounds(&self, count: usize) -> Vec<Option<Sound>> {
        let mut sounds = vec![None; count];
        for path in fs::read_dir(&self.folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "flac")) {
            let numbers: Vec<u64> = stem(&path).split('-').filter_map(|n| n.parse().ok()).collect();
            if let [index, samples, rate] = numbers[..] {
                if let Some(place) = sounds.get_mut(index as usize) {
                    *place = Some(Sound { path, samples, rate: rate as u32, section: self.sections[index as usize] });
                }
            }
        }
        sounds
    }

    /// Nén không mất tiếng để cả cuốn sách không chiếm hàng GB.
    fn keep(&self, index: usize, sound: &[f32], rate: u32, ffmpeg: &Path) -> Result<()> {
        let (wav, draft) = (self.folder.join(format!("{index:05}.wav")), self.folder.join(format!("{index:05}.part")));
        write_wav(&wav, sound, rate)?;
        let mut command = ffmpeg::command(ffmpeg);
        command.args(["-y", "-loglevel", "error", "-i"]).arg(&wav).args(["-c:a", "flac", "-f", "flac"]).arg(&draft);
        let output = command.output().context("cannot start ffmpeg")?;
        let _ = fs::remove_file(&wav);
        if !output.status.success() {
            let _ = fs::remove_file(&draft);
            bail!("ffmpeg: {}", String::from_utf8_lossy(&output.stderr).trim());
        }
        fs::rename(&draft, self.folder.join(format!("{index:05}-{}-{rate}.flac", sound.len())))?;
        Ok(())
    }

    fn finish(mut self) {
        self.lock = None;
        let _ = fs::remove_dir_all(&self.folder);
    }
}

pub fn write_wav(path: &Path, sound: &[f32], rate: u32) -> Result<()> {
    let length = u32::try_from(sound.len() * 2)?;
    let mut bytes = Vec::with_capacity(sound.len() * 2 + 44);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(length + 36).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(b"\x02\0\x10\0data");
    bytes.extend_from_slice(&length.to_le_bytes());
    bytes.extend(sound.iter().flat_map(|v| ((v.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes()));
    fs::write(path, bytes).with_context(|| format!("{} {}", tr("Cannot write", "Không ghi được"), path.display()))
}

type Open<'a> = &'a (dyn Fn() -> Result<Box<dyn Reader>> + Sync);

/// Vài bộ đọc chạy cùng lúc, mỗi bộ lấy phần kế tiếp chưa ai đọc. `first` đã mở sẵn cho luồng đầu; các luồng khác tự mở bằng `open`.
fn read_parts(parts: &[Part], first: Box<dyn Reader>, open: Open, work: &Workplace, ffmpeg: &Path, share: (f64, f64), control: &Control) -> Result<()> {
    let sounds = work.sounds(parts.len());
    let missing: Vec<usize> = (0..parts.len()).filter(|i| sounds[*i].is_none()).collect();
    let total: usize = parts.iter().map(Part::size).sum::<usize>().max(1);
    let done = AtomicUsize::new(parts.iter().zip(&sounds).filter(|(_, s)| s.is_some()).map(|(p, _)| p.size()).sum());
    let report = |count: usize| control.set_progress(share.0 + (share.1 - share.0) * (done.fetch_add(count, Ordering::Relaxed) + count) as f64 / total as f64);
    report(0);
    // Mỗi bộ đọc cần chừng 600 MB; máy ít RAM trống thì chạy ít bộ đọc để không phải ghi ra đĩa.
    let workers = (cores() / 2).min((free_memory() / 1_000_000_000) as usize).clamp(1, 3).min(missing.len());
    let (next, failed) = (AtomicUsize::new(0), AtomicBool::new(false));
    let error: Mutex<Option<anyhow::Error>> = Mutex::default();
    let work_through = |reader: Option<Box<dyn Reader>>| -> Result<()> {
        let _com = ComGuard::multithreaded();
        let mut reader = match reader {
            Some(reader) => reader,
            None => open()?,
        };
        loop {
            let Some(index) = missing.get(next.fetch_add(1, Ordering::Relaxed)).copied() else { return Ok(()) };
            let rate = reader.rate();
            let mut sound = Vec::new();
            for (sounds, pause) in &parts[index].pieces {
                if control.is_canceled() || failed.load(Ordering::Relaxed) {
                    return Ok(());
                }
                join(&mut sound, &reader.say(sounds)?, *pause, rate);
                report(sounds.chars().count());
            }
            work.keep(index, &sound, rate, ffmpeg)?;
        }
    };
    let mut first = Some(first);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let reader = first.take();
            let (work_through, failed, error) = (&work_through, &failed, &error);
            scope.spawn(move || {
                if let Err(problem) = work_through(reader) {
                    failed.store(true, Ordering::Relaxed);
                    error.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(problem);
                }
            });
        }
    });
    control.check()?;
    match error.into_inner().unwrap_or_else(PoisonError::into_inner) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Dưới mức này coi như im lặng (-45 dB).
const QUIET: f32 = 0.0056;

/// Nối một đoạn vào sau, để khoảng im lặng nghe được đúng bằng `pause` bất kể mô hình chừa bao nhiêu ở hai đầu.
pub fn join(sound: &mut Vec<f32>, piece: &[f32], pause: f64, rate: u32) {
    let at = |seconds: f64| (seconds * f64::from(rate)) as usize;
    let loud = |v: &f32| v.abs() > QUIET;
    let (Some(start), Some(end)) = (piece.iter().position(loud), piece.iter().rposition(loud)) else { return };
    let (start, end) = (start.saturating_sub(at(0.03)), (end + at(0.06)).min(piece.len()));
    let piece = &piece[start..end];
    let peak = piece.iter().fold(0f32, |m, v| m.max(v.abs()));
    let gain = if peak > 0.97 { 0.97 / peak } else { 1.0 };
    // Vào ra êm để không có tiếng lách tách ở chỗ nối.
    let (rise, fall) = (at(0.005).max(1), at(0.015).max(1));
    sound.extend(piece.iter().enumerate().map(|(i, v)| v * gain * (i as f32 / rise as f32).min(1.0) * ((piece.len() - 1 - i) as f32 / fall as f32).min(1.0)));
    sound.extend(std::iter::repeat_n(0.0, at(pause).saturating_sub(at(0.09))));
}

/// Tên và số giây của từng chương, ở tốc độ gốc.
fn chapters(sections: &[Section], sounds: &[Sound], title: &str) -> Vec<(String, f64)> {
    let length = |index: usize| sounds.iter().filter(|s| s.section == index).map(Sound::seconds).sum::<f64>();
    sections.iter().enumerate().map(|(i, _)| (section_title(sections, i, title), length(i))).filter(|(_, length)| *length > 0.0).collect()
}

fn section_title(sections: &[Section], index: usize, title: &str) -> String {
    match sections[index].title.as_str() {
        "" if index == 0 => title.to_owned(),
        "" => format!("{} {}", tr("Part", "Phần"), index + 1),
        name => name.to_owned(),
    }
}

struct Tags<'a> {
    title: &'a str,
    book: &'a Book,
    voice: &'a Voice,
    speed: f64,
    language: &'a Language,
}

impl Tags<'_> {
    /// Ghi rõ là giọng AI, để người nghe biết.
    fn list(&self) -> Vec<(&'static str, String)> {
        let engine = self.language.engine();
        let author = self.book.meta.authors.join(", ");
        let mut tags = vec![
            ("album", self.title.to_owned()),
            ("composer", format!("{} ({engine})", self.voice.name())),
            ("genre", "Audiobook".to_owned()),
            ("comment", format!("{} {engine} - Ctrl-Alt-Kit", tr("Read by an AI voice:", "Đọc bằng giọng AI:"))),
        ];
        if !author.is_empty() {
            tags.extend([("artist", author.clone()), ("album_artist", author)]);
        }
        tags
    }
}

fn write_cover(data: &[u8], folder: &Path) -> Option<PathBuf> {
    let picture = image::load_from_memory(data).ok()?;
    let picture = if picture.width().max(picture.height()) > 1400 { picture.thumbnail(1400, 1400) } else { picture };
    let path = folder.join("cover.jpg");
    image::codecs::jpeg::JpegEncoder::new_with_quality(File::create(&path).ok()?, 88).encode_image(&picture.to_rgb8()).ok()?;
    Some(path)
}

/// Ký tự có nghĩa riêng trong file mô tả của ffmpeg.
fn escaped(text: &str) -> String {
    let mut output = String::new();
    for c in text.chars() {
        if "=;#\\\n".contains(c) {
            output.push('\\');
        }
        output.push(c);
    }
    output
}

fn description(title: &str, tags: &Tags, track: Option<(usize, usize)>, chapters: &[(String, f64)]) -> String {
    let mut text = format!(";FFMETADATA1\ntitle={}\n", escaped(title));
    for (key, value) in tags.list() {
        text.push_str(&format!("{key}={}\n", escaped(&value)));
    }
    if let Some((number, total)) = track {
        text.push_str(&format!("track={number}/{total}\n"));
    }
    let mut at = 0.0;
    for (name, length) in chapters {
        let end = at + length / tags.speed;
        text.push_str(&format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={:.0}\nEND={:.0}\ntitle={}\n", at * 1000.0, end * 1000.0, escaped(name)));
        at = end;
    }
    text
}

/// Nối các phần rồi nén một lượt.
#[allow(clippy::too_many_arguments)]
fn encode(sounds: &[Sound], chapters: &[(String, f64)], tags: &Tags, cover: Option<&Path>, track: Option<(&str, usize, usize)>, output: &Path, work: &Workplace, ffmpeg: &Path, share: (f64, f64), control: &Control) -> Result<()> {
    let (list, about) = (work.folder.join("list.txt"), work.folder.join("about.txt"));
    // Đường dẫn tương đối: tên thư mục người dùng có thể có dấu nháy.
    let names: String = sounds.iter().map(|s| format!("file '{}'\n", name(&s.path))).collect();
    fs::write(&list, names)?;
    fs::write(&about, description(track.map_or(tags.title, |t| t.0), tags, track.map(|t| (t.1, t.2)), chapters))?;
    let m4b = output.extension().is_some_and(|e| e == "m4b");
    let mut command = ffmpeg::command(ffmpeg);
    command.args(["-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i"]).arg(&list).args(["-f", "ffmetadata", "-i"]).arg(&about);
    if let Some(cover) = cover {
        command.arg("-i").arg(cover);
    }
    command.args(["-map", "0:a", "-map_metadata", "1", "-map_chapters", "1"]);
    if cover.is_some() {
        command.args(["-map", "2:v", "-c:v", "copy", "-disposition:v", "attached_pic"]);
    }
    if (tags.speed - 1.0).abs() > 0.001 {
        command.args(["-af", &format!("atempo={:.3}", tags.speed)]);
    }
    let wide = sounds.first().is_some_and(|s| s.rate > 24_000);
    if m4b {
        command.args(["-c:a", "aac", "-b:a", if wide { "96k" } else { "64k" }, "-movflags", "+faststart", "-f", "ipod"]);
    } else {
        command.args(["-c:a", "libmp3lame", "-b:a", if wide { "96k" } else { "64k" }, "-id3v2_version", "3", "-f", "mp3"]);
    }
    let length = sounds.iter().map(Sound::seconds).sum::<f64>() / tags.speed;
    ffmpeg::run(command.arg(output), length, share, control)?;
    Ok(())
}

/// Mỗi chương một file, trong một thư mục mang tên sách.
#[allow(clippy::too_many_arguments)]
fn write_chapters(file: &Path, sections: &[Section], sounds: &[Sound], tags: &Tags, cover: Option<&Path>, work: &Workplace, ffmpeg: &Path, share: (f64, f64), control: &Control) -> Result<PathBuf> {
    let folder = unused(beside(file, tr("_audiobook", "_sách nói"), ""));
    fs::create_dir(&folder).with_context(|| format!("{} {}", tr("Cannot write to", "Không ghi được vào"), folder.display()))?;
    let wanted: Vec<usize> = (0..sections.len()).filter(|i| sounds.iter().any(|s| s.section == *i)).collect();
    let total: f64 = sounds.iter().map(Sound::seconds).sum();
    let digits = wanted.len().to_string().len().max(2);
    let mut done = 0.0;
    let result = wanted.iter().enumerate().try_for_each(|(number, index)| {
        let own: Vec<Sound> = sounds.iter().filter(|s| s.section == *index).cloned().collect();
        let title = section_title(sections, *index, tags.title);
        let path = folder.join(format!("{:0digits$} {}.mp3", number + 1, clean_name(&title).chars().take(80).collect::<String>().trim_end()));
        let length: f64 = own.iter().map(Sound::seconds).sum();
        let part = |at: f64| share.0 + (share.1 - share.0) * at / total;
        let step = (part(done), part(done + length));
        done += length;
        encode(&own, &[], tags, cover, Some((&title, number + 1, wanted.len())), &path, work, ffmpeg, step, control)
    });
    if result.is_err() {
        // Thư mục này vừa được tạo ở trên, bên trong chỉ có file dở của lượt này.
        let _ = fs::remove_dir_all(&folder);
    }
    result.map(|()| folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::narrate::voices::LANGUAGES;
    use crate::narrate::Piece;
    use fc_book::Paragraph;

    /// "Đọc" mỗi ký tự thành 100 mẫu.
    struct Fake;

    impl Reader for Fake {
        fn rate(&self) -> u32 {
            8000
        }

        fn pieces(&mut self, paragraph: &str) -> Result<Vec<Piece>> {
            Ok(paragraph.split_inclusive('.').map(|s| Piece { sounds: s.trim().to_owned(), gap: Gap::Sentence }).collect())
        }

        fn say(&mut self, sounds: &str) -> Result<Vec<f32>> {
            Ok((0..sounds.chars().count() * 100).map(|i| (i as f32 * 0.3).sin() * 0.4).collect())
        }
    }

    fn sections() -> Vec<Section> {
        let paragraph = |text: &str, heading| Paragraph { text: text.into(), heading };
        vec![
            Section { title: String::new(), paragraphs: vec![paragraph("Lời đề tặng.", false)] },
            Section { title: "Một; hai = ba".into(), paragraphs: vec![paragraph("Chương một", true), paragraph(&"Câu này dài vừa phải. ".repeat(60), false)] },
        ]
    }

    #[test]
    fn parts_stay_inside_their_chapter() {
        let parts = split(&sections(), &mut Fake, 100, &Control::default()).unwrap();
        assert_eq!(parts[0], Part { section: 0, pieces: vec![("Lời đề tặng.".into(), 1.8)] });
        assert_eq!(parts[1].pieces[0], ("Chương một".to_owned(), 1.2));
        assert!(parts.len() > 5 && parts[1..].iter().all(|p| p.section == 1 && p.size() < 130));
        assert_eq!(parts.last().unwrap().pieces.last().unwrap().1, 1.8);
    }

    #[test]
    fn a_sample_is_short_and_ends_with_a_sentence() {
        let mut sections = sections();
        shorten(&mut sections);
        assert_eq!(sections.len(), 1);
        let last = &sections[0].paragraphs[1].text;
        assert!(last.ends_with("phải.") && (SAMPLE - 50..=SAMPLE).contains(&last.chars().count()), "{}", last.chars().count());

        // Tài liệu ngắn: đủ mọi phần.
        let short = |title: &str| Section { title: title.into(), paragraphs: vec![Paragraph { text: "Một câu.".into(), heading: false }] };
        let mut sections = vec![short("a"), short("b")];
        shorten(&mut sections);
        assert_eq!(sections.len(), 2);
    }

    #[test]
    fn pauses_are_exact() {
        let mut sound = Vec::new();
        let mut piece = vec![0.0f32; 4000];
        piece.extend((0..8000).map(|i| if i % 2 == 0 { 1.4 } else { -1.4 }));
        piece.extend([0.0; 4000]);
        join(&mut sound, &piece, 0.5, 8000);
        join(&mut sound, &[0.0; 100], 0.5, 8000);
        assert!((sound.len() as i64 - 12_000).abs() < 20, "{}", sound.len());
        assert!(sound.iter().all(|v| v.abs() <= 0.971) && sound[0] == 0.0);
    }

    #[test]
    fn work_is_kept_and_belongs_to_one_window() {
        let Ok(ffmpeg) = ffmpeg::ffmpeg() else { return };
        let store = tempfile::tempdir().unwrap();
        let sections = sections();
        let mut parts = split(&sections, &mut Fake, 400, &Control::default()).unwrap();
        let work = Workplace::open_in(store.path(), "x", &parts).unwrap();
        assert!(Workplace::open_in(store.path(), "x", &parts).is_err());
        work.keep(1, &[0.1; 8000], 8000, &ffmpeg).unwrap();
        drop(work);
        let work = Workplace::open_in(store.path(), "x", &parts).unwrap();
        let sounds = work.sounds(parts.len());
        assert!(sounds[0].is_none() && sounds[1].as_ref().is_some_and(|s| s.samples == 8000 && s.rate == 8000 && s.section == 1));

        // Đọc nốt phần còn lại rồi ghép thành M4B có chương.
        let voice = &LANGUAGES[0].voices[0];
        let control = Control::default();
        read_parts(&parts, Box::new(Fake), &|| Ok(Box::new(Fake)), &work, &ffmpeg, (0.0, 1.0), &control).unwrap();
        let sounds: Vec<Sound> = work.sounds(parts.len()).into_iter().collect::<Option<_>>().unwrap();
        let mut book = Book::default();
        book.meta.authors = vec!["Tác giả".into()];
        let tags = Tags { title: "Sách = hay", book: &book, voice, speed: 2.0, language: &LANGUAGES[0] };
        let output = store.path().join("a.m4b");
        encode(&sounds, &chapters(&sections, &sounds, "Sách"), &tags, None, None, &output, &work, &ffmpeg, (0.0, 1.0), &control).unwrap();
        let expected = sounds.iter().map(Sound::seconds).sum::<f64>() / 2.0;
        let length = fc_cut::media::duration_of(&output).unwrap();
        assert!((length - expected).abs() < 0.2, "{length} {expected}");

        let folder = write_chapters(&store.path().join("b.txt"), &sections, &sounds, &tags, None, &work, &ffmpeg, (0.0, 1.0), &control).unwrap();
        let mut names: Vec<String> = fs::read_dir(folder).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["01 Sách = hay.mp3", "02 Một; hai = ba.mp3"]);
        let place = work.folder.clone();
        work.finish();
        assert!(!place.exists());
        parts[0].pieces[0].0.push('x');
        assert_ne!(Workplace::open_in(store.path(), "x", &parts).unwrap().folder, place);
    }
}
