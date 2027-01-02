//! Bản Linux.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

use anyhow::{Context, Result, bail};
use arboard::{Clipboard, ImageData, SetExtLinux};
use fc_model::lang::tr;
use fc_model::paths::{DateTime, TemplateContext};
use fc_model::programs;
use zbus::blocking::Connection;
use zbus::zvariant::OwnedFd;

/// Linux không mở cửa sổ dòng lệnh cho chương trình con.
pub fn hide_window(command: &mut Command) -> &mut Command {
    // Không có cửa sổ nào để giấu. Nhưng bản ffmpeg tĩnh tìm cài đặt font ở chỗ không có trên máy, và khi đó phụ đề
    // in vào hình không có chữ nào, nên phải chỉ chỗ cho nó.
    if ["FONTCONFIG_PATH", "FONTCONFIG_FILE"].iter().all(|name| std::env::var_os(name).is_none()) {
        command.env("FONTCONFIG_PATH", "/etc/fonts");
    }
    command
}

/// Nhường máy cho các chương trình khác.
pub fn run_quietly(command: &mut Command) -> &mut Command {
    // SAFETY: `nice` gọi được giữa fork và exec.
    unsafe {
        command.pre_exec(|| {
            libc::nice(5);
            Ok(())
        })
    }
}

/// Chỉ Windows mới cần khởi tạo COM.
pub struct ComGuard(());

impl ComGuard {
    pub fn multithreaded() -> Self {
        ComGuard(())
    }

    pub fn apartment() -> Self {
        ComGuard(())
    }
}

/// Giữ máy không tự ngủ trong lúc làm việc dài, tới khi giá trị này mất đi. Hệ thống tự bỏ cả hai khi chương trình tắt ngang.
pub struct KeepAwake {
    _sleep: Option<OwnedFd>,
    _screen: Option<Connection>,
}

impl KeepAwake {
    /// `screen` giữ cả màn hình sáng.
    pub fn new(screen: bool) -> KeepAwake {
        let reason = "Ctrl-Alt-Kit";
        let sleep = || -> zbus::Result<OwnedFd> {
            let what = if screen { "sleep:idle" } else { "sleep" };
            let answer = Connection::system()?.call_method(Some("org.freedesktop.login1"), "/org/freedesktop/login1", Some("org.freedesktop.login1.Manager"), "Inhibit", &(what, reason, reason, "block"))?;
            Ok(answer.body().deserialize()?)
        };
        let light = || -> zbus::Result<Connection> {
            let session = Connection::session()?;
            session.call_method(Some("org.freedesktop.ScreenSaver"), "/org/freedesktop/ScreenSaver", Some("org.freedesktop.ScreenSaver"), "Inhibit", &(reason, reason))?;
            Ok(session)
        };
        KeepAwake { _sleep: sleep().ok(), _screen: screen.then(light).and_then(Result::ok) }
    }
}

/// Nơi gọi vẫn tự dừng chương trình con khi huỷ.
pub struct KillOnClose(());

impl KillOnClose {
    pub fn attach(_: &std::process::Child) -> Option<Self> {
        Some(KillOnClose(()))
    }
}

/// Các thư mục riêng theo `user-dirs.dirs`, vì tên của chúng được dịch: `~/Nhạc`, `~/Musik`.
fn user_folders(home: &str, text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().strip_prefix("XDG_")?.split_once("_DIR=")?;
            let value = value.trim().trim_matches('"').replace("$HOME", home);
            (value.starts_with('/') && value.trim_end_matches('/') != home).then(|| (key.to_owned(), value.trim_end_matches('/').to_owned()))
        })
        .collect()
}

pub fn template_context() -> TemplateContext {
    let home = std::env::var("HOME").unwrap_or_default();
    let settings = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| Path::new(&home).join(".config"), PathBuf::from);
    let found = user_folders(&home, &std::fs::read_to_string(settings.join("user-dirs.dirs")).unwrap_or_default());
    let folder = |key: &str, name: &str| match found.get(key) {
        Some(folder) => folder.clone(),
        None if home.is_empty() => String::new(),
        None => format!("{home}/{name}"),
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    // SAFETY: `tm` chỉ gồm số và một con trỏ được phép rỗng; `localtime_r` ghi vào đúng biến này.
    let local = unsafe {
        let mut local: libc::tm = std::mem::zeroed();
        libc::localtime_r(&(now.as_secs() as libc::time_t), &mut local);
        local
    };
    TemplateContext {
        documents: folder("DOCUMENTS", "Documents"),
        music: folder("MUSIC", "Music"),
        videos: folder("VIDEOS", "Videos"),
        pictures: folder("PICTURES", "Pictures"),
        now: DateTime {
            year: (local.tm_year + 1900) as u16,
            month: (local.tm_mon + 1) as u16,
            day: local.tm_mday as u16,
            hour: local.tm_hour as u16,
            minute: local.tm_min as u16,
            second: local.tm_sec as u16,
            millisecond: now.subsec_millis() as u16,
        },
    }
}

/// Chép ngày sửa và truy cập của file gốc sang file đích; Linux không cho đặt ngày tạo.
pub fn copy_timestamps(from: &std::fs::Metadata, to: &Path) -> std::io::Result<()> {
    let times = std::fs::FileTimes::new().set_modified(from.modified()?).set_accessed(from.accessed()?);
    std::fs::OpenOptions::new().write(true).open(to)?.set_times(times)
}

/// Đưa file vào Thùng rác. Nơi không có Thùng rác thì báo lỗi và giữ nguyên file.
pub fn recycle(path: &Path) -> Result<()> {
    let absolute = std::path::absolute(path)?;
    let program = programs::find(&["gio"]).context("gio (glib2) is not installed")?;
    let result = Command::new(program).args(["trash", "--"]).arg(&absolute).stdin(Stdio::null()).output()?;
    if !result.status.success() || absolute.symlink_metadata().is_ok() {
        let reason = String::from_utf8_lossy(&result.stderr);
        bail!("{} {} ({})", tr("This drive has no Recycle Bin, so the file was kept:", "Ổ đĩa này không có Thùng rác nên file được giữ lại:"), path.display(), reason.trim());
    }
    Ok(())
}

/// Mở bằng chương trình mặc định.
pub fn open(path: &Path) -> Result<()> {
    let program = programs::find(&["xdg-open"]).context("xdg-open is not installed")?;
    let mut child = Command::new(program).arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Mở trình quản lý file với file này được chọn.
pub fn show_in_folder(path: &Path) -> Result<()> {
    let absolute = std::path::absolute(path)?;
    let show = || -> zbus::Result<()> {
        let uris = [programs::file_uri(&absolute)];
        Connection::session()?.call_method(Some("org.freedesktop.FileManager1"), "/org/freedesktop/FileManager1", Some("org.freedesktop.FileManager1"), "ShowItems", &(&uris[..], ""))?;
        Ok(())
    };
    show().or_else(|_| open(absolute.parent().unwrap_or(&absolute)))
}

/// Thứ đang được đặt vào clipboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Content {
    Text(String),
    /// Ảnh PNG.
    Picture(Vec<u8>),
    Files(Vec<PathBuf>),
}

/// Trên Linux nội dung clipboard do chính chương trình đã chép giữ, chương trình đóng là mất. Ứng dụng khai tên của nó ở đây để
/// mỗi lần chép có một tiến trình nhỏ ở lại giữ tới khi có thứ khác thay chỗ.
static HOLDER: OnceLock<PathBuf> = OnceLock::new();

pub const HOLD_CLIPBOARD: &str = "--hold-clipboard";

pub fn set_clipboard_holder(program: PathBuf) {
    let _ = HOLDER.set(program);
}

/// Không có tiến trình giữ (khi chạy test) thì giữ ngay tại đây.
static KEPT: Mutex<Option<Clipboard>> = Mutex::new(None);

pub fn put_on_clipboard(content: &Content) -> Result<()> {
    let Some(program) = HOLDER.get() else {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        if kept.is_none() {
            *kept = Some(Clipboard::new()?);
        }
        return place(kept.as_mut().context("no clipboard")?, content, false);
    };
    let mut child = Command::new(program).arg(HOLD_CLIPBOARD).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    child.stdin.take().context("no input pipe")?.write_all(&packed(content))?;
    let mut answer = String::new();
    // Tiến trình giữ báo lại ngay khi đặt xong rồi đóng đầu ra.
    child.stdout.take().context("no output pipe")?.read_to_string(&mut answer)?;
    std::thread::spawn(move || child.wait());
    if answer.trim() != "ok" {
        bail!("cannot write to the clipboard: {}", answer.trim());
    }
    Ok(())
}

fn place(clipboard: &mut Clipboard, content: &Content, wait: bool) -> Result<()> {
    let set = if wait { clipboard.set().wait() } else { clipboard.set() };
    match content {
        Content::Text(text) => set.text(text.as_str())?,
        Content::Files(files) => set.file_list(files)?,
        Content::Picture(png) => {
            let image = image::load_from_memory(png)?.into_rgba8();
            set.image(ImageData { width: image.width() as usize, height: image.height() as usize, bytes: image.into_raw().into() })?;
        }
    }
    Ok(())
}

fn packed(content: &Content) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt;
    match content {
        Content::Text(text) => [b"t", text.as_bytes()].concat(),
        Content::Picture(png) => [b"p", png.as_slice()].concat(),
        Content::Files(files) => [b"f", files.iter().map(|f| f.as_os_str().as_bytes()).collect::<Vec<_>>().join(&0).as_slice()].concat(),
    }
}

fn unpacked(data: &[u8]) -> Result<Content> {
    use std::os::unix::ffi::OsStrExt;
    let (kind, data) = data.split_first().context("nothing to hold")?;
    Ok(match kind {
        b't' => Content::Text(String::from_utf8(data.to_vec())?),
        b'p' => Content::Picture(data.to_vec()),
        b'f' => Content::Files(data.split(|b| *b == 0).map(|name| PathBuf::from(std::ffi::OsStr::from_bytes(name))).collect()),
        _ => bail!("unknown content"),
    })
}

/// Việc của tiến trình giữ clipboard: nhận nội dung từ đầu vào, đặt lên, rồi ở lại tới khi có thứ khác thay chỗ.
pub fn hold_clipboard() -> Result<()> {
    let mut data = Vec::new();
    std::io::stdin().read_to_end(&mut data)?;
    let begin = || -> Result<(Clipboard, Content)> {
        let (mut clipboard, content) = (Clipboard::new()?, unpacked(&data)?);
        place(&mut clipboard, &content, false)?;
        Ok((clipboard, content))
    };
    let begun = begin();
    let mut output = std::io::stdout();
    let _ = match &begun {
        Ok(_) => writeln!(output, "ok"),
        Err(error) => writeln!(output, "{error:#}"),
    };
    let _ = output.flush();
    // SAFETY: đóng đầu ra để chương trình gọi không phải chờ; từ đây không in gì nữa.
    unsafe { libc::close(libc::STDOUT_FILENO) };
    let (mut clipboard, content) = begun?;
    place(&mut clipboard, &content, true)
}

/// Đặt danh sách file vào clipboard, như khi bấm Copy trong trình quản lý file.
pub fn copy_files_to_clipboard(files: &[PathBuf]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let files = files.iter().map(|f| f.canonicalize().with_context(|| f.display().to_string())).collect::<Result<_>>()?;
    put_on_clipboard(&Content::Files(files))
}

pub fn text_from_clipboard() -> Option<String> {
    Clipboard::new().ok()?.get_text().ok()
}

pub fn picture_from_clipboard() -> Option<image::RgbaImage> {
    let image = Clipboard::new().ok()?.get_image().ok()?;
    image::RgbaImage::from_raw(image.width as u32, image.height as u32, image.bytes.into_owned())
}

pub fn files_from_clipboard() -> Vec<PathBuf> {
    Clipboard::new().ok().and_then(|mut c| c.get().file_list().ok()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_follow_the_system_language() {
        let found = user_folders("/home/a", "# chú thích\nXDG_MUSIC_DIR=\"$HOME/Nhạc\"\nXDG_VIDEOS_DIR=\"/data/Phim/\"\nXDG_PICTURES_DIR=\"$HOME/\"\n");
        assert_eq!(found.get("MUSIC").unwrap(), "/home/a/Nhạc");
        assert_eq!(found.get("VIDEOS").unwrap(), "/data/Phim");
        // Thư mục bị tắt được ghi là chính thư mục nhà.
        assert_eq!(found.get("PICTURES"), None);
    }

    #[test]
    fn contents_reach_the_holder_unchanged() {
        for content in [Content::Text("Xin chào\n".into()), Content::Picture(vec![1, 0, 2]), Content::Files(vec!["/a b/é.txt".into(), "/c\nd".into()])] {
            assert_eq!(unpacked(&packed(&content)).unwrap(), content);
        }
        assert!(unpacked(b"").is_err() && unpacked(b"x1").is_err());
    }

    #[test]
    fn files_go_to_the_trash() {
        // `gio` chỉ nhận file trong ổ có Thùng rác, nên thử trong thư mục nhà.
        let folder = tempfile::tempdir_in(std::env::var_os("HOME").unwrap()).unwrap();
        let file = folder.path().join("Ctrl-Alt-Kit thử & dấu 1.txt");
        std::fs::write(&file, "x").unwrap();
        recycle(&file).unwrap();
        assert!(!file.exists());
        assert!(recycle(&file).is_err());
    }

    #[test]
    fn dates_are_copied() {
        let folder = tempfile::tempdir().unwrap();
        let (from, to) = (folder.path().join("a"), folder.path().join("b"));
        std::fs::write(&from, "a").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(&to, "b").unwrap();
        let source = std::fs::metadata(&from).unwrap();
        copy_timestamps(&source, &to).unwrap();
        assert_eq!(std::fs::metadata(&to).unwrap().modified().unwrap(), source.modified().unwrap());
        let _awake = KeepAwake::new(true);
        assert!(template_context().now.year > 2025);
    }

    /// Cần một màn hình, nên chỉ chạy khi có.
    #[test]
    fn the_clipboard_gives_back_what_it_was_given() {
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return;
        }
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().canonicalize().unwrap().join("dấu 1.txt");
        std::fs::write(&file, "x").unwrap();
        copy_files_to_clipboard(std::slice::from_ref(&file)).unwrap();
        assert_eq!(files_from_clipboard(), [file]);
        put_on_clipboard(&Content::Text("chữ Việt".into())).unwrap();
        assert_eq!(text_from_clipboard().unwrap(), "chữ Việt");
    }
}
