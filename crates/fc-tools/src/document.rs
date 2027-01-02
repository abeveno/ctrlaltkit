//! Công cụ tài liệu.

use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use fc_capture::{effects, tr};
use fc_cut::run as ffmpeg;
use fc_engine::office::{self, OfficeApp};
use fc_engine::platform::{ComGuard, TemporaryFile, temporary_file};
use fc_model::paths::extension_of;
use image::{DynamicImage, GenericImageView, ImageFormat};

use crate::output::{self, Draft, beside, readable_size, size_of};
use crate::text::on_apartment;
use crate::{Control, Field, Input, Report, Values, pdf, picture, speech, spelling, text};

pub fn fields(id: &str) -> Vec<Field> {
    match id {
        "pdf-merge" => vec![
            Field::new("name", tr("Name of the new file", "Tên file mới"), Input::Text("merged"), tr("merged", "gộp")),
            Field::choice("order", tr("Order", "Thứ tự"), &[("name", tr("By name", "Theo tên")), ("given", tr("As selected", "Như lúc chọn"))], "name"),
        ],
        "pdf-split" => vec![
            Field::choice(
                "mode",
                tr("How", "Cách tách"),
                &[
                    ("each", tr("One file per page", "Mỗi trang một file")),
                    ("every", tr("Every few pages", "Cứ vài trang một file")),
                    ("ranges", tr("The pages I choose", "Theo số trang tôi chọn")),
                    ("one", tr("The pages I choose, in one file", "Các trang tôi chọn, trong một file")),
                ],
                "each",
            ),
            Field::number("every", tr("Pages in each file", "Số trang mỗi file"), (1.0, 5000.0, 1.0), "", 10.0).when("mode", &["every"]),
            Field::new("ranges", tr("Pages, one file for each part", "Số trang, mỗi phần một file"), Input::Text("1-3, 5, 8-"), "").when("mode", &["ranges"]).transient(),
            Field::new("pages", tr("Pages to keep, in this order", "Các trang giữ lại, theo thứ tự này"), Input::Text("1-3, 5, 8-"), "").when("mode", &["one"]).transient(),
        ],
        "pdf-compress" => vec![Field::choice(
            "level",
            tr("Pictures in the document", "Ảnh trong tài liệu"),
            &[
                ("print", tr("Sharp enough to print (200 dpi)", "Đủ nét để in (200 dpi)")),
                ("screen", tr("For reading on screen (130 dpi)", "Để đọc trên màn hình (130 dpi)")),
                ("small", tr("As small as possible (90 dpi)", "Nhỏ nhất có thể (90 dpi)")),
            ],
            "screen",
        )],
        "spelling" => vec![Field::switch("save", tr("Also save the list in a .txt file", "Lưu thêm danh sách ra file .txt"), false)],
        _ => {
            let _com = ComGuard::multithreaded();
            let mut options = vec![("".to_owned(), tr("Match the language of the text", "Theo ngôn ngữ của chữ").to_owned())];
            options.extend(speech::voices().into_iter().map(|v| (v.id, format!("{} ({})", v.name, v.language))));
            vec![
                Field::new("voice", tr("Voice", "Giọng đọc"), Input::Choice(options), ""),
                Field::number("speed", tr("Speed", "Tốc độ"), (0.5, 3.0, 0.1), "x", 1.0),
                Field::choice("format", tr("Format", "Định dạng"), &[("mp3", "MP3"), ("m4a", "M4A"), ("wav", "WAV")], "mp3"),
            ]
        }
    }
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let _com = ComGuard::multithreaded();
    if id == "pdf-merge" {
        return merge(files, values, control);
    }
    let mut results = Vec::new();
    for file in files {
        control.check()?;
        let result = match id {
            "pdf-split" => split(file, values, control),
            "pdf-compress" => compress(file, values, control),
            "spelling" => check_spelling(file, values),
            _ => read_aloud(file, values, control),
        };
        control.check()?;
        results.push(result);
    }
    Ok(Report::collect(files, results))
}

/// PDF của một file bất kỳ gộp được; file tạm bị xoá khi giá trị trả về mất đi.
fn as_pdf(file: &Path) -> Result<(PathBuf, Option<TemporaryFile>)> {
    let extension = extension_of(file);
    if extension == "pdf" {
        return Ok((file.to_owned(), None));
    }
    let temporary = TemporaryFile(temporary_file("part.pdf"));
    match OfficeApp::for_extension(&extension) {
        Some(app) => on_apartment(|| office::export_pdf(app, file, &temporary.0))?,
        None => fc_engine::pdf::write_image(Some(file), &picture::decode(file)?, &temporary.0)?,
    }
    Ok((temporary.0.clone(), Some(temporary)))
}

fn merge(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let mut files = files.to_vec();
    if values.is("order", "name") {
        files.sort_by(|a, b| crate::system::natural_order(a, b));
    }
    let mut builder = pdf::Builder::default();
    let mut total = 0;
    for (index, file) in files.iter().enumerate() {
        control.check()?;
        // Thiếu một phần thì file gộp sẽ sai, nên dừng hẳn khi có file hỏng.
        let add = || -> Result<usize> {
            let (path, _temporary) = as_pdf(file)?;
            let document = pdf::open(&path)?;
            let pages = pdf::page_ids(&document);
            builder.add(&document, &pages, Some(output::stem(file)))?;
            Ok(pages.len())
        };
        let mut add = add;
        total += add().with_context(|| output::name(file))?;
        control.set_progress((index + 1) as f64 / files.len() as f64 * 0.95);
    }
    let name = output::clean_name(if values.text("name").trim().is_empty() { "merged" } else { values.text("name").trim().trim_end_matches(".pdf") });
    let draft = Draft::new(output::unused(output::parent(&files[0]).join(format!("{name}.pdf"))));
    builder.finish(&draft.temporary)?;
    let path = draft.keep()?;
    let note = format!("{}: {} {}, {total} {}", output::name(&path), files.len(), tr("files", "file"), tr("pages", "trang"));
    Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
}

fn split(file: &Path, values: &Values, control: &Control) -> Result<Report> {
    let (path, _temporary) = as_pdf(file)?;
    let document = pdf::open(&path)?;
    let pages = pdf::page_ids(&document);
    if values.is("mode", "one") {
        let mut chosen: Vec<usize> = pdf::parse_ranges(values.text("pages"), pages.len())?.concat();
        let mut seen = std::collections::HashSet::new();
        chosen.retain(|page| seen.insert(*page));
        let mut builder = pdf::Builder::default();
        builder.add(&document, &chosen.iter().map(|i| pages[*i]).collect::<Vec<_>>(), None)?;
        let target = beside(file, tr("_pages", "_trang"), "pdf");
        builder.finish(&target)?;
        let note = format!("{}: {}/{} {}", output::name(&target), chosen.len(), pages.len(), tr("pages", "trang"));
        return Ok(Report { files: vec![target], notes: vec![note], ..Report::default() });
    }
    let every = if values.is("mode", "every") { values.number("every").max(1.0) as usize } else { 1 };
    let groups = if values.is("mode", "ranges") {
        pdf::parse_ranges(values.text("ranges"), pages.len())?
    } else {
        (0..pages.len()).collect::<Vec<_>>().chunks(every).map(<[usize]>::to_vec).collect()
    };
    let folder = output::unused(output::parent(file).join(format!("{}_{}", output::stem(file), tr("pages", "trang"))));
    std::fs::create_dir_all(&folder)?;
    let digits = pages.len().to_string().len();
    let result = groups.iter().enumerate().try_for_each(|(index, group)| -> Result<()> {
        control.check()?;
        let mut builder = pdf::Builder::default();
        builder.add(&document, &group.iter().map(|i| pages[*i]).collect::<Vec<_>>(), None)?;
        let (first, last) = (group[0] + 1, group[group.len() - 1] + 1);
        let label = if first == last { format!("{first:0digits$}") } else { format!("{first:0digits$}-{last:0digits$}") };
        builder.finish(&output::unused(folder.join(format!("{}_{label}.pdf", output::stem(file)))))?;
        control.set_progress((index + 1) as f64 / groups.len() as f64);
        Ok(())
    });
    if result.is_err() {
        // Thư mục này do chính lệnh vừa tạo.
        let _ = std::fs::remove_dir_all(&folder);
    }
    result?;
    let note = format!("{}: {} {}", output::name(file), groups.len(), tr("files written", "file đã tách"));
    Ok(Report { files: vec![folder], notes: vec![note], ..Report::default() })
}

fn compress(file: &Path, values: &Values, control: &Control) -> Result<Report> {
    let (dpi, quality) = match values.text("level") {
        "print" => (200.0, 85),
        "small" => (90.0, 60),
        _ => (130.0, 75),
    };
    let extension = extension_of(file);
    let draft = Draft::new(beside(file, "_small", &extension));
    if extension == "pdf" {
        let mut document = pdf::open(file)?;
        pdf::compress(&mut document, dpi, quality, control)?;
        pdf::write(&mut document, &draft.temporary)?;
    } else {
        // Trang chiếu rộng 13,3 inch, trang giấy rộng 8,3 inch.
        let limit = dpi * if extension == "pptx" { 13.33 } else { 11.7 };
        compress_archive(file, &draft.temporary, limit as u32, quality, control)?;
    }
    let (before, after) = (size_of(file), size_of(&draft.temporary));
    if after as f64 > before as f64 * 0.98 {
        return Ok(Report { notes: vec![format!("{}: {} ({})", output::name(file), tr("cannot be made smaller", "không nén nhỏ hơn được nữa"), readable_size(before))], ..Report::default() });
    }
    let path = draft.keep()?;
    let note = format!("{}: {} → {} (-{:.0}%)", output::name(&path), readable_size(before), readable_size(after), 100.0 - after as f64 / before as f64 * 100.0);
    Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
}

const LARGEST_PICTURE: u64 = 512 << 20;

/// Nén lại ảnh trong DOCX, PPTX. Tên và loại ảnh giữ nguyên nên tài liệu không phải sửa gì khác.
fn compress_archive(input: &Path, target: &Path, limit: u32, quality: u8, control: &Control) -> Result<()> {
    let mut source = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(input)?))?;
    let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(target)?));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(9));
    let count = source.len();
    for index in 0..count {
        control.check()?;
        let mut entry = source.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name()?.into_owned();
        if !name.contains("/media/") {
            writer.start_file(name, options)?;
            std::io::copy(&mut entry, &mut writer)?;
            continue;
        }
        let mut bytes = Vec::new();
        // Ảnh lớn hơn thế này là file được làm ra để chiếm hết bộ nhớ.
        if (&mut entry).take(LARGEST_PICTURE + 1).read_to_end(&mut bytes)? as u64 > LARGEST_PICTURE {
            bail!(tr("The file is damaged.", "File bị hỏng."));
        }
        if bytes.len() > 20_000 {
            if let Some(smaller) = shrink_picture(&bytes, limit, quality) {
                bytes = smaller;
            }
        }
        writer.start_file(name, options)?;
        writer.write_all(&bytes)?;
        control.set_progress((index + 1) as f64 / count as f64);
    }
    writer.finish()?.flush()?;
    Ok(())
}

fn shrink_picture(bytes: &[u8], limit: u32, quality: u8) -> Option<Vec<u8>> {
    let format = image::guess_format(bytes).ok().filter(|f| matches!(f, ImageFormat::Jpeg | ImageFormat::Png))?;
    // Ảnh có thẻ hướng xoay phải giữ thẻ ấy, nên để yên.
    let picture = image::load_from_memory_with_format(bytes, format).ok()?;
    if format == ImageFormat::Jpeg && bytes.windows(6).take(64 * 1024).any(|w| w == b"Exif\0\0") && crate::metadata::strip(bytes).ok()?.bytes.windows(6).take(256).any(|w| w == b"Exif\0\0") {
        return None;
    }
    let (width, height) = picture.dimensions();
    let long = width.max(height);
    let picture = if long > limit {
        let scale = limit as f64 / long as f64;
        let small = effects::resize(&picture.to_rgba8(), ((width as f64 * scale) as u32).max(1), ((height as f64 * scale) as u32).max(1));
        if picture.color().has_alpha() { small.into() } else { DynamicImage::from(DynamicImage::from(small).into_rgb8()) }
    } else if format == ImageFormat::Png {
        return None;
    } else {
        picture
    };
    let mut output = Cursor::new(Vec::new());
    if format == ImageFormat::Jpeg {
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut output, quality).encode_image(&picture.to_rgb8()).ok()?;
    } else {
        picture.write_to(&mut output, ImageFormat::Png).ok()?;
    }
    let output = output.into_inner();
    (output.len() < bytes.len() * 9 / 10).then_some(output)
}

fn check_spelling(file: &Path, values: &Values) -> Result<Report> {
    let mistakes = spelling::check(&text::read(file)?)?;
    let name = output::name(file);
    if mistakes.is_empty() {
        return Ok(Report { notes: vec![format!("{name}: {}", tr("no mistake was found", "không thấy lỗi nào"))], ..Report::default() });
    }
    let mut list = format!("== {name}: {} {} ==\n", mistakes.len(), tr("suspicious spellings", "chỗ nghi sai"));
    for mistake in &mistakes {
        let times = if mistake.count > 1 { format!(" (x{})", mistake.count) } else { String::new() };
        let suggestion = if mistake.suggestion.is_empty() { "?" } else { &mistake.suggestion };
        list.push_str(&format!("{} {}: \"{}\" → {suggestion}{times}\n      {}\n", tr("Line", "Dòng"), mistake.line, mistake.word, mistake.context));
    }
    let mut report = Report::text(list.trim_end());
    if values.on("save") {
        let draft = Draft::new(beside(file, tr("_spelling", "_chính tả"), "txt"));
        std::fs::write(&draft.temporary, format!("\u{feff}{}", list.replace('\n', "\r\n")))?;
        report.files.push(draft.keep()?);
    }
    Ok(report)
}

fn read_aloud(file: &Path, values: &Values, control: &Control) -> Result<Report> {
    let mut content = text::read(file)?;
    if extension_of(file) == "srt" {
        // Chỉ đọc lời, bỏ số thứ tự và mốc giờ.
        content = content.lines().filter(|l| !l.contains("-->") && l.trim().parse::<u32>().is_err()).collect::<Vec<_>>().join("\n");
    }
    let voice = match values.text("voice") {
        "" => speech::voice_for(&content)?.id,
        chosen => chosen.to_owned(),
    };
    let format = values.text("format");
    let wav = TemporaryFile(temporary_file("speech.wav"));
    speech::speak(&content, &voice, values.number("speed"), &wav.0, control)?;
    let draft = Draft::new(beside(file, "", format));
    let mut command = ffmpeg::command(&ffmpeg::ffmpeg()?);
    command.args(["-loglevel", "error", "-i"]).arg(&wav.0).args(match format {
        "mp3" => &["-c:a", "libmp3lame", "-q:a", "3"][..],
        "m4a" => &["-c:a", "aac", "-b:a", "128k"],
        _ => &["-c:a", "copy"],
    });
    ffmpeg::run(command.arg(&draft.temporary), 1.0, (0.9, 1.0), control)?;
    if size_of(&draft.temporary) < 200 {
        bail!(tr("Windows returned no sound.", "Windows không trả về âm thanh."));
    }
    let path = draft.keep()?;
    let note = format!("{}: {}", output::name(&path), crate::media::clock(fc_cut::media::duration_of(&path)?));
    Ok(Report { files: vec![path], notes: vec![note], ..Report::default() })
}
