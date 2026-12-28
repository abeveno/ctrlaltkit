//! Công cụ cho file bất kỳ: gửi đi, khoá, so sánh, mã QR.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use fc_capture::{output as capture_output, tr};
use fc_engine::platform;
use fc_model::paths::extension_of;
use image::{Rgba, RgbaImage};
use qrcode::{Color, EcLevel, QrCode};
use similar::{ChangeTag, TextDiff};
use windows::Win32::Storage::FileSystem::{GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR, w};

use crate::output::{self, Draft, beside, readable_size, size_of};
use crate::{Control, Field, Input, Report, Values, pdf, table, text};

pub fn fields(id: &str, files: &[PathBuf]) -> Vec<Field> {
    match id {
        "drive-link" => {
            let drives = drives();
            let first = drives.first().map(|d| d.display().to_string()).unwrap_or_default();
            let options = drives.iter().map(|d| (d.display().to_string(), d.display().to_string())).chain(first.is_empty().then(|| (String::new(), tr("Google Drive was not found", "Không thấy Google Drive").to_owned())));
            vec![
                Field::new("drive", "Google Drive", Input::Choice(options.collect()), first),
                Field::new("folder", tr("Folder in Drive", "Thư mục trong Drive"), Input::Text("Ctrl-Alt-Kit"), "Ctrl-Alt-Kit"),
            ]
        }
        "lock" => {
            let mut fields = Vec::new();
            if files.len() == 1 && files.iter().all(|f| extension_of(f) == "pdf") {
                fields.push(Field::choice("format", tr("Result", "Kết quả"), &[("pdf", tr("PDF that asks for the password", "PDF hỏi mật khẩu khi mở")), ("zip", "ZIP (AES-256)")], "pdf"));
            }
            fields.push(Field::new("password", tr("Password", "Mật khẩu"), Input::Password, ""));
            fields.push(Field::new("again", tr("Type it again", "Nhập lại"), Input::Password, ""));
            fields
        }
        "qr" => vec![
            Field::new("text", tr("Link or text", "Đường link hoặc chữ"), Input::Lines, files.first().and_then(|f| qr_text(f)).unwrap_or_default()).transient(),
            Field::number("size", tr("Size", "Cỡ"), (100.0, 5000.0, 50.0), "px", 1000.0),
            Field::choice("format", tr("Format", "Định dạng"), &[("png", "PNG"), ("svg", "SVG")], "png"),
        ],
        _ => Vec::new(),
    }
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    match id {
        "drive-link" => drive_link(files, values, control),
        "send-zalo" => send_zalo(files),
        "send-telegram" => send_telegram(files),
        "lock" => lock(files, values, control),
        "compare" => compare(files),
        _ => qr(files, values),
    }
}

/// Thư mục chứa các ổ dùng chung, theo ngôn ngữ của ứng dụng Drive.
const SHARED_DRIVES: &[&str] = &[
    "Shared drives", "Bộ nhớ dùng chung", "Ổ đĩa dùng chung", "共用雲端硬碟", "共享云端硬盘", "Drive bersama", "Drives compartilhados", "Drives partilhados",
    "공유 드라이브", "共有ドライブ",
];

/// Các ổ của Google Drive trên máy: "My Drive" và từng ổ dùng chung.
fn drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    let mut found = Vec::new();
    for letter in (0..26u8).filter(|i| mask & (1 << i) != 0).map(|i| (b'A' + i) as char) {
        let mut label = [0u16; 64];
        let root = format!("{letter}:\\");
        let read = unsafe { GetVolumeInformationW(&HSTRING::from(&root), Some(&mut label), None, None, None, None) };
        let label = String::from_utf16_lossy(&label[..label.iter().position(|c| *c == 0).unwrap_or(0)]);
        if read.is_err() || !label.contains("Google Drive") {
            continue;
        }
        // Tên các thư mục gốc đổi theo ngôn ngữ, nhưng ổ của tôi luôn có mã riêng còn thư mục chứa các ổ chung thì không.
        for folder in std::fs::read_dir(&root).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()) {
            if drive_id(&folder).is_some() {
                found.push(folder);
            } else if SHARED_DRIVES.contains(&output::name(&folder).as_str()) {
                found.extend(std::fs::read_dir(&folder).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
    }
    found.sort_by_key(|p| (output::name(p) != "My Drive", p.clone()));
    found
}

/// Mã của file trên Drive; ứng dụng Drive ghi nó vào luồng phụ của file.
fn drive_id(path: &Path) -> Option<String> {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":user.drive.id");
    let id = std::fs::read_to_string(stream).ok()?.trim_matches(['\0', ' ', '\n']).to_owned();
    (!id.is_empty()).then_some(id)
}

fn copy_tree(source: &Path, target: &Path, control: &Control) -> Result<()> {
    control.check()?;
    if !source.is_dir() {
        std::fs::copy(source, target).with_context(|| format!("{} {}", tr("Cannot copy", "Không chép được"), source.display()))?;
        return Ok(());
    }
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)?.flatten() {
        if !entry.file_type()?.is_symlink() {
            copy_tree(&entry.path(), &target.join(entry.file_name()), control)?;
        }
    }
    Ok(())
}

fn drive_link(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let root = values.path("drive").context(tr(
        "Google Drive for desktop was not found. Install it and sign in, then try again.",
        "Không thấy Google Drive trên máy. Hãy cài Google Drive cho máy tính và đăng nhập, rồi thử lại.",
    ))?;
    let place: PathBuf = values.text("folder").split(['\\', '/']).map(str::trim).filter(|p| !p.is_empty()).map(output::clean_name).collect();
    let folder = root.join(place);
    let mut report = Report::default();
    let mut links = Vec::new();
    for (index, file) in files.iter().enumerate() {
        // File đã nằm trên Drive thì chỉ cần lấy link.
        let target = if drive_id(file).is_some() {
            file.clone()
        } else {
            std::fs::create_dir_all(&folder).with_context(|| format!("{} {}", tr("Cannot create", "Không tạo được"), folder.display()))?;
            let target = output::unused(folder.join(output::name(file)));
            copy_tree(file, &target, control)?;
            target
        };
        // Mã tạm bắt đầu bằng "local" cho tới khi Drive tải file lên xong.
        let started = Instant::now();
        let id = loop {
            control.check()?;
            match drive_id(&target) {
                Some(id) if !id.starts_with("local") => break Some(id),
                _ if started.elapsed() > Duration::from_secs(1800) => break None,
                _ => std::thread::sleep(Duration::from_millis(500)),
            }
        };
        match id {
            Some(id) if target.is_dir() => links.push(format!("https://drive.google.com/drive/folders/{id}")),
            Some(id) => links.push(format!("https://drive.google.com/file/d/{id}/view")),
            None => report.errors.push(format!("{}: {}", output::name(file), tr("Drive has not finished uploading it yet", "Drive chưa tải lên xong"))),
        }
        report.files.push(target);
        control.set_progress((index + 1) as f64 / files.len() as f64);
    }
    if !links.is_empty() {
        report.text = links.join("\n");
        capture_output::copy_text(&links.join("\r\n"))?;
        report.notes.push(tr("The link was copied.", "Đã chép link.").into());
        report.notes.push(tr(
            "Others can open it only if you share the file or its folder in Google Drive. Sharing the folder once is enough for everything put there later.",
            "Người khác chỉ mở được khi bạn chia sẻ file hoặc thư mục chứa nó trên Google Drive. Chia sẻ thư mục một lần là đủ cho mọi file đưa vào sau này.",
        ).into());
    }
    Ok(report)
}

fn open(target: &str, arguments: &str) -> bool {
    let result = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), &HSTRING::from(arguments), PCWSTR::null(), SW_SHOWNORMAL) };
    // Theo tài liệu Windows, giá trị trên 32 là mở được.
    result.0 as usize > 32
}

/// Chương trình đăng ký với một giao thức như `zalo:` hay `tg:`.
fn protocol_program(protocol: &str) -> Option<PathBuf> {
    use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, RRF_RT_REG_SZ, RegGetValueW};
    let mut buffer = [0u16; 1024];
    let mut size = size_of_val(&buffer) as u32;
    let key = HSTRING::from(format!("{protocol}\\shell\\open\\command"));
    unsafe { RegGetValueW(HKEY_CLASSES_ROOT, &key, None, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size)).ok().ok()? };
    let command = String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]);
    let program = if let Some(rest) = command.strip_prefix('"') { rest.split('"').next()? } else { command.split(" -").next()?.trim() };
    Some(PathBuf::from(program)).filter(|p| p.is_file())
}

fn local_program(variable: &str, path: &str) -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os(variable)?).join(path)).filter(|p| p.is_file())
}

fn send_zalo(files: &[PathBuf]) -> Result<Report> {
    let program = protocol_program("zalo")
        .or_else(|| local_program("LOCALAPPDATA", "Programs\\Zalo\\Zalo.exe"))
        .context(tr("Zalo for Windows is not installed.", "Máy chưa cài Zalo cho Windows."))?;
    platform::copy_files_to_clipboard(files)?;
    if !open(&program.to_string_lossy(), "") {
        bail!(tr("Zalo could not be opened.", "Không mở được Zalo."));
    }
    // Zalo không có lệnh gửi file từ ngoài, nên người dùng tự chọn người nhận và dán.
    Ok(Report {
        notes: vec![format!("{} {}", files.len(), tr("files copied. In Zalo, open the conversation, press Ctrl+V, then send.", "file đã được chép. Trong Zalo, mở cuộc trò chuyện, bấm Ctrl+V rồi gửi."))],
        ..Report::default()
    })
}

fn send_telegram(files: &[PathBuf]) -> Result<Report> {
    let program = protocol_program("tg")
        .or_else(|| local_program("APPDATA", "Telegram Desktop\\Telegram.exe"))
        .context(tr("Telegram Desktop is not installed.", "Máy chưa cài Telegram Desktop."))?;
    platform::copy_files_to_clipboard(files)?;
    let (arguments, note) = if let [file] = files {
        (format!("-sendpath \"{}\"", file.display()), tr("Choose who to send it to in Telegram.", "Hãy chọn người nhận trong Telegram."))
    } else {
        (String::new(), tr("The files were copied. In Telegram, open the chat, press Ctrl+V, then send.", "Đã chép các file. Trong Telegram, mở cuộc trò chuyện, bấm Ctrl+V rồi gửi."))
    };
    if !open(&program.to_string_lossy(), &arguments) {
        bail!(tr("Telegram could not be opened.", "Không mở được Telegram."));
    }
    Ok(Report { notes: vec![note.into()], ..Report::default() })
}

fn lock(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let password = values.text("password");
    if password.is_empty() {
        bail!(tr("Type a password.", "Hãy nhập mật khẩu."));
    }
    if password != values.text("again") {
        bail!(tr("The two passwords are different.", "Hai lần nhập mật khẩu không giống nhau."));
    }
    let first = &files[0];
    let kept = tr("The original is still there without a password; delete it yourself if needed.", "File gốc không có mật khẩu vẫn còn đó; hãy tự xoá nếu cần.");
    let lost = tr("Nobody can recover the file if the password is lost.", "Mất mật khẩu thì không ai mở lại được file.");
    if values.is("format", "pdf") && files.len() == 1 {
        let mut document = pdf::open(first)?;
        if document.trailer.get(b"ID").is_err() {
            // Chuẩn PDF bắt buộc có mã file khi mã hoá.
            let id = blake3::hash(format!("{}{:?}", first.display(), std::time::SystemTime::now()).as_bytes());
            let id = lopdf::Object::string_literal(id.as_bytes()[..16].to_vec());
            document.trailer.set("ID", vec![id.clone(), id]);
        }
        pdf::encrypt(&mut document, password)?;
        let draft = Draft::new(beside(first, tr("_locked", "_khoá"), "pdf"));
        document.save(&draft.temporary)?;
        return Ok(Report { files: vec![draft.keep()?], notes: vec![lost.into(), kept.into()], ..Report::default() });
    }
    let name = if files.len() == 1 { if first.is_dir() { output::name(first) } else { output::stem(first) } } else { output::name(&output::parent(first)) };
    let name = output::clean_name(if name.is_empty() { "locked" } else { &name });
    let draft = Draft::new(output::unused(output::parent(first).join(format!("{name}{}.zip", tr("_locked", "_khoá")))));
    let list = crate::archive::members(files, control)?;
    let total = list.iter().filter(|(.., folder)| !folder).map(|(path, ..)| size_of(path)).sum::<u64>().max(1);
    let mut done = 0u64;
    let mut writer = zip::ZipWriter::new(std::io::BufWriter::new(std::fs::File::create(&draft.temporary)?));
    let mut buffer = vec![0; 1 << 20];
    for (path, inside, folder) in list {
        let options = zip::write::SimpleFileOptions::default()
            .last_modified_time(crate::archive::zip_time(&path))
            .compression_method(zip::CompressionMethod::Deflated)
            .large_file(size_of(&path) >= u32::MAX as u64 / 2)
            .with_aes_encryption(zip::AesMode::Aes256, password);
        if folder {
            writer.add_directory(inside, zip::write::SimpleFileOptions::default().last_modified_time(crate::archive::zip_time(&path)))?;
            continue;
        }
        writer.start_file(inside, options)?;
        let mut source = std::fs::File::open(&path).with_context(|| format!("{} {}", tr("Cannot read", "Không đọc được"), path.display()))?;
        loop {
            control.check()?;
            let count = source.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            writer.write_all(&buffer[..count])?;
            done += count as u64;
            control.set_progress(done as f64 / total as f64);
        }
    }
    writer.finish()?.flush()?;
    let opener = tr("Open it with 7-Zip or WinRAR: Windows Explorer cannot open AES archives. File names stay visible.", "Mở bằng 7-Zip hoặc WinRAR: Explorer của Windows không mở được ZIP mã hoá AES. Tên file bên trong vẫn nhìn thấy.");
    Ok(Report { files: vec![draft.keep()?], notes: vec![opener.into(), lost.into(), kept.into()], ..Report::default() })
}

fn same_content(a: &Path, b: &Path) -> Result<bool> {
    if size_of(a) != size_of(b) {
        return Ok(false);
    }
    let hash = |path: &Path| -> Result<blake3::Hash> {
        let mut hasher = blake3::Hasher::new();
        hasher.update_reader(std::fs::File::open(path)?)?;
        Ok(hasher.finalize())
    };
    Ok(hash(a)? == hash(b)?)
}

/// Chữ để so sánh, hoặc `None` nếu file không phải văn bản.
fn comparable(path: &Path) -> Result<Option<String>> {
    match extension_of(path).as_str() {
        "xlsx" | "xlsm" | "xlsb" | "xls" | "ods" | "csv" | "tsv" => {
            let mut content = String::new();
            for sheet in table::read(path)? {
                content += &format!("[{}]\n", sheet.name);
                for row in sheet.rows {
                    let cells: Vec<String> = row.iter().map(|c| c.text().replace('\n', " ")).collect();
                    content += cells.join(" | ").trim_end_matches([' ', '|']);
                    content.push('\n');
                }
            }
            Ok(Some(content))
        }
        "pdf" | "docx" | "doc" | "odt" | "rtf" | "pptx" | "ppt" | "odp" | "azw" | "azw3" | "epub" | "fb2" | "fbz" | "mobi" | "prc" => text::read(path).map(Some),
        _ => {
            if size_of(path) > 50 << 20 {
                return Ok(None);
            }
            let bytes = std::fs::read(path)?;
            let utf16 = bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]);
            Ok((utf16 || !bytes.contains(&0)).then(|| text::decode(&bytes).replace("\r\n", "\n")))
        }
    }
}

fn is_picture(path: &Path) -> bool {
    matches!(extension_of(path).as_str(), "jpg" | "jpeg" | "png" | "webp" | "bmp" | "tif" | "tiff" | "heic" | "avif" | "gif")
}

fn compare(files: &[PathBuf]) -> Result<Report> {
    let _com = platform::ComGuard::multithreaded();
    let [a, b] = files else { bail!(tr("Choose two files.", "Hãy chọn hai file.")) };
    if same_content(a, b)? {
        return Ok(Report { notes: vec![tr("The two files are identical, byte for byte.", "Hai file giống hệt nhau từng byte.").into()], ..Report::default() });
    }
    let sizes = format!("{}: {}\n{}: {}", output::name(a), readable_size(size_of(a)), output::name(b), readable_size(size_of(b)));
    if is_picture(a) && is_picture(b) {
        return compare_pictures(a, b, sizes);
    }
    let (Some(left), Some(right)) = (comparable(a)?, comparable(b)?) else {
        return Ok(Report { notes: vec![tr("The files are different. Their contents are not text, so the differences cannot be listed.", "Hai file khác nhau. Nội dung không phải văn bản nên không liệt kê được chỗ khác.").into(), sizes], ..Report::default() });
    };
    if left == right {
        return Ok(Report { notes: vec![tr("The text is the same; only the formatting or hidden data differs.", "Phần chữ giống nhau, chỉ khác định dạng hoặc dữ liệu ẩn.").into(), sizes], ..Report::default() });
    }
    let (page, added, removed) = difference_page(&output::name(a), &output::name(b), &left, &right);
    let draft = Draft::new(beside(a, tr("_compare", "_so sánh"), "html"));
    std::fs::write(&draft.temporary, page)?;
    let note = format!("{added} {}, {removed} {}", tr("lines added", "dòng thêm"), tr("lines removed", "dòng bớt"));
    Ok(Report { files: vec![draft.keep()?], notes: vec![note, sizes], ..Report::default() })
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn difference_page(left_name: &str, right_name: &str, left: &str, right: &str) -> (String, usize, usize) {
    let difference = TextDiff::configure().timeout(Duration::from_secs(10)).diff_lines(left, right);
    let (mut added, mut removed) = (0, 0);
    let mut rows = String::new();
    for (index, group) in difference.grouped_ops(3).iter().enumerate() {
        if index > 0 {
            rows += "<tr class=gap><td colspan=4>⋯</td></tr>";
        }
        for change in group.iter().flat_map(|op| difference.iter_inline_changes(op)) {
            let (class, sign) = match change.tag() {
                ChangeTag::Insert => ("add", "+"),
                ChangeTag::Delete => ("del", "−"),
                ChangeTag::Equal => ("", " "),
            };
            added += usize::from(class == "add");
            removed += usize::from(class == "del");
            let content: String = change.iter_strings_lossy().map(|(strong, text)| {
                let text = escape(text.trim_end_matches('\n'));
                if strong && !text.is_empty() { format!("<b>{text}</b>") } else { text }
            }).collect();
            let number = |i: Option<usize>| i.map(|i| (i + 1).to_string()).unwrap_or_default();
            rows += &format!("<tr class={class:?}><td>{}</td><td>{}</td><td>{sign}</td><td>{content}</td></tr>\n", number(change.old_index()), number(change.new_index()));
        }
    }
    let page = format!(
        "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><title>{0} ↔ {1}</title><style>\
        :root{{color-scheme:light dark}}body{{font:14px/1.5 'Segoe UI',sans-serif;margin:24px}}table{{border-collapse:collapse;width:100%;font:13px/1.6 Consolas,monospace}}\
        td{{padding:0 8px;vertical-align:top;white-space:pre-wrap;overflow-wrap:anywhere}}td:nth-child(-n+3){{color:#808080;text-align:right;width:1%;white-space:nowrap;user-select:none}}\
        .add{{background:light-dark(#e6f6ea,#12351d)}}.add b{{background:light-dark(#a6e3b5,#1f6b38);font-weight:inherit}}.del{{background:light-dark(#fdecec,#421a1a)}}.del b{{background:light-dark(#f6b8b8,#8a3030);font-weight:inherit}}\
        .gap td{{text-align:center!important;color:#808080;padding:6px}}</style><h2>{0} → {1}</h2><p>+{added} −{removed}</p><table>{rows}</table>",
        escape(left_name),
        escape(right_name)
    );
    (page, added, removed)
}

fn compare_pictures(a: &Path, b: &Path, sizes: String) -> Result<Report> {
    let (left, right) = (capture_output::open(a)?, capture_output::open(b)?);
    let sizes = format!("{sizes}\n{}x{} / {}x{}", left.width(), left.height(), right.width(), right.height());
    if left.dimensions() != right.dimensions() {
        return Ok(Report { notes: vec![tr("The pictures have different dimensions.", "Hai ảnh khác kích thước.").into(), sizes], ..Report::default() });
    }
    let mut changed = 0u64;
    let marked = RgbaImage::from_fn(left.width(), left.height(), |x, y| {
        let (p, q) = (left.get_pixel(x, y), right.get_pixel(x, y));
        // Bỏ qua chênh lệch nhỏ do nén JPEG.
        if p.0.iter().zip(q.0).any(|(p, q)| p.abs_diff(q) > 12) {
            changed += 1;
            return Rgba([230, 0, 60, 255]);
        }
        let gray = 160 + ((q[0] as u32 * 3 + q[1] as u32 * 6 + q[2] as u32) / 10 * 95 / 255) as u8;
        Rgba([gray, gray, gray, 255])
    });
    let share = changed as f64 / (left.width() as f64 * left.height() as f64) * 100.0;
    if changed == 0 {
        return Ok(Report { notes: vec![tr("The pictures look the same.", "Hai ảnh nhìn giống nhau.").into(), sizes], ..Report::default() });
    }
    let draft = Draft::new(beside(a, tr("_compare", "_so sánh"), "png"));
    capture_output::save(&marked, &draft.temporary, 100)?;
    let note = format!("{} {share:.2}% ({})", tr("Different area:", "Phần khác nhau:"), tr("marked in red", "tô đỏ trong ảnh"));
    Ok(Report { files: vec![draft.keep()?], notes: vec![note, sizes], ..Report::default() })
}

/// Nội dung gợi ý cho mã QR: link trong file .url hoặc chữ của file nhỏ.
fn qr_text(file: &Path) -> Option<String> {
    if size_of(file) > 2000 || !matches!(extension_of(file).as_str(), "txt" | "url" | "md" | "vcf") {
        return None;
    }
    let content = text::decode(&std::fs::read(file).ok()?);
    if extension_of(file) == "url" {
        return content.lines().find_map(|l| l.strip_prefix("URL=")).map(|l| l.trim().to_owned());
    }
    Some(content.trim().to_owned())
}

pub fn qr_picture(text: &str, size: u32) -> Result<RgbaImage> {
    let code = qr_code(text)?;
    let modules = code.width() as u32 + 8;
    // Mỗi ô là số điểm ảnh nguyên để cạnh luôn sắc.
    let scale = (size / modules).max(1);
    let side = modules * scale;
    let colors = code.to_colors();
    Ok(RgbaImage::from_fn(side, side, |x, y| {
        let (x, y) = ((x / scale).wrapping_sub(4) as usize, (y / scale).wrapping_sub(4) as usize);
        let dark = x < code.width() && y < code.width() && colors[y * code.width() + x] == Color::Dark;
        if dark { Rgba([0, 0, 0, 255]) } else { Rgba([255; 4]) }
    }))
}

fn qr_code(text: &str) -> Result<QrCode> {
    if text.trim().is_empty() {
        bail!(tr("Enter the link or text.", "Hãy nhập đường link hoặc chữ."));
    }
    QrCode::with_error_correction_level(text, EcLevel::M)
        .or_else(|_| QrCode::with_error_correction_level(text, EcLevel::L))
        .map_err(|_| anyhow::anyhow!(tr("The text is too long for a QR code.", "Chữ quá dài cho một mã QR.")))
}

fn qr(files: &[PathBuf], values: &Values) -> Result<Report> {
    let content = values.text("text").trim();
    let draft = Draft::new(beside(&files[0], "_QR", values.text("format")));
    if values.is("format", "svg") {
        let code = qr_code(content)?;
        let side = code.width() + 8;
        let colors = code.to_colors();
        let path: String = (0..colors.len()).filter(|i| colors[*i] == Color::Dark).map(|i| format!("M{},{}h1v1h-1z", i % code.width() + 4, i / code.width() + 4)).collect();
        let size = values.number("size");
        std::fs::write(&draft.temporary, format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}" width="{size}" height="{size}" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#fff"/><path d="{path}"/></svg>"##))?;
    } else {
        capture_output::save(&qr_picture(content, values.number("size") as u32)?, &draft.temporary, 100)?;
    }
    Ok(Report { files: vec![draft.keep()?], ..Report::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(id: &str, files: &[PathBuf], pairs: &[(&str, &str)]) -> Result<Report> {
        let fields = fields(id, files);
        let mut values = Values::defaults(&fields);
        pairs.iter().for_each(|(k, v)| values.set(&fields, k, v).unwrap());
        run(id, files, &values, &Control::default())
    }

    #[test]
    fn archives_need_the_password() {
        let folder = tempfile::tempdir().unwrap();
        let inside = folder.path().join("hồ sơ");
        std::fs::create_dir_all(inside.join("trống")).unwrap();
        std::fs::write(inside.join("lương.txt"), "bí mật ".repeat(100)).unwrap();
        assert!(run_with("lock", &[inside.clone()], &[("password", "a"), ("again", "b")]).is_err());
        let report = run_with("lock", &[inside], &[("password", "mật khẩu"), ("again", "mật khẩu")]).unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&report.files[0]).unwrap()).unwrap();
        assert!(archive.by_name("hồ sơ/lương.txt").is_err());
        assert!(archive.by_name_decrypt("hồ sơ/lương.txt", b"sai").is_err());
        assert!(archive.by_name("hồ sơ/trống/").unwrap().is_dir());
        assert!(archive.by_name_decrypt("hồ sơ/lương.txt", "mật khẩu".as_bytes()).unwrap().last_modified().unwrap().year() > 2020);
        let mut text = String::new();
        archive.by_name_decrypt("hồ sơ/lương.txt", "mật khẩu".as_bytes()).unwrap().read_to_string(&mut text).unwrap();
        assert!(text.starts_with("bí mật"));
    }

    #[test]
    fn comparisons() {
        let folder = tempfile::tempdir().unwrap();
        let path = |name: &str| folder.path().join(name);
        std::fs::write(path("a.txt"), "một\nhai <b>\nba\n").unwrap();
        std::fs::write(path("b.txt"), "một\nhai <i>\nba\nbốn\n").unwrap();
        std::fs::write(path("c.txt"), "một\nhai <b>\nba\n").unwrap();
        assert!(run_with("compare", &[path("a.txt"), path("c.txt")], &[]).unwrap().files.is_empty());
        let report = run_with("compare", &[path("a.txt"), path("b.txt")], &[]).unwrap();
        assert!(report.notes[0].starts_with('2') && report.notes[0].contains('1'), "{:?}", report.notes);
        let page = std::fs::read_to_string(&report.files[0]).unwrap();
        assert!(page.contains("&lt;") && !page.contains("<i>"));
        std::fs::write(path("d.bin"), [0, 1, 2]).unwrap();
        assert!(run_with("compare", &[path("a.txt"), path("d.bin")], &[]).unwrap().files.is_empty());
    }

    #[test]
    fn codes() {
        let picture = qr_picture("https://example.com/xin chào", 500).unwrap();
        assert!(picture.width() <= 500 && picture.width() > 400);
        assert_eq!(picture.get_pixel(0, 0).0, [255; 4]);
        assert!(qr_picture(&"x".repeat(4000), 500).is_err() && qr_picture(" ", 500).is_err());
        let folder = tempfile::tempdir().unwrap();
        let link = folder.path().join("a.url");
        std::fs::write(&link, "[InternetShortcut]\r\nURL=https://example.com/\r\n").unwrap();
        assert_eq!(fields("qr", &[link])[0].default, "https://example.com/");
    }
}
