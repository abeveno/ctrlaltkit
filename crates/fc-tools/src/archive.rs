//! File nén: giải nén, kiểm tra và nén lại.
//!
//! Mọi thứ được giải nén vào một thư mục tạm cạnh đích, xong hẳn mới mang tên thật. Tên trong file nén không bao giờ được tin:
//! từng phần của đường dẫn đều được làm sạch, và không tạo liên kết nào.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result, anyhow, bail};
use fc_capture::tr;
use fc_engine::platform::{self, KillOnClose};
use fc_model::paths::extension_of;

use crate::output::{self, Draft, parent, readable_size, size_of, unused};
use crate::{Control, Field, Input, Report, Values, iso, system};

/// Quá số này thì chỉ liệt kê các thư mục phía trên để chọn.
const LISTED: usize = 300;

pub fn fields(id: &str, files: &[PathBuf]) -> Vec<Field> {
    let password = Field::new("password", tr("Password", "Mật khẩu"), Input::Password, "");
    if id == "compress" {
        return vec![
            Field::choice("format", tr("Format", "Định dạng"), &[("zip", "ZIP"), ("7z", "7Z"), ("tar.gz", "TAR.GZ")], "zip"),
            Field::choice("level", tr("Compression", "Mức nén"), &[("fast", tr("Fast", "Nhanh")), ("normal", tr("Normal", "Vừa")), ("best", tr("Smallest", "Nhỏ nhất"))], "normal"),
            Field::new("password", tr("Password (empty = none)", "Mật khẩu (trống = không đặt)"), Input::Password, "").when("format", &["zip", "7z"]),
        ];
    }
    let sets = first_volumes(files);
    let looks: Vec<Look> = sets.iter().map(|f| look(f)).collect();
    let locked = looks.iter().any(|l| l.locked);
    let mut fields = Vec::new();
    if id == "extract" {
        if let [look] = &looks[..] {
            if look.names.len() > 1 {
                fields.push(Field::new("only", tr("Only these (nothing ticked = everything)", "Chỉ lấy những mục này (không chọn = lấy hết)"), Input::Many(look.names.clone()), "").transient());
            }
        }
    }
    if locked {
        fields.push(password);
    }
    if id == "extract" {
        fields.push(Field::choice(
            "place",
            tr("Put the files", "Đặt các file"),
            &[("own", tr("In a folder of their own", "Vào thư mục riêng")), ("loose", tr("Straight into the destination", "Thẳng vào nơi giải nén"))],
            "own",
        ));
        fields.push(Field::new("folder", tr("Destination (empty = next to the archive)", "Nơi giải nén (trống = cạnh file nén)"), Input::Folder, ""));
        fields.push(Field::choice(
            "after",
            tr("Afterwards", "Giải nén xong"),
            &[("keep", tr("Keep the archive", "Giữ file nén")), ("recycle", tr("Move it to the Recycle Bin", "Đưa file nén vào Thùng rác"))],
            "keep",
        ));
    }
    fields
}

pub fn run(id: &str, files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    if id == "compress" {
        return compress(files, values, control);
    }
    let sets = first_volumes(files);
    let mut results = Vec::new();
    for (index, file) in sets.iter().enumerate() {
        control.check()?;
        let share = (index as f64 / sets.len() as f64, (index + 1) as f64 / sets.len() as f64);
        let result = if id == "archive-test" { test(file, values, share, control) } else { extract(file, values, share, control) };
        control.check()?;
        results.push(result);
        control.set_progress(share.1);
    }
    Ok(Report::collect(&sets, results))
}

// ---------------------------------------------------------------- nhận dạng

#[derive(Clone, Copy, Debug, PartialEq)]
enum Codec {
    Plain,
    Gzip,
    Bzip2,
    Xz,
    Lzma,
    Zstd,
    Lz4,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// RAR, ZIP, 7z.
    Packed { zip: bool },
    Tar(Codec),
    /// Một file duy nhất bên trong, không có tên.
    Single(Codec),
    Iso,
    /// Giao cho `tar` của hệ điều hành (libarchive).
    System,
}

fn kind_of(path: &Path) -> Result<Kind> {
    let mut head = [0u8; 512];
    let count = fill(&mut stream(path)?, &mut head).with_context(|| cannot_open(path))?;
    let head = &head[..count];
    let extension = inner_extension(path);
    if head.starts_with(b"Rar!\x1a\x07") || head.starts_with(b"7z\xbc\xaf\x27\x1c") {
        return Ok(Kind::Packed { zip: false });
    }
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") || head.starts_with(b"PK\x07\x08") {
        return Ok(Kind::Packed { zip: true });
    }
    let codec = match head {
        [0x1f, 0x8b, ..] => Codec::Gzip,
        [b'B', b'Z', b'h', b'1'..=b'9', ..] => Codec::Bzip2,
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Codec::Xz,
        [0x28, 0xb5, 0x2f, 0xfd, ..] => Codec::Zstd,
        [0x04, 0x22, 0x4d, 0x18, ..] => Codec::Lz4,
        _ if matches!(extension.as_str(), "lzma" | "tlz") => Codec::Lzma,
        _ => Codec::Plain,
    };
    if codec == Codec::Plain {
        return Ok(match extension.as_str() {
            _ if is_tar(head) => Kind::Tar(codec),
            "tar" => Kind::Tar(codec),
            "iso" => Kind::Iso,
            // File ZIP tự chạy hoặc có dữ liệu lạ ở đầu vẫn đọc được từ danh mục ở cuối.
            "zip" | "zipx" | "jar" | "apk" | "cbz" | "z01" => Kind::Packed { zip: true },
            "rar" | "cbr" | "7z" | "cb7" | "r00" | "001" => bail!(tr("This is not an archive, or it is damaged.", "Đây không phải file nén, hoặc file đã hỏng.")),
            _ => Kind::System,
        });
    }
    let mut inner = [0u8; 512];
    let count = fill(&mut decoder(codec, stream(path)?)?, &mut inner).unwrap_or(0);
    Ok(if is_tar(&inner[..count]) || extension.starts_with('t') && codec != Codec::Lz4 { Kind::Tar(codec) } else { Kind::Single(codec) })
}

fn is_tar(head: &[u8]) -> bool {
    head.get(257..262) == Some(b"ustar")
}

fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut count = 0;
    while count < buffer.len() {
        match reader.read(&mut buffer[count..]) {
            Ok(0) => break,
            Ok(n) => count += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(count)
}

fn cannot_open(path: &Path) -> String {
    format!("{} {}", tr("Cannot open", "Không mở được"), path.display())
}

/// Các phần `.001`, `.002`... liền nhau của một file bị chia; file thường thì chỉ có chính nó.
fn numbered_parts(path: &Path) -> Vec<PathBuf> {
    let extension = extension_of(path);
    if extension.len() != 3 || !extension.bytes().all(|b| b.is_ascii_digit()) {
        return vec![path.to_owned()];
    }
    (1..1000).map(|n| path.with_extension(format!("{n:03}"))).take_while(|p| p.is_file()).collect()
}

/// Nội dung file, các phần bị chia nối liền nhau.
fn stream(path: &Path) -> Result<Box<dyn Read + Send>> {
    let mut whole: Box<dyn Read + Send> = Box::new(io::empty());
    let parts = numbered_parts(path);
    if parts.is_empty() {
        bail!("{} {}", tr("The first part is missing:", "Thiếu phần đầu tiên:"), path.display());
    }
    if let [only] = &parts[..] {
        return Ok(Box::new(File::open(only).with_context(|| cannot_open(only))?));
    }
    for part in parts {
        whole = Box::new(whole.chain(File::open(&part).with_context(|| cannot_open(&part))?));
    }
    Ok(whole)
}

fn decoder(codec: Codec, source: impl Read + Send + 'static) -> Result<Box<dyn Read>> {
    let source = BufReader::with_capacity(1 << 20, source);
    Ok(match codec {
        Codec::Plain => Box::new(source),
        Codec::Gzip => Box::new(flate2::bufread::MultiGzDecoder::new(source)),
        Codec::Bzip2 => Box::new(bzip2::bufread::MultiBzDecoder::new(source)),
        Codec::Xz => Box::new(lzma_rust2::XzReader::new(source, true)),
        Codec::Lzma => Box::new(lzma_rust2::LzmaReader::new_mem_limit(source, 2 << 20, None)?),
        Codec::Zstd => Box::new(zstd::Decoder::with_buffer(source)?),
        Codec::Lz4 => Box::new(lz4_flex::frame::FrameDecoder::new(source)),
    })
}

/// Phần mở rộng nói lên loại file, bỏ số thứ tự của file bị chia.
fn inner_extension(path: &Path) -> String {
    let extension = extension_of(path);
    let split = extension.len() == 3 && extension.bytes().all(|b| b.is_ascii_digit());
    if split { path.file_stem().map(|s| extension_of(Path::new(s))).filter(|e| !e.is_empty()).unwrap_or(extension) } else { extension }
}

/// Tên không có đuôi nén: `ảnh.tar.gz`, `ảnh.part1.rar`, `ảnh.7z.001` đều thành `ảnh`.
fn base_name(path: &Path) -> String {
    let mut name = output::name(path);
    let strip = |name: &mut String, test: &dyn Fn(&str) -> bool| {
        if let Some((rest, extension)) = name.rsplit_once('.') {
            if !rest.is_empty() && test(&extension.to_lowercase()) {
                *name = rest.to_owned();
            }
        }
    };
    let extension = extension_of(path);
    strip(&mut name, &|e| e == extension);
    strip(&mut name, &|e| match extension.as_str() {
        "rar" => e.strip_prefix("part").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        "gz" | "bz2" | "xz" | "zst" | "lzma" | "lz4" => e == "tar",
        _ => extension == "001" && fc_model::tools::is_archive(e),
    });
    output::clean_name(&name)
}

/// Các phần của cùng một bộ nhiều file chỉ tính một lần, bằng phần đầu.
fn first_volumes(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut sets: Vec<PathBuf> = Vec::new();
    for file in files {
        let first = first_volume(file).filter(|f| f.is_file()).unwrap_or_else(|| file.clone());
        if !sets.contains(&first) {
            sets.push(first);
        }
    }
    sets
}

fn first_volume(path: &Path) -> Option<PathBuf> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let extension = extension_of(path);
    match extension.as_bytes() {
        [b'r', b'0'..=b'9', b'0'..=b'9'] => return Some(path.with_extension("rar")),
        [b'z', b'0'..=b'9', b'0'..=b'9'] => return Some(path.with_extension("zip")),
        [a, b, c] if [a, b, c].iter().all(|c| c.is_ascii_digit()) => return Some(path.with_extension("001")),
        _ => {}
    }
    let stem = output::stem(path);
    let (base, part) = stem.rsplit_once('.')?;
    let number = part.get(4..).filter(|n| part[..4].eq_ignore_ascii_case("part") && digits(n))?;
    (extension == "rar").then(|| path.with_file_name(format!("{base}.{}{:0width$}.{}", &part[..4], 1, output::name(path).rsplit('.').next().unwrap_or("rar"), width = number.len())))
}

// ---------------------------------------------------------------- xem bên trong

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    /// Các phần của đường dẫn bên trong file nén.
    pub path: Vec<String>,
    pub folder: bool,
    /// `None`: danh mục của file nén không ghi.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Listing {
    pub items: Vec<Member>,
    /// Cần mật khẩu mới lấy được nội dung; `items` trống khi cả danh mục cũng bị khoá.
    pub locked: bool,
}

/// Mọi mục bên trong file nén. TAR phải đọc từ đầu tới cuối nên file lớn sẽ lâu.
pub fn list(path: &Path, password: &str) -> Result<Listing> {
    let volume = first_volume(path).filter(|f| f.is_file());
    let path = volume.as_deref().unwrap_or(path);
    let mut listing = Listing::default();
    match kind_of(path)? {
        Kind::Packed { zip } => {
            let archive = match rarchive::Archive::open_with_password(path, Some(password).filter(|p| !p.is_empty())) {
                Ok(archive) => archive,
                Err(rarchive::Error::NeedPassword) => return Ok(Listing { items: Vec::new(), locked: true }),
                Err(error) => return Err(explain(error)),
            };
            listing.locked = archive.needs_password();
            listing.items.extend(archive.entries().iter().filter(|e| !e.is_link).map(|e| Member { path: clean_path(&entry_name(e, zip)), folder: e.is_dir, size: Some(e.size), modified: e.mtime.or_else(|| dos_time(e.dos_time?)) }));
        }
        Kind::Tar(codec) => {
            for entry in tar::Archive::new(decoder(codec, stream(path)?)?).entries()? {
                let entry = entry?;
                let header = entry.header();
                let kind = header.entry_type();
                if kind.is_file() || kind.is_dir() {
                    let modified = header.mtime().ok().map(|s| SystemTime::UNIX_EPOCH + Duration::from_secs(s.min(1 << 40)));
                    listing.items.push(Member { path: clean_path(&String::from_utf8_lossy(&entry.path_bytes())), folder: kind.is_dir(), size: Some(entry.size()), modified });
                }
            }
        }
        Kind::Single(_) => listing.items.push(Member { path: vec![base_name(path)], folder: false, size: None, modified: None }),
        Kind::Iso | Kind::System => {
            let output = platform::hide_window(&mut Command::new(system_tar())).args(["-t", "-f", "-"]).stdin(File::open(path).with_context(|| cannot_open(path))?).output().context("tar")?;
            if !output.status.success() {
                bail!("{}", system_failure(&String::from_utf8_lossy(&output.stderr)));
            }
            let names = String::from_utf8_lossy(&output.stdout).into_owned();
            listing.items.extend(names.lines().map(|n| Member { path: clean_path(n), folder: n.ends_with('/'), size: None, modified: None }));
        }
    }
    listing.items.retain(|i| !i.path.is_empty());
    Ok(listing)
}

/// Giải nén vào một thư mục đang trống; `only` trống là lấy hết. Có loại file nén không chọn lẻ được nên trong thư mục
/// có thể nhiều hơn phần đã chọn. Trả về các mục bị hỏng.
pub fn unpack(path: &Path, only: &[Vec<String>], password: &str, folder: &Path, control: &Control) -> Result<Vec<String>> {
    let volume = first_volume(path).filter(|f| f.is_file());
    let path = volume.as_deref().unwrap_or(path);
    let mut target = Target::new(Some(folder.to_owned()), path, &Values::default(), (0.0, 1.0), control);
    if !matches!(kind_of(path)?, Kind::Iso | Kind::System | Kind::Single(_)) {
        target.only = only.to_vec();
    }
    read(path, password, &target)?;
    Ok(target.errors.into_inner().unwrap_or_else(PoisonError::into_inner))
}

fn system_tar() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from).join(r"System32\tar.exe")
    } else if cfg!(target_os = "macos") {
        PathBuf::from("/usr/bin/tar")
    } else {
        // `tar` của Linux là bản GNU, không đọc được CAB, RPM hay ISO. Bản libarchive đi kèm ứng dụng.
        let bundled = std::env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join("bsdtar")));
        let others = ["/usr/bin/bsdtar", "/home/linuxbrew/.linuxbrew/opt/libarchive/bin/bsdtar"].map(PathBuf::from);
        bundled.into_iter().chain(others).find(|p| p.is_file()).unwrap_or_else(|| "bsdtar".into())
    }
}

fn system_failure(log: &str) -> String {
    let line = log.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim_start_matches("tar.exe: ").trim_start_matches("bsdtar: ").trim_start_matches("tar: ");
    let reason = tr("Windows cannot read this archive.", "Windows không đọc được file nén này.");
    format!("{} ({line})", if cfg!(windows) { reason.to_owned() } else { reason.replace("Windows", if cfg!(target_os = "macos") { "macOS" } else { "Linux" }) })
}

// ---------------------------------------------------------------- xem trước

#[derive(Default)]
struct Look {
    names: Vec<String>,
    locked: bool,
}

/// Phần đã bung ra được đọc để xem trước một file TAR.
const LOOKED: u64 = 2 << 30;

/// Xem nhanh bên trong để biết có cần mật khẩu không và có gì để chọn. Không mở được thì thôi: lúc giải nén sẽ báo.
fn look(path: &Path) -> Look {
    let mut names = Vec::new();
    match kind_of(path) {
        Ok(Kind::Packed { zip }) => match rarchive::Archive::open(path) {
            Ok(archive) => {
                names.extend(archive.entries().iter().filter(|e| !e.is_dir && !e.is_link).map(|e| entry_name(e, zip)));
                return Look { names: choices(&names), locked: archive.needs_password() };
            }
            Err(rarchive::Error::NeedPassword | rarchive::Error::BadPassword) => return Look { names, locked: true },
            Err(_) => {}
        },
        // Muốn biết tên trong TAR phải đọc từ đầu tới cuối, nên chỉ làm với file nhỏ.
        Ok(Kind::Tar(codec)) if size_of(path) < 60 << 20 => {
            // File nén nhỏ vẫn có thể bung ra hàng TB. Quá cỡ hay quá lâu thì coi như không xem trước được.
            let start = Instant::now();
            let read = || -> Result<Vec<String>> {
                let mut names = Vec::new();
                for entry in tar::Archive::new(decoder(codec, stream(path)?)?.take(LOOKED)).entries()? {
                    if start.elapsed() > Duration::from_secs(3) {
                        bail!("too slow");
                    }
                    let entry = entry?;
                    if entry.header().entry_type().is_file() {
                        names.push(String::from_utf8_lossy(&entry.path_bytes()).into_owned());
                    }
                }
                Ok(names)
            };
            names = read().unwrap_or_default();
        }
        _ => {}
    }
    Look { names: choices(&names), locked: false }
}

/// Các mục để tích chọn: từng file, hoặc các thư mục phía trên khi có quá nhiều file.
fn choices(names: &[String]) -> Vec<String> {
    let parts: Vec<Vec<String>> = names.iter().map(|n| clean_path(n)).filter(|p| !p.is_empty()).collect();
    let deepest = parts.iter().map(Vec::len).max().unwrap_or(0);
    let at = |depth: usize| -> BTreeSet<String> { parts.iter().map(|p| p[..depth.min(p.len())].join("/") + if p.len() > depth { "/" } else { "" }).collect() };
    let mut best = Vec::new();
    for depth in 1..=deepest {
        let level = at(depth);
        if level.len() > LISTED {
            break;
        }
        best = level.into_iter().collect();
    }
    best
}

fn is_wanted(only: &[Vec<String>], path: &[String]) -> bool {
    only.is_empty() || only.iter().any(|w| path.starts_with(w))
}

/// Tên trong ZIP cũ không có dấu hiệu UTF-8 thì theo bảng mã của ngôn ngữ giao diện, rồi tới của máy.
fn entry_name(entry: &rarchive::Entry, zip: bool) -> String {
    if !zip || std::str::from_utf8(&entry.raw_name).is_ok() {
        return entry.name.clone();
    }
    fc_book::east_asian_name(&entry.raw_name).or_else(|| system::legacy_name(&entry.raw_name)).unwrap_or_else(|| entry.name.clone())
}

/// Các phần của đường dẫn, đã bỏ ổ đĩa, `..` và ký tự không dùng được: kết quả luôn nằm trong thư mục giải nén.
fn clean_path(name: &str) -> Vec<String> {
    name.split(['/', '\\'])
        .filter(|p| !matches!(p.trim(), "" | "." | ".."))
        .map(|p| {
            let clean = output::clean_name(p);
            // `clean_name` rút tên quá dài; giữ lại phần mở rộng.
            match (p.chars().count() > 100, p.rsplit_once('.')) {
                (true, Some((_, extension))) if extension.chars().count() <= 10 => format!("{}.{}", clean.chars().take(88).collect::<String>().trim_end(), output::clean_name(extension)),
                _ => clean,
            }
        })
        .collect()
}

// ---------------------------------------------------------------- ghi ra

struct Item<'a> {
    name: &'a str,
    folder: bool,
    size: u64,
    modified: Option<SystemTime>,
}

/// Trạng thái chung của một lần giải nén; nhiều luồng cùng ghi.
struct Target<'a> {
    /// `None`: chỉ đọc để kiểm tra.
    folder: Option<PathBuf>,
    only: Vec<Vec<String>>,
    control: &'a Control,
    share: (f64, f64),
    total: AtomicU64,
    done: AtomicU64,
    files: AtomicUsize,
    bytes: AtomicU64,
    /// Liên kết không được tạo ra.
    links: Mutex<Vec<String>>,
    /// Dấu "tải từ mạng về" của file nén, để hệ điều hành vẫn cảnh báo khi chạy file bên trong.
    zone: Option<Vec<u8>>,
    finished: Mutex<HashSet<String>>,
    errors: Mutex<Vec<String>>,
    broken: Mutex<Vec<String>>,
    /// Đã dừng vì ổ đĩa sắp đầy.
    full: AtomicBool,
}

/// Luôn chừa lại chừng này, vì ổ hệ thống đầy hẳn thì cả máy trục trặc.
const SPARE: u64 = 256 << 20;

/// Dấu "tải từ mạng về" mà Windows và macOS gắn cho file.
fn mark_of(path: &Path) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        fs::read(stream).ok().filter(|z| z.len() < 64 << 10)
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut mark = vec![0u8; 4096];
        let length = unsafe { libc::getxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), mark.as_mut_ptr().cast(), mark.len(), 0, 0) };
        mark.truncate(usize::try_from(length).ok().filter(|l| *l > 0)?);
        Some(mark)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        let _ = path;
        None
    }
}

fn put_mark(path: &Path, mark: &[u8]) {
    #[cfg(windows)]
    {
        let mut stream = path.as_os_str().to_owned();
        stream.push(":Zone.Identifier");
        let _ = fs::write(stream, mark);
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        if let Ok(path) = std::ffi::CString::new(path.as_os_str().as_bytes()) {
            unsafe { libc::setxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), mark.as_ptr().cast(), mark.len(), 0, 0) };
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    let _ = (path, mark);
}

impl<'a> Target<'a> {
    fn new(folder: Option<PathBuf>, archive: &Path, values: &Values, share: (f64, f64), control: &'a Control) -> Target<'a> {
        Target {
            zone: folder.as_ref().and_then(|_| mark_of(archive)),
            folder,
            only: values.list("only").iter().map(|n| clean_path(n)).collect(),
            control,
            share,
            total: AtomicU64::new(0),
            done: AtomicU64::new(0),
            files: AtomicUsize::new(0),
            bytes: AtomicU64::new(0),
            links: Mutex::default(),
            finished: Mutex::default(),
            errors: Mutex::default(),
            broken: Mutex::default(),
            full: AtomicBool::new(false),
        }
    }

    fn advance(&self, bytes: u64) {
        let done = self.done.fetch_add(bytes, Ordering::Relaxed) + bytes;
        let total = self.total.load(Ordering::Relaxed);
        if total > 0 {
            self.control.set_progress(self.share.0 + (self.share.1 - self.share.0) * (done as f64 / total as f64).min(1.0));
        }
    }

    fn fail(&self, name: &str, error: impl std::fmt::Display) {
        self.errors.lock().unwrap_or_else(PoisonError::into_inner).push(format!("{name}: {error}"));
    }

    fn skip_link(&self, name: String) {
        self.links.lock().unwrap_or_else(PoisonError::into_inner).push(name);
    }

    fn is_finished(&self, name: &str) -> bool {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner).contains(name)
    }

    fn finish(&self, name: &str) {
        self.finished.lock().unwrap_or_else(PoisonError::into_inner).insert(name.to_owned());
    }

    /// File nén loại này không nói trước sẽ bung ra bao nhiêu, nên phải canh chỗ trống trong lúc ghi.
    fn watch_room(&self) -> io::Result<()> {
        let free = self.folder.as_ref().and_then(|f| system::free_space(f));
        if free.is_some_and(|f| f < SPARE) {
            self.full.store(true, Ordering::Relaxed);
            return Err(io::Error::other(tr("Not enough free space.", "Ổ đĩa không đủ chỗ.")));
        }
        Ok(())
    }

    fn stopped(&self) -> io::Result<()> {
        if self.control.is_canceled() { Err(io::Error::other("canceled")) } else { Ok(()) }
    }
}

/// Ghi từng file một; mỗi luồng có một cái.
struct Writer<'a> {
    target: &'a Target<'a>,
    /// Đường dẫn thật và file đang mở (khi kiểm tra thì không có).
    open: Option<(PathBuf, File)>,
    modified: Option<SystemTime>,
    size: u64,
    /// Số byte sẽ còn ghi trước khi nhìn lại chỗ trống.
    unwatched: usize,
}

impl<'a> Writer<'a> {
    fn new(target: &'a Target<'a>) -> Writer<'a> {
        Writer { target, open: None, modified: None, size: 0, unwatched: 0 }
    }

    /// Như `data`, cho loại file nén không biết trước sẽ bung ra bao nhiêu.
    fn watched(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.unwatched += bytes.len();
        if self.unwatched > 32 << 20 {
            self.unwatched = 0;
            self.target.watch_room()?;
        }
        self.data(bytes)
    }

    /// Trả `false` nếu không cần nội dung của mục này.
    fn begin(&mut self, item: &Item) -> io::Result<bool> {
        self.discard();
        self.target.stopped()?;
        let path = clean_path(item.name);
        if path.is_empty() || !is_wanted(&self.target.only, &path) {
            return Ok(false);
        }
        self.size = 0;
        self.modified = item.modified;
        let Some(folder) = &self.target.folder else { return Ok(!item.folder) };
        let target = path.iter().fold(folder.clone(), |all, part| all.join(part));
        if item.folder {
            fs::create_dir_all(target)?;
            return Ok(false);
        }
        if let Some(folder) = target.parent() {
            fs::create_dir_all(folder)?;
        }
        // Hai mục có thể trùng tên, hoặc chỉ khác nhau ở chữ hoa: Windows coi là một.
        let mut place = target;
        let file = loop {
            match OpenOptions::new().write(true).create_new(true).open(&place) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => place = unused(place),
                result => break result?,
            }
        };
        if item.size > 1 << 20 {
            // Giữ chỗ trước cho file lớn khỏi phân mảnh. Con số này có thể sai, nên lúc xong sẽ đặt lại.
            let _ = file.set_len(item.size.min(8 << 30));
        }
        self.open = Some((place, file));
        Ok(true)
    }

    fn data(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.target.stopped()?;
        if let Some((_, file)) = &mut self.open {
            file.write_all(bytes)?;
        }
        self.size += bytes.len() as u64;
        Ok(())
    }

    /// File đã đủ và đúng.
    fn end(&mut self) -> io::Result<()> {
        if let Some((path, file)) = self.open.take() {
            file.set_len(self.size)?;
            if let Some(modified) = self.modified {
                let _ = file.set_modified(modified);
            }
            drop(file);
            if let Some(mark) = &self.target.zone {
                put_mark(&path, mark);
            }
        }
        self.target.files.fetch_add(1, Ordering::Relaxed);
        self.target.bytes.fetch_add(self.size, Ordering::Relaxed);
        Ok(())
    }

    fn discard(&mut self) {
        if let Some((path, file)) = self.open.take() {
            drop(file);
            let _ = fs::remove_file(path);
        }
    }

    fn copy(&mut self, reader: &mut impl Read, counted: bool) -> io::Result<()> {
        let mut buffer = vec![0u8; 256 << 10];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => return Ok(()),
                Ok(count) => {
                    self.data(&buffer[..count])?;
                    if counted {
                        self.target.advance(count as u64);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for Writer<'_> {
    fn drop(&mut self) {
        self.discard();
    }
}

struct PackedSink<'a> {
    writer: Writer<'a>,
    zip: bool,
    /// Mục đang ghi dở. Lúc một mục hỏng, các luồng khác vẫn làm xong mục của mình, nên cái còn dở chính là cái hỏng.
    current: Option<String>,
}

impl Drop for PackedSink<'_> {
    fn drop(&mut self) {
        if let Some(name) = self.current.take() {
            self.writer.target.broken.lock().unwrap_or_else(PoisonError::into_inner).push(name);
        }
    }
}

impl rarchive::Sink for PackedSink<'_> {
    fn begin(&mut self, entry: &rarchive::Entry) -> io::Result<bool> {
        if entry.is_link || self.writer.target.is_finished(&entry.name) {
            return Ok(false);
        }
        let name = entry_name(entry, self.zip);
        let wanted = self.writer.begin(&Item { name: &name, folder: entry.is_dir, size: entry.size, modified: entry.mtime.or_else(|| dos_time(entry.dos_time?)) })?;
        self.current = wanted.then(|| entry.name.clone());
        Ok(wanted)
    }

    fn data(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.writer.target.advance(bytes.len() as u64);
        self.writer.data(bytes)
    }

    fn end(&mut self, entry: &rarchive::Entry) -> io::Result<()> {
        // Thư mục và mục bị bỏ qua cũng được báo là xong.
        if self.current.take().is_some() {
            self.writer.end()?;
            self.writer.target.finish(&entry.name);
        }
        Ok(())
    }
}

/// Giờ MS-DOS là giờ địa phương.
fn dos_time(value: u32) -> Option<SystemTime> {
    let (date, time) = (value >> 16, value & 0xffff);
    let [year, month, day] = [1980 + (date >> 9), date >> 5 & 15, date & 31];
    let [hour, minute, second] = [time >> 11, time >> 5 & 63, ((time & 31) * 2).min(59)];
    system::from_local_time([year, month, day, hour, minute, second].map(|n| n as u16))
}

// ---------------------------------------------------------------- đọc từng loại

fn explain(error: rarchive::Error) -> anyhow::Error {
    use rarchive::Error::*;
    match error {
        NeedPassword => anyhow!(tr("This archive needs a password.", "File nén này cần mật khẩu.")),
        BadPassword => anyhow!(tr("Wrong password.", "Sai mật khẩu.")),
        BadChecksum(name) => anyhow!("{}: {name}", tr("Damaged data", "Dữ liệu bị hỏng")),
        Corrupt(what) => anyhow!("{} ({what})", tr("The archive is damaged or incomplete.", "File nén bị hỏng hoặc thiếu phần.")),
        Unsupported(what) => anyhow!("{} ({what})", tr("This kind of archive is not supported.", "Chưa đọc được kiểu nén này.")),
        NotArchive | OldFormat => anyhow!(tr("This is not an archive, or its format is too old.", "Đây không phải file nén, hoặc định dạng quá cũ.")),
        Io(error) => error.into(),
    }
}

fn read_packed(path: &Path, zip: bool, password: &str, target: &Target) -> Result<()> {
    let links = extract_packed(path, zip, password, target)?;
    let Some(folder) = &target.folder else { return Ok(()) };
    let mut copies = HashMap::new();
    if !links.is_empty() && !zip {
        for volume in volumes(path) {
            copies.extend(rar5_copies(&volume).unwrap_or_default());
        }
    }
    let mut writer = Writer::new(target);
    for (name, modified) in links {
        if !is_wanted(&target.only, &clean_path(&name)) {
            continue;
        }
        let Some(original) = copies.get(&name) else {
            target.skip_link(name);
            continue;
        };
        let source = clean_path(original).iter().fold(folder.clone(), |all, part| all.join(part));
        match File::open(&source) {
            Ok(mut file) => {
                writer.begin(&Item { name: &name, folder: false, size: 0, modified })?;
                writer.copy(&mut file, false)?;
                writer.end()?;
            }
            Err(_) => target.fail(&name, format!("{} {original}", tr("is stored as a copy of", "được lưu là bản sao của"))),
        }
    }
    Ok(())
}

/// Tên của liên kết cứng và "file giống nhau lưu dưới dạng tham chiếu" trong RAR5, kèm file gốc mà nó trỏ tới. `rarchive`
/// chỉ cho biết đó là liên kết. Phần đầu bị mã hoá thì chịu.
fn rar5_copies(path: &Path) -> Result<Vec<(String, String)>> {
    fn number(bytes: &mut &[u8]) -> Option<u64> {
        let mut value = 0;
        for shift in (0..63).step_by(7) {
            let (first, rest) = bytes.split_first()?;
            *bytes = rest;
            value |= ((first & 0x7f) as u64) << shift;
            if first & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }
    fn take<'a>(bytes: &mut &'a [u8], count: u64) -> Option<&'a [u8]> {
        let (first, rest) = bytes.split_at_checked(usize::try_from(count).ok()?)?;
        *bytes = rest;
        Some(first)
    }
    fn copy(mut header: &[u8], extra: u64) -> Option<(String, String)> {
        let mut records = header.get(header.len().checked_sub(extra as usize)?..)?;
        let flags = number(&mut header)?;
        number(&mut header)?;
        number(&mut header)?;
        take(&mut header, if flags & 2 != 0 { 4 } else { 0 } + if flags & 4 != 0 { 4 } else { 0 })?;
        number(&mut header)?;
        number(&mut header)?;
        let count = number(&mut header)?;
        let name = String::from_utf8_lossy(take(&mut header, count)?).into_owned();
        while !records.is_empty() {
            let size = number(&mut records)?;
            let mut record = take(&mut records, size)?;
            if number(&mut record)? == 5 && matches!(number(&mut record)?, 4 | 5) {
                number(&mut record)?;
                let count = number(&mut record)?;
                return Some((name, String::from_utf8_lossy(take(&mut record, count)?).into_owned()));
            }
        }
        None
    }
    let mut file = BufReader::new(File::open(path)?);
    let mut signature = [0; 8];
    file.read_exact(&mut signature)?;
    let mut found = Vec::new();
    if signature != *b"Rar!\x1a\x07\x01\x00" {
        return Ok(found);
    }
    // Mỗi khối: CRC32, độ dài phần đầu, phần đầu, rồi tới dữ liệu.
    let mut start = [0; 7];
    while fill(&mut file, &mut start)? == 7 {
        let mut rest = &start[4..];
        let size = number(&mut rest).filter(|s| *s < 2 << 20).context("header size")?;
        let mut header = rest.to_vec();
        if (size as usize) < header.len() {
            break;
        }
        header.resize(size as usize, 0);
        file.read_exact(&mut header[rest.len()..])?;
        let mut header = &header[..];
        let (Some(kind), Some(flags)) = (number(&mut header), number(&mut header)) else { break };
        let extra = if flags & 1 != 0 { number(&mut header).context("extra size")? } else { 0 };
        let data = if flags & 2 != 0 { number(&mut header).context("data size")? } else { 0 };
        match kind {
            2 => found.extend(copy(header, extra)),
            4 | 5 => break,
            _ => {}
        }
        file.seek_relative(i64::try_from(data)?)?;
    }
    Ok(found)
}

/// Trả về tên và giờ của những liên kết đã bỏ qua.
fn extract_packed(path: &Path, zip: bool, password: &str, target: &Target) -> Result<Vec<(String, Option<SystemTime>)>> {
    let open = || rarchive::Archive::open_with_password(path, Some(password).filter(|p| !p.is_empty())).map_err(explain);
    let archive = open()?;
    if archive.needs_password() {
        if password.is_empty() {
            return Err(explain(rarchive::Error::NeedPassword));
        }
        archive.verify_password().map_err(explain)?;
    }
    if let Some((entry, error)) = archive.unsupported() {
        bail!("{}: {:#}", entry_name(entry, zip), explain(error));
    }
    let entries = archive.entries();
    let wanted = |e: &&rarchive::Entry| !e.is_dir && !e.is_link && is_wanted(&target.only, &clean_path(&entry_name(e, zip)));
    let total: u64 = entries.iter().filter(wanted).map(|e| e.size).fold(0, u64::saturating_add);
    target.total.store(total, Ordering::Relaxed);
    if let Some(folder) = &target.folder {
        if let Some(free) = system::free_space(folder).filter(|free| total > *free) {
            bail!("{} ({} / {})", tr("Not enough free space.", "Ổ đĩa không đủ chỗ."), readable_size(total), readable_size(free));
        }
    }
    let links = || entries.iter().filter(|e| e.is_link).map(|e| (entry_name(e, zip), e.mtime)).collect();
    let threads = rarchive::threads().min(8);
    // Một mục hỏng làm dừng cả lượt, nên ghi lại nó rồi làm tiếp các mục còn lại. File nén liền khối phải giải lại từ đầu
    // mỗi lượt và mục sau thường hỏng theo mục trước, nên chỉ thử vài lượt.
    for _ in 0..if archive.is_solid() { 10 } else { entries.len().max(1) } {
        let Err(error) = archive.extract_parallel(threads, || PackedSink { writer: Writer::new(target), zip, current: None }) else { return Ok(links()) };
        target.control.check()?;
        let broken = std::mem::take(&mut *target.broken.lock().unwrap_or_else(PoisonError::into_inner));
        if broken.is_empty() || matches!(error, rarchive::Error::Io(_)) {
            return Err(explain(error));
        }
        for name in broken {
            let shown = entries.iter().find(|e| e.name == name).map_or(name.clone(), |e| entry_name(e, zip));
            target.fail(&shown, tr("damaged data", "dữ liệu bị hỏng"));
            target.finish(&name);
        }
    }
    let missing: Vec<_> = entries.iter().filter(wanted).filter(|e| !target.is_finished(&e.name)).collect();
    missing.iter().for_each(|e| target.fail(&entry_name(e, zip), tr("damaged data", "dữ liệu bị hỏng")));
    Ok(links())
}

/// Đếm phần đã đọc của file nén để tính tiến độ.
struct Counted<'a, R> {
    inner: R,
    read: &'a AtomicU64,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.read.fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

fn read_stream(path: &Path, tar: bool, codec: Codec, target: &Target) -> Result<()> {
    // Bộ đếm phải sống lâu như bộ giải nén, nên để nó ở ngoài mọi thứ.
    let read: &'static AtomicU64 = Box::leak(Box::new(AtomicU64::new(0)));
    let total: u64 = numbered_parts(path).iter().map(|p| size_of(p)).sum();
    target.total.store(total, Ordering::Relaxed);
    let mut source = decoder(codec, Counted { inner: stream(path)?, read })?;
    let mut last = 0;
    let mut advance = || {
        let now = read.load(Ordering::Relaxed);
        target.advance(now - std::mem::replace(&mut last, now));
    };
    let damaged = || tr("The archive is damaged or incomplete.", "File nén bị hỏng hoặc thiếu phần.");
    let mut writer = Writer::new(target);
    if !tar {
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        writer.begin(&Item { name: &base_name(path), folder: false, size: 0, modified })?;
        let mut buffer = vec![0u8; 256 << 10];
        loop {
            let count = source.read(&mut buffer).with_context(damaged)?;
            if count == 0 {
                break;
            }
            writer.watched(&buffer[..count])?;
            advance();
        }
        return Ok(writer.end()?);
    }
    let mut archive = tar::Archive::new(source);
    let mut result = || -> Result<()> {
        for entry in archive.entries()? {
            let mut entry = entry?;
            advance();
            let kind = entry.header().entry_type();
            let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
            let modified = entry.header().mtime().ok().and_then(|t| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(t)));
            let item = Item { name: &name, folder: kind.is_dir(), size: entry.size(), modified };
            if kind.is_hard_link() {
                // Liên kết cứng trỏ tới một file đã giải nén trước đó: chép nội dung ra.
                let linked = entry.link_name_bytes().map(|n| clean_path(&String::from_utf8_lossy(&n)));
                let existing = linked.zip(target.folder.as_ref()).map(|(p, folder)| p.iter().fold(folder.clone(), |all, part| all.join(part))).filter(|p| p.is_file());
                match existing {
                    Some(existing) => {
                        if writer.begin(&item)? {
                            writer.copy(&mut File::open(existing)?, false)?;
                            writer.end()?;
                        }
                    }
                    None => target.skip_link(name),
                }
            } else if kind.is_symlink() {
                target.skip_link(name);
            } else if (kind.is_dir() || kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse()) && writer.begin(&item)? {
                let mut buffer = vec![0u8; 256 << 10];
                loop {
                    let count = entry.read(&mut buffer)?;
                    if count == 0 {
                        break;
                    }
                    writer.watched(&buffer[..count])?;
                    advance();
                }
                writer.end()?;
            }
        }
        Ok(())
    };
    let Err(error) = result() else { return Ok(()) };
    target.control.check()?;
    if target.full.load(Ordering::Relaxed) {
        return Err(error);
    }
    if target.files.load(Ordering::Relaxed) == 0 {
        return Err(error.context(damaged()));
    }
    // Phần đầu vẫn đọc được: giữ lại, và nói rõ là thiếu.
    target.fail(&output::name(path), format!("{} ({error:#})", damaged()));
    Ok(())
}

/// `tar` có sẵn trong Windows và macOS đọc được CAB, LZH, CPIO, DEB, RPM...
fn read_with_system(path: &Path, target: &Target) -> Result<()> {
    if !target.only.is_empty() {
        bail!(tr("Choosing files is not possible with this format.", "Định dạng này không chọn lẻ từng file được."));
    }
    let mut command = Command::new(system_tar());
    // `tar.exe` không mở được đường dẫn ngoài bảng mã của máy (cả tiếng Việt), nên đưa file qua đầu vào và đặt thư mục làm việc.
    match &target.folder {
        Some(folder) => command.args(["-x", "-f", "-"]).current_dir(folder),
        // Đọc hết nội dung rồi bỏ đi, để kiểm tra.
        None => command.args(["-x", "-O", "-f", "-"]),
    };
    let mut child = platform::hide_window(&mut command).stdin(File::open(path).with_context(|| cannot_open(path))?).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().context("tar")?;
    let _job = KillOnClose::attach(&child);
    let mut errors = child.stderr.take().context("no error pipe")?;
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = errors.read_to_end(&mut text);
        String::from_utf8_lossy(&text).into_owned()
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if target.control.is_canceled() || target.watch_room().is_err() {
            let _ = child.kill();
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let log = reader.join().unwrap_or_default();
    target.control.check()?;
    if target.full.load(Ordering::Relaxed) {
        bail!(tr("Not enough free space.", "Ổ đĩa không đủ chỗ."));
    }
    if !status.success() {
        bail!("{}", system_failure(&log));
    }
    if let Some(folder) = &target.folder {
        make_safe(folder, target)?;
        let (found, _) = crate::folder::walk(folder, true, target.control)?;
        target.files.store(found.len(), Ordering::Relaxed);
        target.bytes.store(found.iter().map(|f| f.size).sum(), Ordering::Relaxed);
    }
    Ok(())
}

/// `tar` của hệ điều hành tạo cả liên kết và không gắn dấu "tải từ mạng về", nên làm nốt cho giống các loại khác.
fn make_safe(folder: &Path, target: &Target) -> Result<()> {
    let mut waiting = vec![folder.to_owned()];
    while let Some(inside) = waiting.pop() {
        target.control.check()?;
        for entry in fs::read_dir(&inside)?.flatten() {
            let (path, kind) = (entry.path(), entry.file_type()?);
            if kind.is_dir() {
                waiting.push(path);
            } else if kind.is_file() {
                if let Some(mark) = &target.zone {
                    put_mark(&path, mark);
                }
            } else {
                // Trên Windows, liên kết tới thư mục phải xoá như một thư mục.
                fs::remove_file(&path).or_else(|_| fs::remove_dir(&path)).with_context(|| path.display().to_string())?;
                target.skip_link(path.strip_prefix(folder).unwrap_or(&path).to_string_lossy().into_owned());
            }
        }
    }
    Ok(())
}

fn read_iso(path: &Path, target: &Target) -> Result<()> {
    let disc = match iso::Disc::mount(path) {
        Ok(disc) => disc,
        // Đĩa kiểu cũ hoặc Windows không cho gắn: libarchive đọc được phần ISO 9660.
        Err(_) => return read_with_system(path, target),
    };
    let root = disc.root();
    let (found, _) = crate::folder::walk(root, true, target.control)?;
    target.total.store(found.iter().map(|f| f.size).sum(), Ordering::Relaxed);
    let mut writer = Writer::new(target);
    for entry in found {
        let name = entry.path.strip_prefix(root).unwrap_or(&entry.path).to_string_lossy().into_owned();
        if writer.begin(&Item { name: &name, folder: false, size: entry.size, modified: Some(entry.modified) })? {
            writer.copy(&mut File::open(&entry.path)?, true)?;
            writer.end()?;
        }
    }
    Ok(())
}

fn read(path: &Path, password: &str, target: &Target) -> Result<()> {
    let result = match kind_of(path)? {
        Kind::Packed { zip } => read_packed(path, zip, password, target),
        Kind::Tar(codec) => read_stream(path, true, codec, target),
        Kind::Single(codec) => read_stream(path, false, codec, target),
        Kind::Iso => read_iso(path, target),
        Kind::System => read_with_system(path, target),
    };
    // Bấm huỷ làm việc ghi báo lỗi; nói là "đã huỷ" thay vì lỗi ấy.
    target.control.check()?;
    result
}

// ---------------------------------------------------------------- công cụ

/// Thư mục tạm, tự xoá nếu chưa dùng tới.
struct Staging(PathBuf);

impl Staging {
    fn new(destination: &Path) -> Result<Staging> {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let folder = destination.join(format!(".ctrlaltkit-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir_all(destination).and_then(|()| fs::create_dir(&folder)).with_context(|| format!("{} {}", tr("Cannot write to", "Không ghi được vào"), destination.display()))?;
        Ok(Staging(folder))
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Chương trình diệt virus hay giữ file vừa ghi trong chốc lát, nên thử lại vài lần.
fn rename(from: &Path, to: PathBuf) -> Result<PathBuf> {
    let mut tries = 0;
    loop {
        let place = unused(to.clone());
        match fs::rename(from, &place) {
            Ok(()) => return Ok(place),
            Err(_) if tries < 30 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(error) => return Err(error).with_context(|| format!("{} {}", tr("Cannot write", "Không ghi được"), place.display())),
        }
    }
}

fn extract(path: &Path, values: &Values, share: (f64, f64), control: &Control) -> Result<Report> {
    let destination = values.path("folder").unwrap_or_else(|| parent(path));
    let staging = Staging::new(&destination)?;
    let target = Target::new(Some(staging.0.clone()), path, values, share, control);
    read(path, values.text("password"), &target)?;

    let mut tops: Vec<PathBuf> = fs::read_dir(&staging.0)?.flatten().map(|e| e.path()).collect();
    tops.sort();
    let errors = std::mem::take(&mut *target.errors.lock().unwrap_or_else(PoisonError::into_inner));
    if tops.is_empty() && !errors.is_empty() {
        bail!(errors.join("\n"));
    }
    let mut report = Report { errors, ..Report::default() };
    // Bên trong chỉ có một mục thì không bọc thêm một thư mục nữa.
    let own = !values.is("place", "loose") && tops.len() != 1;
    if own {
        report.files.push(rename(&staging.0, destination.join(base_name(path)))?);
    } else {
        for top in tops {
            report.files.push(rename(&top, destination.join(output::name(&top)))?);
        }
    }
    report.notes.push(format!("{}: {} {}, {}", output::name(path), target.files.load(Ordering::Relaxed), tr("files", "file"), readable_size(target.bytes.load(Ordering::Relaxed))));
    let links = std::mem::take(&mut *target.links.lock().unwrap_or_else(PoisonError::into_inner));
    if !links.is_empty() {
        let shown = links.iter().take(5).map(String::as_str).collect::<Vec<_>>().join(", ");
        let more = if links.len() > 5 { ", ..." } else { "" };
        report.notes.push(format!("{} {}: {shown}{more}", tr("Links skipped:", "Số liên kết bị bỏ qua:"), links.len()));
    }
    if values.is("after", "recycle") && report.errors.is_empty() && links.is_empty() {
        // Đã giải nén xong: không bỏ được file nén thì chỉ báo thêm, không coi như hỏng cả.
        report.errors.extend(volumes(path).iter().filter_map(|part| platform::recycle(part).err()).map(|e| format!("{e:#}")));
    }
    Ok(report)
}

/// Mọi file của bộ mà `path` là phần đầu.
fn volumes(path: &Path) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = fs::read_dir(parent(path)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && p != path && first_volume(p).as_deref() == Some(path)).collect();
    found.push(path.to_owned());
    found
}

fn test(path: &Path, values: &Values, share: (f64, f64), control: &Control) -> Result<Report> {
    let target = Target::new(None, path, values, share, control);
    read(path, values.text("password"), &target)?;
    let errors = std::mem::take(&mut *target.errors.lock().unwrap_or_else(PoisonError::into_inner));
    let (count, bytes) = (target.files.load(Ordering::Relaxed), target.bytes.load(Ordering::Relaxed));
    let detail = if count > 0 { format!(" ({count} {}, {})", tr("files", "file"), readable_size(bytes)) } else { String::new() };
    let notes = if errors.is_empty() { vec![format!("{}: {}{detail}", output::name(path), tr("no damage found", "không thấy lỗi"))] } else { Vec::new() };
    Ok(Report { notes, errors, ..Report::default() })
}

/// Mọi thứ cần cho vào file nén: đường dẫn thật, tên bên trong, có phải thư mục không.
pub(crate) fn members(files: &[PathBuf], control: &Control) -> Result<Vec<(PathBuf, String, bool)>> {
    // File chọn từ nhiều thư mục có thể trùng tên nhau.
    let mut used = std::collections::HashSet::new();
    let mut waiting: Vec<(PathBuf, String)> = Vec::new();
    for file in files {
        let (name, stem, extension) = (output::name(file), output::stem(file), file.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy())));
        let numbered = (2..).map(|n| if file.is_dir() { format!("{name} ({n})") } else { format!("{stem} ({n}){extension}") });
        let free = std::iter::once(name.clone()).chain(numbered).find(|n| used.insert(n.to_lowercase())).expect("luôn tìm được tên trống");
        waiting.push((file.clone(), free));
    }
    waiting.reverse();
    let mut found = Vec::new();
    while let Some((path, name)) = waiting.pop() {
        control.check()?;
        if path.symlink_metadata()?.file_type().is_symlink() {
            continue;
        }
        let folder = path.is_dir();
        if folder {
            let mut inside: Vec<_> = fs::read_dir(&path).with_context(|| cannot_open(&path))?.flatten().map(|e| e.path()).collect();
            inside.sort_by(|a, b| b.cmp(a));
            waiting.extend(inside.into_iter().map(|p| (p.clone(), format!("{name}/{}", output::name(&p)))));
        }
        found.push((path, name, folder));
    }
    Ok(found)
}

fn compress(files: &[PathBuf], values: &Values, control: &Control) -> Result<Report> {
    let first = &files[0];
    let base = match files {
        [only] if only.is_dir() => output::name(only),
        [only] => output::stem(only),
        _ => output::name(&parent(first)),
    };
    let format = values.text("format");
    let target = unused_archive(&parent(first), &output::clean_name(if base.is_empty() { "archive" } else { &base }), format);
    let list = members(files, control)?;
    let total: u64 = list.iter().filter(|(.., folder)| !folder).map(|(path, ..)| size_of(path)).sum();
    let done = AtomicU64::new(0);
    let open = |path: &Path| -> Result<Source> {
        let file = File::open(path).with_context(|| format!("{} {}", tr("Cannot read", "Không đọc được"), path.display()))?;
        Ok(Source { file, done: &done, total: total.max(1), control })
    };
    // TAR.GZ không có mật khẩu; ô này bị ẩn nhưng có thể còn chữ gõ từ trước.
    let password = if format == "tar.gz" { "" } else { values.text("password") };
    let level = |fast, normal, best| match values.text("level") {
        "fast" => fast,
        "best" => best,
        _ => normal,
    };
    let draft = Draft::new(target);
    match format {
        "7z" => {
            use sevenz_rust2::encoder_options::{AesEncoderOptions, Lzma2Options};
            let mut writer = sevenz_rust2::ArchiveWriter::create(&draft.temporary)?;
            let threads = std::thread::available_parallelism().map_or(1, usize::from).div_ceil(2) as u32;
            let mut methods: Vec<sevenz_rust2::EncoderConfiguration> = vec![Lzma2Options::from_level_mt(level(1, 5, 9), threads, 32 << 20).into()];
            if !password.is_empty() {
                methods.insert(0, AesEncoderOptions::new(password.into()).into());
                writer.set_encrypt_header(true);
            }
            writer.set_content_methods(methods);
            for (path, name, folder) in &list {
                control.check()?;
                let entry = sevenz_rust2::ArchiveEntry::from_path(path, name.clone());
                writer.push_archive_entry(entry, if *folder { None } else { Some(open(path)?) }).map_err(|e| stop(control, e))?;
            }
            writer.finish()?;
        }
        "tar.gz" => {
            let output = io::BufWriter::new(File::create(&draft.temporary)?);
            let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(output, flate2::Compression::new(level(1, 6, 9))));
            for (path, name, folder) in &list {
                control.check()?;
                let metadata = fs::metadata(path)?;
                let mut header = tar::Header::new_gnu();
                header.set_mtime(metadata.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()));
                header.set_mode(if *folder { 0o755 } else { 0o644 });
                if *folder {
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_size(0);
                    builder.append_data(&mut header, format!("{name}/"), io::empty())?;
                } else {
                    // Đọc đúng số byte đã ghi ở đầu mục, kể cả khi file đang dài thêm.
                    header.set_size(metadata.len());
                    builder.append_data(&mut header, name, open(path)?.take(metadata.len())).map_err(|e| stop(control, e))?;
                }
            }
            builder.into_inner()?.finish()?.flush()?;
        }
        _ => {
            let mut writer = zip::ZipWriter::new(io::BufWriter::new(File::create(&draft.temporary)?));
            for (path, name, folder) in &list {
                control.check()?;
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .compression_level(Some(level(1, 6, 9).into()))
                    .last_modified_time(zip_time(path))
                    .large_file(size_of(path) >= u32::MAX as u64 / 2);
                if *folder {
                    writer.add_directory(name.as_str(), options)?;
                    continue;
                }
                let options = if password.is_empty() { options } else { options.with_aes_encryption(zip::AesMode::Aes256, password) };
                writer.start_file(name.as_str(), options)?;
                io::copy(&mut open(path)?, &mut writer).map_err(|e| stop(control, e))?;
            }
            writer.finish()?.flush()?;
        }
    }
    control.check()?;
    let size = size_of(&draft.temporary);
    let mut notes = vec![format!("{} → {}", readable_size(total), readable_size(size))];
    if !password.is_empty() {
        notes.push(tr("Nobody can open the archive if the password is lost.", "Mất mật khẩu thì không ai mở lại được.").into());
        if format != "7z" {
            notes.push(tr("Windows Explorer cannot open AES archives: use Ctrl-Alt-Kit or 7-Zip.", "Explorer của Windows không mở được ZIP mã hoá AES: hãy dùng Ctrl-Alt-Kit hoặc 7-Zip.").into());
        }
    }
    Ok(Report { files: vec![draft.keep()?], notes, ..Report::default() })
}

/// `unused` chỉ hiểu một phần mở rộng, nên với `.tar.gz` phải tự đánh số trước đuôi.
fn unused_archive(folder: &Path, base: &str, extension: &str) -> PathBuf {
    let name = |n: usize| folder.join(if n == 1 { format!("{base}.{extension}") } else { format!("{base} ({n}).{extension}") });
    (1..).map(name).find(|p| p.symlink_metadata().is_err()).expect("luôn tìm được tên trống")
}

fn stop(control: &Control, error: impl Into<anyhow::Error>) -> anyhow::Error {
    control.check().err().unwrap_or_else(|| error.into())
}

pub(crate) fn zip_time(path: &Path) -> zip::DateTime {
    let Some(modified) = fs::metadata(path).and_then(|m| m.modified()).ok() else { return zip::DateTime::default() };
    let [year, month, day, hour, minute] = system::local_time(modified);
    zip::DateTime::from_date_and_time(year, month as u8, day as u8, hour as u8, minute as u8, 0).unwrap_or_default()
}

/// File đang được nén: báo tiến độ và dừng khi bị huỷ.
struct Source<'a> {
    file: File,
    done: &'a AtomicU64,
    total: u64,
    control: &'a Control,
}

impl Read for Source<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.control.is_canceled() {
            return Err(io::Error::other("canceled"));
        }
        let count = self.file.read(buffer)?;
        let done = self.done.fetch_add(count as u64, Ordering::Relaxed) + count as u64;
        self.control.set_progress(done as f64 / self.total as f64);
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(id: &str, files: &[PathBuf], pairs: &[(&str, &str)]) -> Result<Report> {
        let fields = fields(id, files);
        let mut values = Values::defaults(&fields);
        // Nơi giải nén và mật khẩu có thể không có ô, tuỳ file.
        pairs.iter().for_each(|(k, v)| values.set(&fields, k, v).unwrap());
        run(id, files, &values, &Control::default())
    }

    fn tree(folder: &Path) -> Vec<(String, Vec<u8>)> {
        let (found, _) = crate::folder::walk(folder, true, &Control::default()).unwrap();
        found.iter().map(|e| (e.path.strip_prefix(folder).unwrap().to_string_lossy().replace('\\', "/"), fs::read(&e.path).unwrap())).collect()
    }

    fn sample(folder: &Path) -> PathBuf {
        let root = folder.join("Dự án");
        fs::create_dir_all(root.join("ảnh/trống")).unwrap();
        fs::write(root.join("đọc tôi.txt"), "xin chào\n".repeat(5000)).unwrap();
        fs::write(root.join("ảnh/a.bin"), (0..200_000u32).flat_map(|i| (i.wrapping_mul(2_654_435_761)).to_le_bytes()).collect::<Vec<_>>()).unwrap();
        fs::write(root.join("ảnh/rỗng.txt"), "").unwrap();
        root
    }

    #[test]
    fn everything_comes_back() {
        let folder = tempfile::tempdir().unwrap();
        let root = sample(folder.path());
        let expected = tree(&root);
        for (format, password) in [("zip", ""), ("zip", "bí mật"), ("7z", ""), ("7z", "bí mật"), ("tar.gz", "")] {
            let mut options = vec![("format", format)];
            if !password.is_empty() {
                options.push(("password", password));
            }
            let archive = call("compress", &[root.clone()], &options).unwrap().files.remove(0);
            assert!(output::name(&archive).ends_with(format), "{}", archive.display());
            let given: Vec<_> = if password.is_empty() { vec![] } else { vec![("password", password)] };
            if !password.is_empty() {
                let error = call("unpack", &[archive.clone()], &[("password", "sai")]).unwrap();
                assert!(error.files.is_empty() && error.errors[0].contains("assword") || error.errors[0].contains("mật khẩu"), "{error:?}");
                assert!(!call("unpack", &[archive.clone()], &[]).unwrap().errors.is_empty());
            }
            let tested = call("archive-test", &[archive.clone()], &given).unwrap();
            assert!(tested.errors.is_empty() && tested.notes[0].contains("3 file"), "{format} {tested:?}");
            let report = call("unpack", &[archive.clone()], &given).unwrap();
            assert_eq!(report.errors, [] as [String; 0], "{format}");
            // Bên trong chỉ có một thư mục, nên không bọc thêm; thư mục gốc đã có nên đánh số.
            assert_eq!(output::name(&report.files[0]), "Dự án (2)");
            assert_eq!(tree(&report.files[0]), expected, "{format}");
            assert!(report.files[0].join("ảnh/trống").is_dir(), "{format}");
            fs::remove_dir_all(&report.files[0]).unwrap();
            fs::remove_file(&archive).unwrap();
        }
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn members_are_listed_and_taken_out_one_by_one() {
        let folder = tempfile::tempdir().unwrap();
        let root = sample(folder.path());
        for (format, password) in [("zip", ""), ("7z", "bí mật"), ("tar.gz", "")] {
            let archive = call("compress", &[root.clone()], &[("format", format), ("password", password)][..if password.is_empty() { 1 } else { 2 }]).unwrap().files.remove(0);
            let listing = list(&archive, password).unwrap();
            let file = listing.items.iter().find(|i| i.path.last().unwrap() == "a.bin").unwrap();
            assert_eq!((file.path.join("/").as_str(), file.size, file.folder), ("Dự án/ảnh/a.bin", Some(800_000), false), "{format}");
            assert!(file.modified.is_some_and(|m| m.elapsed().unwrap().as_secs() < 3600 * 24), "{format}");
            let out = tempfile::tempdir().unwrap();
            assert_eq!(unpack(&archive, &[file.path.clone()], password, out.path(), &Control::default()).unwrap(), [] as [String; 0]);
            assert_eq!(tree(out.path()).len(), 1);
            assert_eq!(fs::read(out.path().join("Dự án/ảnh/a.bin")).unwrap(), fs::read(root.join("ảnh/a.bin")).unwrap());
        }
    }

    #[test]
    fn same_names_and_hidden_password() {
        let folder = tempfile::tempdir().unwrap();
        for name in ["x", "y"] {
            fs::create_dir(folder.path().join(name)).unwrap();
        }
        let files = [folder.path().join("x/a.txt"), folder.path().join("y/A.txt")];
        files.iter().for_each(|f| fs::write(f, f.display().to_string()).unwrap());
        let report = call("compress", &files, &[("password", "còn sót"), ("format", "tar.gz")]).unwrap();
        assert_eq!(report.notes.len(), 1, "{:?}", report.notes);
        for format in ["zip", "7z"] {
            let archive = call("compress", &files, &[("format", format)]).unwrap().files.remove(0);
            let names: Vec<_> = contents(&archive);
            assert_eq!(names, ["A (2).txt", "a.txt"], "{format}");
        }
    }

    fn contents(archive: &Path) -> Vec<String> {
        let report = call("unpack", &[archive.to_owned()], &[]).unwrap();
        let mut names: Vec<String> = tree(&report.files[0]).into_iter().map(|(name, _)| name).collect();
        names.sort();
        names
    }

    #[test]
    fn some_files_and_places() {
        let folder = tempfile::tempdir().unwrap();
        let root = sample(folder.path());
        let archive = call("compress", &[root.join("ảnh"), root.join("đọc tôi.txt")], &[]).unwrap().files.remove(0);
        assert_eq!(output::name(&archive), "Dự án.zip");
        let other = folder.path().join("nơi khác").display().to_string();
        let report = call("extract", &[archive.clone()], &[("folder", &other), ("only", "ảnh/a.bin")]).unwrap();
        assert_eq!(output::name(&report.files[0]), "ảnh");
        assert_eq!(tree(&report.files[0]).len(), 1);
        let report = call("extract", &[archive.clone()], &[("folder", &other)]).unwrap();
        assert_eq!(report.files[0], Path::new(&other).join("Dự án"));
        assert_eq!(tree(&report.files[0]).len(), 3);
        let report = call("extract", &[archive], &[("folder", &other), ("place", "loose")]).unwrap();
        assert_eq!(report.files.iter().map(|f| output::name(f)).collect::<Vec<_>>(), ["đọc tôi.txt", "ảnh (2)"]);
    }

    #[test]
    fn single_streams() {
        let folder = tempfile::tempdir().unwrap();
        let text = "một dòng chữ\n".repeat(3000).into_bytes();
        let path = folder.path().join("ghi chú.txt.gz");
        let mut writer = flate2::write::GzEncoder::new(File::create(&path).unwrap(), flate2::Compression::default());
        writer.write_all(&text).unwrap();
        writer.finish().unwrap();
        let zst = folder.path().join("b.log.zst");
        fs::write(&zst, zstd::encode_all(&text[..], 3).unwrap()).unwrap();
        let report = call("unpack", &[path.clone(), zst], &[]).unwrap();
        assert_eq!(report.files.iter().map(|f| output::name(f)).collect::<Vec<_>>(), ["ghi chú.txt", "b.log"]);
        assert!(report.files.iter().all(|f| fs::read(f).unwrap() == text));

        // Bị cắt cụt: báo hỏng và không để lại gì.
        let bytes = fs::read(&path).unwrap();
        let broken = folder.path().join("hỏng.gz");
        fs::write(&broken, &bytes[..bytes.len() / 2]).unwrap();
        let report = call("unpack", &[broken], &[]).unwrap();
        assert!(report.files.is_empty() && report.errors.len() == 1);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 5);
    }

    #[test]
    fn hostile_names_stay_inside() {
        assert_eq!(clean_path(r"..\..\C:\Windows/../con.txt"), ["C_", "Windows", "_con.txt"]);
        assert!(clean_path("../..").is_empty());
        let folder = tempfile::tempdir().unwrap();
        let inside = folder.path().join("trong");
        fs::create_dir(&inside).unwrap();
        let path = inside.join("xấu.tar");
        let mut builder = tar::Builder::new(File::create(&path).unwrap());
        for name in ["../../ngoài.txt", "/gốc.txt", "a.txt", "A.txt"] {
            let mut header = tar::Header::new_gnu();
            header.as_mut_bytes()[..name.len()].copy_from_slice(name.as_bytes());
            header.set_size(1);
            header.set_mode(0o644);
            header.set_cksum();
            builder.append(&header, &b"x"[..]).unwrap();
        }
        let mut link = tar::Header::new_gnu();
        link.set_entry_type(tar::EntryType::Symlink);
        link.set_size(0);
        builder.append_link(&mut link, "liên kết", r"C:\Windows").unwrap();
        builder.into_inner().unwrap();
        let report = call("unpack", &[path], &[]).unwrap();
        assert_eq!(report.files, [inside.join("xấu")]);
        assert_eq!(tree(&report.files[0]).iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), [if cfg!(any(windows, target_os = "macos")) { "A (2).txt" } else { "A.txt" }, "a.txt", "gốc.txt", "ngoài.txt"]);
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    /// File giao cho `tar` của hệ điều hành cũng phải mất liên kết và giữ dấu "tải từ mạng về".
    #[test]
    fn what_the_system_unpacks_is_made_safe() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lạ.cpio");
        let mut bytes = Vec::new();
        for (name, mode, data) in [("a.exe", 0o100644, "x"), ("lien-ket", 0o120777, "C:/Windows"), ("TRAILER!!!", 0, "")] {
            let fields = [0, mode, 0, 0, 1, 0, data.len(), 0, 0, 0, 0, name.len() + 1, 0];
            bytes.extend(b"070701");
            bytes.extend(fields.map(|f| format!("{f:08X}")).concat().into_bytes());
            for part in [[name.as_bytes(), b"\0"].concat(), data.as_bytes().to_vec()] {
                bytes.extend(part);
                bytes.resize(bytes.len().next_multiple_of(4), 0);
            }
        }
        fs::write(&path, bytes).unwrap();
        assert!(matches!(kind_of(&path).unwrap(), Kind::System));
        if cfg!(windows) {
            put_mark(&path, b"[ZoneTransfer]\r\nZoneId=3\r\n");
        }
        // Windows không cho tạo liên kết nếu không có quyền, nên `tar` có thể báo lỗi ở chỗ đó.
        let out = tempfile::tempdir().unwrap();
        let control = Control::default();
        let target = Target::new(Some(out.path().to_owned()), &path, &Values::default(), (0.0, 1.0), &control);
        let result = read_with_system(&path, &target);
        assert!(out.path().join("lien-ket").symlink_metadata().is_err(), "{result:?}");
        // Chạy thẳng bước làm sạch, kể cả khi `tar` đã dừng giữa chừng.
        make_safe(out.path(), &target).unwrap();
        assert!(out.path().join("a.exe").is_file());
        assert_eq!(mark_of(&out.path().join("a.exe")).is_some(), cfg!(windows));
    }

    #[test]
    fn previews_of_huge_archives_stop() {
        struct Zeros(u64);
        impl Read for Zeros {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                let count = (buffer.len() as u64).min(self.0) as usize;
                buffer[..count].fill(0);
                self.0 -= count as u64;
                Ok(count)
            }
        }
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("to.tar.zst");
        let mut builder = tar::Builder::new(zstd::Encoder::new(File::create(&path).unwrap(), 1).unwrap());
        for name in ["a", "b"] {
            let mut header = tar::Header::new_gnu();
            header.set_size(LOOKED);
            header.set_mode(0o644);
            builder.append_data(&mut header, name, Zeros(LOOKED)).unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
        assert!(size_of(&path) < 60 << 20);
        assert!(look(&path).names.is_empty());
    }

    #[test]
    fn damage_costs_only_the_damaged_file() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().join("x");
        fs::create_dir(&root).unwrap();
        for (name, value) in [("a", 1u8), ("b", 2), ("c", 3)] {
            fs::write(root.join(name), (0..60_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 ^ value).collect::<Vec<_>>()).unwrap();
        }
        let archive = call("compress", &[root.clone()], &[]).unwrap().files.remove(0);
        let mut bytes = fs::read(&archive).unwrap();
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0xff;
        fs::write(&archive, bytes).unwrap();
        let report = call("unpack", &[archive.clone()], &[]).unwrap();
        assert_eq!(report.errors.len(), 1, "{report:?}");
        assert!(report.errors[0].contains("x/b"), "{report:?}");
        assert_eq!(tree(&report.files[0]).len(), 2);
        assert_eq!(call("archive-test", &[archive], &[]).unwrap().errors.len(), 1);
    }

    #[test]
    fn volume_names() {
        let first = |name: &str| first_volume(Path::new(name)).map(|p| p.display().to_string());
        assert_eq!(first("a.part03.rar").as_deref(), Some("a.part01.rar"));
        assert_eq!(first("a.r07").as_deref(), Some("a.rar"));
        assert_eq!(first("a.7z.004").as_deref(), Some("a.7z.001"));
        assert_eq!(first("a.z02").as_deref(), Some("a.zip"));
        assert_eq!(first("a.zip"), None);
        for name in ["ảnh.tar.gz", "ảnh.tgz", "ảnh.part1.rar", "ảnh.7z.001", "ảnh.zip", "ảnh.tar.zst"] {
            assert_eq!(base_name(Path::new(name)), "ảnh", "{name}");
        }
        assert_eq!(base_name(Path::new("v1.2.zip")), "v1.2");
        assert_eq!(base_name(Path::new("a.txt.gz")), "a.txt");
    }
}
