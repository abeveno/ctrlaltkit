//! Công cụ thư mục.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Result, bail};
use fc_capture::tr;
use fc_engine::platform;
use fc_model::paths::extension_of;
use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

use crate::output::{self, Draft, clean_name, readable_size};
use crate::{Control, Field, Input, Report, Values, metadata};

pub fn fields(id: &str) -> Vec<Field> {
    match id {
        "duplicates" => vec![
            Field::number("smallest", tr("Skip files smaller than", "Bỏ qua file nhỏ hơn"), (0.0, 1_000_000.0, 10.0), "KB", 10.0),
            Field::choice(
                "action",
                tr("What to do", "Làm gì"),
                &[
                    ("list", tr("Only list them", "Chỉ liệt kê")),
                    ("recycle", tr("Keep one, move the others to the Recycle Bin", "Giữ một bản, chuyển các bản khác vào Thùng rác")),
                ],
                "list",
            )
            .transient(),
            Field::choice("keep", tr("Keep", "Giữ lại"), &[("oldest", tr("The oldest", "Bản cũ nhất")), ("newest", tr("The newest", "Bản mới nhất")), ("shortest", tr("The shortest path", "Đường dẫn ngắn nhất"))], "oldest")
                .when("action", &["recycle"]),
        ],
        "disk-usage" => vec![Field::number("count", tr("Lines in each list", "Số dòng mỗi danh sách"), (5.0, 500.0, 5.0), "", 25.0)],
        "organize" => vec![
            Field::choice(
                "by",
                tr("Sort by", "Xếp theo"),
                &[
                    ("month", tr("Month (2026\\2026-03)", "Tháng (2026\\2026-03)")),
                    ("day", tr("Day (2026-03-07)", "Ngày (2026-03-07)")),
                    ("year", tr("Year", "Năm")),
                    ("kind", tr("Kind (Pictures, Videos...)", "Loại (Ảnh, Video...)")),
                    ("extension", tr("Extension (jpg, pdf...)", "Đuôi file (jpg, pdf...)")),
                ],
                "month",
            ),
            Field::choice(
                "action",
                tr("What to do", "Làm gì"),
                &[("preview", tr("Only show what would happen", "Chỉ xem trước")), ("move", tr("Move the files", "Di chuyển file")), ("copy", tr("Copy the files", "Chép file"))],
                "preview",
            )
            .transient(),
        ],
        "project-tree" => vec![
            Field::new("name", tr("Project name", "Tên dự án"), Input::Text(""), tr("New project", "Dự án mới")).transient(),
            Field::choice(
                "template",
                tr("Template", "Mẫu"),
                &[
                    ("video", tr("Video", "Dựng video")),
                    ("design", tr("Design", "Thiết kế")),
                    ("campaign", tr("Marketing campaign", "Chiến dịch marketing")),
                    ("document", tr("Documents", "Hồ sơ, tài liệu")),
                    ("code", tr("Software", "Phần mềm")),
                    ("custom", tr("My own", "Tự nhập")),
                ],
                "video",
            ),
            Field::new("folders", tr("Folders, one per line; use \\ for subfolders", "Thư mục, mỗi dòng một cái; dùng \\ cho thư mục con"), Input::Lines, "01 Input\n01 Input\\Photos\n02 Working\n03 Output").when("template", &["custom"]),
        ],
        _ => vec![
            Field::choice("format", tr("Format", "Định dạng"), &[("xlsx", "Excel (.xlsx)"), ("csv", "CSV"), ("txt", tr("Text, as a tree", "Văn bản, dạng cây"))], "xlsx"),
            Field::switch("deep", tr("Include subfolders", "Gồm cả thư mục con"), true),
        ],
    }
}

pub fn run(id: &str, folders: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    if id == "duplicates" {
        return duplicates(folders, values, control);
    }
    let mut results = Vec::new();
    for folder in folders {
        control.check()?;
        results.push(match id {
            "disk-usage" => usage(folder, values, control),
            "organize" => organize(folder, values, control),
            "project-tree" => project(folder, values),
            _ => list(folder, values, control),
        });
    }
    control.check()?;
    Ok(Report::collect(folders, results))
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub size: u64,
    pub modified: SystemTime,
    pub created: SystemTime,
    /// Nội dung chưa nằm trên máy (OneDrive, Google Drive); đọc nó sẽ kéo file về.
    pub online: bool,
}

/// Mọi file trong thư mục, không đi theo liên kết. Trả kèm số thư mục không đọc được.
pub fn walk(folder: &Path, deep: bool, control: &Control) -> Result<(Vec<Entry>, usize)> {
    const ONLINE: u32 = 0x0040_0000 | 0x0004_0000 | 0x1000;
    let mut waiting = vec![folder.to_owned()];
    let (mut found, mut unreadable) = (Vec::new(), 0);
    while let Some(folder) = waiting.pop() {
        control.check()?;
        let Ok(entries) = fs::read_dir(&folder) else {
            unreadable += 1;
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                unreadable += 1;
                continue;
            };
            if metadata.file_type().is_symlink() {
                continue;
            }
            if metadata.is_dir() {
                if deep {
                    waiting.push(entry.path());
                }
                continue;
            }
            found.push(Entry {
                path: entry.path(),
                size: metadata.len(),
                modified: metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                created: metadata.created().unwrap_or(SystemTime::UNIX_EPOCH),
                online: metadata.file_attributes() & ONLINE != 0,
            });
        }
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((found, unreadable))
}

fn unreadable_note(count: usize) -> Vec<String> {
    if count == 0 { Vec::new() } else { vec![format!("{count} {}", tr("folders or files could not be read (no permission).", "thư mục hoặc file không đọc được (thiếu quyền)."))] }
}

fn hash(path: &Path, limit: Option<u64>, control: &Control) -> Result<blake3::Hash> {
    let mut file = fs::File::open(path)?.take(limit.unwrap_or(u64::MAX));
    let mut hasher = blake3::Hasher::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        control.check()?;
        match file.read(&mut buffer)? {
            0 => return Ok(hasher.finalize()),
            count => hasher.update(&buffer[..count]),
        };
    }
}

/// Các nhóm file giống hệt nhau, nhóm phí chỗ nhất đứng đầu.
pub fn find_duplicates(entries: Vec<Entry>, control: &Control) -> Result<Vec<Vec<Entry>>> {
    let mut by_size: HashMap<u64, Vec<Entry>> = HashMap::new();
    entries.into_iter().filter(|e| !e.online).for_each(|e| by_size.entry(e.size).or_default().push(e));
    let suspects: Vec<Entry> = by_size.into_values().filter(|g| g.len() > 1).flatten().collect();
    // Phần đầu file loại được gần hết, nên ít khi phải đọc trọn file lớn.
    let group = |entries: Vec<Entry>, limit: Option<u64>| -> Result<Vec<Vec<Entry>>> {
        let hashes = output::each(&entries, control, |e| hash(&e.path, limit, control))?;
        let mut groups: HashMap<(u64, blake3::Hash), Vec<Entry>> = HashMap::new();
        for (entry, hash) in entries.into_iter().zip(hashes) {
            if let Ok(hash) = hash {
                groups.entry((entry.size, hash)).or_default().push(entry);
            }
        }
        Ok(groups.into_values().filter(|g| g.len() > 1).collect())
    };
    const HEAD: u64 = 64 * 1024;
    let (small, large): (Vec<_>, Vec<_>) = group(suspects, Some(HEAD))?.into_iter().partition(|g| g[0].size <= HEAD);
    let mut groups = small;
    groups.extend(group(large.into_iter().flatten().collect(), None)?);
    groups.iter_mut().for_each(|g| g.sort_by(|a, b| a.path.cmp(&b.path)));
    groups.sort_by(|a, b| (b[0].size * (b.len() as u64 - 1)).cmp(&(a[0].size * (a.len() as u64 - 1))).then_with(|| a[0].path.cmp(&b[0].path)));
    Ok(groups)
}

fn duplicates(folders: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let smallest = (values.number("smallest") * 1024.0) as u64;
    let (mut entries, mut unreadable) = (Vec::new(), 0);
    for folder in folders {
        let (found, failed) = walk(folder, true, control)?;
        entries.extend(found);
        unreadable += failed;
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    // Chọn cả thư mục cha lẫn con thì mỗi file vẫn chỉ tính một lần.
    entries.dedup_by(|a, b| a.path == b.path);
    let online = entries.iter().filter(|e| e.online).count();
    entries.retain(|e| e.size >= smallest.max(1));
    let total = entries.len();
    let groups = find_duplicates(entries, control)?;
    let mut report = Report { notes: unreadable_note(unreadable), ..Report::default() };
    if online > 0 {
        report.notes.push(format!("{online} {}", tr("online-only files were skipped so they are not downloaded.", "file chỉ có trên mạng đã được bỏ qua để không phải tải về.")));
    }
    if groups.is_empty() {
        report.notes.insert(0, format!("{} ({total} {})", tr("No duplicate files.", "Không có file trùng."), tr("files checked", "file đã xét")));
        return Ok(report);
    }
    let extra: usize = groups.iter().map(|g| g.len() - 1).sum();
    let wasted: u64 = groups.iter().map(|g| g[0].size * (g.len() as u64 - 1)).sum();
    report.notes.insert(0, format!("{} {}, {extra} {}, {}", groups.len(), tr("groups", "nhóm trùng"), tr("extra copies", "bản thừa"), readable_size(wasted)));
    let recycle = values.is("action", "recycle");
    let mut freed = (0, 0);
    for group in &groups {
        let kept = match values.text("keep") {
            _ if !recycle => usize::MAX,
            "newest" => (0..group.len()).max_by_key(|i| group[*i].modified).unwrap_or(0),
            "shortest" => (0..group.len()).min_by_key(|i| group[*i].path.as_os_str().len()).unwrap_or(0),
            _ => (0..group.len()).min_by_key(|i| (group[*i].modified, group[*i].created)).unwrap_or(0),
        };
        report.text.push_str(&format!("{} x {}\n", group.len(), readable_size(group[0].size)));
        for (index, entry) in group.iter().enumerate() {
            let mut mark = "   ";
            if recycle && index != kept {
                control.check()?;
                // Kiểm lại ngay trước khi bỏ: file có thể vừa bị sửa, bản giữ lại có thể vừa mất.
                let same = hash(&group[kept].path, None, control).ok().zip(hash(&entry.path, None, control).ok()).is_some_and(|(a, b)| a == b);
                match if same { platform::recycle(&entry.path) } else { Err(anyhow::anyhow!(tr("the file has just changed", "file vừa thay đổi"))) } {
                    Ok(()) => {
                        mark = " - ";
                        freed = (freed.0 + 1, freed.1 + entry.size);
                    }
                    Err(error) => report.errors.push(format!("{}: {error:#}", entry.path.display())),
                }
            } else if recycle {
                mark = " + ";
            }
            report.text.push_str(&format!("{mark}{}\n", entry.path.display()));
        }
        report.text.push('\n');
    }
    report.text.truncate(report.text.trim_end().len());
    if recycle {
        report.notes.push(format!("{} {}, {}", freed.0, tr("files moved to the Recycle Bin", "file đã vào Thùng rác"), readable_size(freed.1)));
    }
    Ok(report)
}

fn kind_of(path: &Path) -> &'static str {
    match extension_of(path).as_str() {
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "heic" | "heif" | "avif" | "tif" | "tiff" | "svg" | "ico" | "jfif" | "arw" | "cr2" | "cr3" | "nef" | "dng" | "raf" | "orf" | "rw2" => tr("Pictures", "Ảnh"),
        "mp4" | "mov" | "mkv" | "avi" | "wmv" | "webm" | "m4v" | "mts" | "m2ts" | "flv" | "3gp" | "mpg" | "mpeg" | "mxf" => "Video",
        "mp3" | "wav" | "m4a" | "aac" | "flac" | "ogg" | "opus" | "wma" | "aiff" => tr("Audio", "Âm thanh"),
        "doc" | "docx" | "odt" | "rtf" | "txt" | "md" | "pdf" | "ppt" | "pptx" | "odp" | "epub" => tr("Documents", "Tài liệu"),
        "xls" | "xlsx" | "xlsm" | "xlsb" | "ods" | "csv" | "tsv" => tr("Spreadsheets", "Bảng tính"),
        "psd" | "psb" | "ai" | "eps" | "indd" | "xd" | "fig" | "sketch" | "cdr" | "prproj" | "aep" | "drp" | "blend" => tr("Design files", "File thiết kế"),
        "zip" | "rar" | "7z" | "tar" | "gz" | "iso" => tr("Archives", "File nén"),
        "exe" | "msi" | "msix" | "appx" | "apk" | "dmg" => tr("Programs", "Phần mềm"),
        "ttf" | "otf" | "woff" | "woff2" => tr("Fonts", "Phông chữ"),
        _ => tr("Other", "Khác"),
    }
}

fn usage(folder: &Path, values: &Values, control: &Control) -> Result<Report> {
    let (entries, unreadable) = walk(folder, true, control)?;
    let count = values.number("count") as usize;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let mut children: HashMap<String, (u64, usize)> = HashMap::new();
    let mut kinds: HashMap<String, (u64, usize)> = HashMap::new();
    for entry in &entries {
        let relative = entry.path.strip_prefix(folder).unwrap_or(&entry.path);
        let mut parts = relative.components();
        let first = parts.next().map(|p| p.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
        let child = if parts.next().is_some() { format!("{first}\\") } else { tr("(files directly inside)", "(file nằm ngay bên trong)").to_owned() };
        for (map, key) in [(&mut children, child), (&mut kinds, kind_of(&entry.path).to_owned())] {
            let sum = map.entry(key).or_default();
            *sum = (sum.0 + entry.size, sum.1 + 1);
        }
    }
    let section = |title: &str, map: HashMap<String, (u64, usize)>| {
        let mut rows: Vec<(String, (u64, usize))> = map.into_iter().collect();
        rows.sort_by(|a, b| b.1.0.cmp(&a.1.0).then_with(|| a.0.cmp(&b.0)));
        let more = rows.len().saturating_sub(count);
        let mut text = format!("{title}\n");
        for (name, (size, files)) in rows.iter().take(count) {
            let share = *size as f64 / total.max(1) as f64;
            text.push_str(&format!("{:>9}  {:>5.1}%  {:<20}  {name} ({files})\n", readable_size(*size), share * 100.0, "█".repeat((share * 20.0).round() as usize)));
        }
        if more > 0 {
            text.push_str(&format!("           … {more} {}\n", tr("more", "mục nữa")));
        }
        text
    };
    let mut text = format!("{}\n{}, {} {}\n\n", folder.display(), readable_size(total), entries.len(), tr("files", "file"));
    text += &section(tr("FOLDERS", "THƯ MỤC"), children);
    text.push('\n');
    text += &section(tr("KINDS", "LOẠI FILE"), kinds);
    let mut largest: Vec<&Entry> = entries.iter().collect();
    largest.sort_by(|a, b| b.size.cmp(&a.size));
    text += &format!("\n{}\n", tr("LARGEST FILES", "FILE LỚN NHẤT"));
    for entry in largest.iter().take(count) {
        text.push_str(&format!("{:>9}  {}\n", readable_size(entry.size), entry.path.strip_prefix(folder).unwrap_or(&entry.path).display()));
    }
    Ok(Report { text: text.trim_end().to_owned(), notes: unreadable_note(unreadable), ..Report::default() })
}

/// Năm, tháng, ngày, giờ, phút theo giờ của máy.
pub fn local_time(time: SystemTime) -> [u16; 5] {
    let ticks = time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64 / 100) + 116_444_736_000_000_000;
    let file_time = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        let _ = FileTimeToSystemTime(&file_time, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut local);
    }
    [local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute]
}

fn organize(folder: &Path, values: &Values, control: &Control) -> Result<Report> {
    const HIDDEN: u32 = 0x2 | 0x4;
    let (mut entries, _) = walk(folder, false, control)?;
    entries.retain(|e| !fs::metadata(&e.path).is_ok_and(|m| m.file_attributes() & HIDDEN != 0) && !output::name(&e.path).starts_with('.'));
    if entries.is_empty() {
        bail!(tr("There are no files directly inside this folder.", "Không có file nào nằm ngay trong thư mục này."));
    }
    let action = values.text("action");
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut lines = Vec::new();
    let mut report = Report::default();
    for (index, entry) in entries.iter().enumerate() {
        control.check()?;
        let by = values.text("by");
        let place = match by {
            "kind" => kind_of(&entry.path).to_owned(),
            "extension" => match extension_of(&entry.path) {
                e if e.is_empty() => tr("no extension", "không có đuôi").into(),
                e => clean_name(&e),
            },
            _ => {
                // Ảnh dùng ngày chụp; ngày sửa hay bị đổi khi chép qua lại.
                let taken = if entry.online { None } else { metadata::date_taken(&entry.path) };
                let [year, month, day] = taken.unwrap_or_else(|| {
                    let time = local_time(entry.modified);
                    [time[0], time[1], time[2]]
                });
                match by {
                    "year" => format!("{year}"),
                    "day" => format!("{year}-{month:02}-{day:02}"),
                    _ => format!("{year}\\{year}-{month:02}"),
                }
            }
        };
        *counts.entry(place.clone()).or_default() += 1;
        let name = output::name(&entry.path);
        if action != "preview" {
            let target = folder.join(&place);
            let done = fs::create_dir_all(&target).map_err(anyhow::Error::from).and_then(|_| {
                let target = output::unused(target.join(&name));
                if action == "move" { fs::rename(&entry.path, &target)? } else { fs::copy(&entry.path, &target).map(drop)? }
                Ok(target)
            });
            match done {
                Ok(target) => lines.push(format!("{name} → {}", target.strip_prefix(folder).unwrap_or(&target).display())),
                Err(error) => report.errors.push(format!("{name}: {error:#}")),
            }
            control.set_progress((index + 1) as f64 / entries.len() as f64);
        } else {
            lines.push(format!("{name} → {place}\\"));
        }
    }
    let summary: String = counts.iter().map(|(place, count)| format!("{place}: {count}\n")).collect();
    report.text = format!("{summary}\n{}", lines.join("\n"));
    report.notes.push(format!(
        "{} {}, {} {}",
        lines.len(),
        match action {
            "move" => tr("files moved", "file đã chuyển"),
            "copy" => tr("files copied", "file đã chép"),
            _ => tr("files would be sorted; nothing was changed yet", "file sẽ được xếp; chưa thay đổi gì"),
        },
        counts.len(),
        tr("folders", "thư mục")
    ));
    if action != "preview" {
        report.files.push(folder.to_owned());
    }
    Ok(report)
}

fn template(name: &str) -> &'static str {
    match name {
        "design" => tr(
            "01 Brief\n02 Assets\\Photos\n02 Assets\\Logo\n02 Assets\\Fonts\n03 Working\n04 Review\n05 Final\\Print\n05 Final\\Web",
            "01 Brief\n02 Tư liệu\\Ảnh\n02 Tư liệu\\Logo\n02 Tư liệu\\Phông chữ\n03 File làm việc\n04 Bản duyệt\n05 Bản cuối\\In ấn\n05 Bản cuối\\Web",
        ),
        "campaign" => tr(
            "01 Plan\n02 Brief\n03 Content\\Social\n03 Content\\Email\n03 Content\\Website\n04 Design\n05 Video\n06 Ads\n07 Reports\n08 Contracts",
            "01 Kế hoạch\n02 Brief\n03 Nội dung\\Mạng xã hội\n03 Nội dung\\Email\n03 Nội dung\\Website\n04 Thiết kế\n05 Video\n06 Quảng cáo\n07 Báo cáo\n08 Hợp đồng",
        ),
        "document" => tr("01 Incoming\n02 Drafts\n03 Review\n04 Signed\n05 Archive", "01 Tài liệu đến\n02 Bản nháp\n03 Chờ duyệt\n04 Đã ký\n05 Lưu trữ"),
        "code" => "docs\nsrc\ntests\nassets\nscripts",
        _ => tr(
            "01 Script\n02 Footage\\Camera A\n02 Footage\\Camera B\n02 Footage\\Phone\n03 Audio\\Voice\n03 Audio\\Music\n03 Audio\\SFX\n04 Graphics\n05 Project\n06 Proxy\n07 Export\\Draft\n07 Export\\Final\n08 Thumbnail",
            "01 Kịch bản\n02 Footage\\Máy A\n02 Footage\\Máy B\n02 Footage\\Điện thoại\n03 Âm thanh\\Lời đọc\n03 Âm thanh\\Nhạc\n03 Âm thanh\\SFX\n04 Đồ hoạ\n05 Project\n06 Proxy\n07 Xuất\\Nháp\n07 Xuất\\Bản cuối\n08 Thumbnail",
        ),
    }
}

fn project(folder: &Path, values: &Values) -> Result<Report> {
    let name = clean_name(values.text("name").trim());
    if name == "_" {
        bail!(tr("Enter the project name.", "Hãy nhập tên dự án."));
    }
    let lines = if values.is("template", "custom") { values.text("folders") } else { template(values.text("template")) };
    let root = output::unused(folder.join(name));
    fs::create_dir(&root)?;
    let mut created = Vec::new();
    for line in lines.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let parts: Vec<String> = line.split(['\\', '/']).map(str::trim).filter(|p| !p.is_empty()).map(clean_name).collect();
        fs::create_dir_all(root.join(parts.iter().collect::<PathBuf>()))?;
        created.push(parts.join("\\"));
    }
    Ok(Report { files: vec![root.clone()], text: format!("{}\n{}", output::name(&root), created.iter().map(|c| format!("  {c}")).collect::<Vec<_>>().join("\n")), ..Report::default() })
}

fn list(folder: &Path, values: &Values, control: &Control) -> Result<Report> {
    let (entries, unreadable) = walk(folder, values.on("deep"), control)?;
    let format = values.text("format");
    let name = folder.file_name().map_or_else(|| tr("Drive", "Ổ đĩa").to_owned(), |n| n.to_string_lossy().into_owned());
    // Danh sách nằm trong chính thư mục được liệt kê, tạo sau khi đã đọc xong nên không tự liệt kê mình.
    let target = output::unused(folder.join(format!("{} {name}.{format}", tr("File list", "Danh sách file"))));
    let clock = |time: SystemTime| {
        let [year, month, day, hour, minute] = local_time(time);
        format!("{year}-{month:02}-{day:02} {hour:02}:{minute:02}")
    };
    let relative = |entry: &Entry| entry.path.strip_prefix(folder).unwrap_or(&entry.path).to_owned();
    let draft = Draft::new(target);
    if format == "txt" {
        let mut text = format!("\u{feff}{}\r\n", folder.display());
        let mut previous: Vec<String> = Vec::new();
        for entry in &entries {
            let relative = relative(entry);
            let parts: Vec<String> = relative.components().map(|p| p.as_os_str().to_string_lossy().into_owned()).collect();
            let (folders, file) = parts.split_at(parts.len() - 1);
            let same = folders.iter().zip(&previous).take_while(|(a, b)| a == b).count();
            for (depth, part) in folders.iter().enumerate().skip(same) {
                text += &format!("{}{part}\\\r\n", "    ".repeat(depth + 1));
            }
            text += &format!("{}{} ({})\r\n", "    ".repeat(parts.len()), file[0], readable_size(entry.size));
            previous = folders.to_vec();
        }
        fs::write(&draft.temporary, text)?;
    } else {
        let head = [tr("Name", "Tên"), tr("Folder", "Thư mục"), tr("Kind", "Loại"), tr("Extension", "Đuôi"), tr("Size (bytes)", "Dung lượng (byte)"), tr("Size", "Dung lượng"), tr("Modified", "Ngày sửa"), tr("Created", "Ngày tạo")];
        let rows = entries.iter().map(|entry| {
            let place = relative(entry).parent().map(|p| p.display().to_string()).unwrap_or_default();
            (entry.size, [output::name(&entry.path), place, kind_of(&entry.path).to_owned(), extension_of(&entry.path), entry.size.to_string(), readable_size(entry.size), clock(entry.modified), clock(entry.created)])
        });
        if format == "csv" {
            let mut file = fs::File::create(&draft.temporary)?;
            std::io::Write::write_all(&mut file, "\u{feff}".as_bytes())?;
            let mut writer = csv::Writer::from_writer(std::io::BufWriter::new(file));
            writer.write_record(head)?;
            for (_, row) in rows {
                writer.write_record(row)?;
            }
            writer.flush()?;
        } else {
            if entries.len() > 1_000_000 {
                bail!(tr("Excel cannot hold this many rows; choose CSV.", "Excel không chứa được ngần này dòng; hãy chọn CSV."));
            }
            let mut book = rust_xlsxwriter::Workbook::new();
            let sheet = book.add_worksheet();
            let bold = rust_xlsxwriter::Format::new().set_bold();
            for (x, text) in head.iter().enumerate() {
                sheet.write_string_with_format(0, x as u16, *text, &bold)?;
            }
            for (y, (size, row)) in rows.enumerate() {
                for (x, text) in row.into_iter().enumerate() {
                    if x == 4 { sheet.write_number(y as u32 + 1, 4, size as f64)? } else { sheet.write_string(y as u32 + 1, x as u16, text)? };
                }
            }
            sheet.set_freeze_panes(1, 0)?;
            sheet.autofilter(0, 0, entries.len() as u32, head.len() as u16 - 1)?;
            sheet.autofit();
            book.save(&draft.temporary)?;
        }
    }
    let path = draft.keep()?;
    let total: u64 = entries.iter().map(|e| e.size).sum();
    let mut notes = vec![format!("{} {}, {}", entries.len(), tr("files", "file"), readable_size(total))];
    notes.extend(unreadable_note(unreadable));
    Ok(Report { files: vec![path], notes, ..Report::default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_with(id: &str, folder: &Path, pairs: &[(&str, &str)]) -> Report {
        let fields = fields(id);
        let mut values = Values::defaults(&fields);
        pairs.iter().for_each(|(k, v)| values.set(&fields, k, v).unwrap());
        run(id, &[folder.to_owned()], &values, &Control::default()).unwrap()
    }

    #[test]
    fn duplicate_files() {
        let folder = tempfile::tempdir().unwrap();
        let big: Vec<u8> = (0..200_000u32).map(|i| (i.wrapping_mul(i) % 251) as u8).collect();
        let mut other = big.clone();
        // Chỉ khác ở byte cuối: phần đầu giống nhau nên phải so trọn file.
        *other.last_mut().unwrap() ^= 1;
        fs::create_dir(folder.path().join("con")).unwrap();
        for (name, data) in [("a.bin", &big), ("con\\b.bin", &big), ("c.bin", &other), ("d.txt", &vec![7; 20_000]), ("con\\đ.txt", &vec![7; 20_000]), ("nhỏ.txt", &vec![1]), ("nhỏ2.txt", &vec![1])] {
            fs::write(folder.path().join(name), data).unwrap();
        }
        let groups = find_duplicates(walk(folder.path(), true, &Control::default()).unwrap().0, &Control::default()).unwrap();
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), [2, 2, 2]);
        assert!(groups[0][0].path.ends_with("a.bin") && groups[0][1].path.ends_with("b.bin"));
        let report = run_with("duplicates", folder.path(), &[]);
        assert!(!report.text.contains("nhỏ") && !report.text.contains("c.bin"));
        assert_eq!(walk(folder.path(), true, &Control::default()).unwrap().0.len(), 7);
    }

    #[test]
    fn sorting_files() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["a.jpg", "b.pdf", "c.JPG", "d"] {
            fs::write(folder.path().join(name), "x").unwrap();
        }
        run_with("organize", folder.path(), &[("by", "extension")]);
        assert!(folder.path().join("a.jpg").exists());
        fs::create_dir(folder.path().join("jpg")).unwrap();
        fs::write(folder.path().join("jpg\\a.jpg"), "cũ").unwrap();
        let report = run_with("organize", folder.path(), &[("by", "extension"), ("action", "move")]);
        assert!(report.errors.is_empty());
        assert_eq!(fs::read_to_string(folder.path().join("jpg\\a.jpg")).unwrap(), "cũ");
        assert!(folder.path().join("jpg\\a (2).jpg").exists() && folder.path().join("jpg\\c.JPG").exists() && !folder.path().join("b.pdf").exists());
    }

    #[test]
    fn trees_and_lists() {
        let folder = tempfile::tempdir().unwrap();
        let report = run_with("project-tree", folder.path(), &[("name", "Tết: 2027"), ("template", "custom"), ("folders", "a\\b\n..\\c\n")]);
        assert_eq!(output::name(&report.files[0]), "Tết_ 2027");
        assert!(report.files[0].join("a\\b").is_dir() && report.files[0].join("_\\c").is_dir());
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
        fs::write(report.files[0].join("a\\b\\ảnh.png"), "12345").unwrap();
        let list = run_with("list-files", folder.path(), &[("format", "csv")]);
        let text = fs::read_to_string(&list.files[0]).unwrap();
        assert!(text.lines().count() == 2 && text.contains("ảnh.png,Tết_ 2027\\a\\b,"), "{text}");
        let list = run_with("list-files", &report.files[0], &[("format", "txt")]);
        assert!(fs::read_to_string(&list.files[0]).unwrap().contains("    a\\\r\n        b\\\r\n            ảnh.png (5 B)\r\n"));
        run_with("list-files", folder.path(), &[]);
        assert!(run_with("disk-usage", folder.path(), &[]).text.contains("Tết_ 2027\\"));
    }
}
