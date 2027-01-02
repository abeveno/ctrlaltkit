//! Đưa ứng dụng vào menu của Linux: menu ứng dụng, "Mở bằng", menu chuột phải của Dolphin (KDE) và của Files (GNOME).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result};
use fc_capture::tr;
use fc_model::programs;

/// Trùng với `app_id` của cửa sổ, để thanh tác vụ biết cửa sổ thuộc ứng dụng nào.
pub const ID: &str = "ctrl-alt-kit";
const NAME: &str = "Ctrl-Alt-Kit";
const ICON: &[u8] = include_bytes!("../../../assets/icon.png");

struct Places {
    application: PathBuf,
    dolphin: PathBuf,
    nautilus: PathBuf,
    icon: PathBuf,
}

impl Places {
    fn new(data: &Path) -> Places {
        Places {
            application: data.join("applications").join(format!("{ID}.desktop")),
            dolphin: data.join("kio/servicemenus").join(format!("{ID}.desktop")),
            nautilus: data.join("nautilus/scripts").join(NAME),
            icon: data.join("icons/hicolor/256x256/apps").join(format!("{ID}.png")),
        }
    }

    fn own() -> Result<Places> {
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|f| f.is_absolute());
        let data = data.or_else(|| Some(Path::new(&std::env::var_os("HOME")?).join(".local/share")));
        Ok(Places::new(&data.context("HOME is not defined")?))
    }

    fn all(&self) -> [&PathBuf; 4] {
        [&self.application, &self.dolphin, &self.nautilus, &self.icon]
    }
}

/// Một tham số trong dòng `Exec`: đặt trong nháy kép, còn `%` là ký hiệu riêng của file .desktop nên phải viết hai lần.
fn in_desktop(path: &Path) -> String {
    let mut text = String::new();
    for c in path.to_string_lossy().chars() {
        match c {
            // Dấu "\" được hiểu hai lượt: của file .desktop rồi của dòng lệnh.
            '"' | '`' | '$' => text.extend(['\\', '\\', c]),
            '\\' => text.push_str(r"\\\\"),
            '%' => text.push_str("%%"),
            _ => text.push(c),
        }
    }
    format!("\"{text}\"")
}

fn in_shell(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', r"'\''"))
}

fn write(path: &Path, content: &[u8], runnable: bool) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("no folder")?)?;
    std::fs::write(path, content).with_context(|| path.display().to_string())?;
    if runnable {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

fn types(extensions: impl Fn(&str) -> bool) -> String {
    const TYPES: &[(&str, &str)] = &[
        ("image/png", "png"), ("image/jpeg", "jpg"), ("image/webp", "webp"), ("image/gif", "gif"), ("image/bmp", "bmp"), ("image/tiff", "tiff"), ("image/heif", "heic"), ("image/avif", "avif"), ("image/svg+xml", "svg"),
        ("video/mp4", "mp4"), ("video/x-matroska", "mkv"), ("video/webm", "webm"), ("video/quicktime", "mov"), ("video/x-msvideo", "avi"),
        ("audio/mpeg", "mp3"), ("audio/flac", "flac"), ("audio/ogg", "ogg"), ("audio/x-wav", "wav"), ("audio/mp4", "m4a"),
        ("application/pdf", "pdf"), ("application/epub+zip", "epub"), ("text/csv", "csv"), ("text/plain", "txt"),
    ];
    TYPES.iter().filter(|(_, extension)| extensions(extension)).map(|(kind, _)| format!("{kind};")).collect()
}

fn application(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName={NAME}\nComment={}\nExec={} --open %F\nIcon={ID}\nTerminal=false\nCategories=Utility;AudioVideo;Graphics;\nStartupWMClass={ID}\nMimeType={}\nActions=files;text;edit;\n\n\
[Desktop Action files]\nName={}\nExec={program} --files\n\n[Desktop Action text]\nName={}\nExec={program} --text\n\n[Desktop Action edit]\nName={}\nExec={program} --edit\n",
        tr("Convert, view and edit files", "Chuyển đổi, xem và sửa file"),
        in_desktop(program),
        types(|_| true),
        tr("File manager", "Quản lý file"),
        tr("Text editor", "Soạn thảo"),
        tr("Image editor", "Sửa ảnh"),
        program = in_desktop(program),
    )
}

fn dolphin(program: &Path) -> String {
    let program = in_desktop(program);
    let actions = [("open", tr("Open in Ctrl-Alt-Kit...", "Mở trong Ctrl-Alt-Kit..."), "--open"), ("command", tr("Command box", "Ô lệnh"), "--command"), ("view", tr("View", "Xem"), "--view"), ("rename", tr("Rename many", "Đổi tên hàng loạt"), "--rename")];
    let list: String = actions.iter().map(|(id, ..)| format!("{id};")).collect();
    let mut text = format!("[Desktop Entry]\nType=Service\nMimeType=application/octet-stream;\nX-KDE-Submenu={NAME}\nIcon={ID}\nActions={list}\n");
    for (id, name, option) in actions {
        text += &format!("\n[Desktop Action {id}]\nName={name}\nIcon={ID}\nExec={program} {option} %F\n");
    }
    text
}

/// Files của GNOME đưa danh sách file qua biến môi trường, mỗi dòng một file.
fn nautilus(program: &Path) -> String {
    format!("#!/bin/sh\nIFS='\n'\nset -f\nset -- $NAUTILUS_SCRIPT_SELECTED_FILE_PATHS\nexec {} --open \"$@\" >/dev/null 2>&1\n", in_shell(program))
}

/// Ứng dụng đã dời chỗ thì coi như chưa bật.
pub fn is_registered() -> bool {
    let read = || -> Result<bool> { Ok(std::fs::read_to_string(Places::own()?.dolphin)?.contains(&in_desktop(&crate::launch::program()?))) };
    read().unwrap_or(false)
}

pub fn register() -> Result<()> {
    install(&Places::own()?, &crate::launch::program()?)?;
    refresh();
    Ok(())
}

fn install(places: &Places, program: &Path) -> Result<()> {
    write(&places.icon, ICON, false)?;
    write(&places.application, application(program).as_bytes(), true)?;
    // Từ KDE Frameworks 5.85, Dolphin bỏ qua mục không có quyền chạy.
    write(&places.dolphin, dolphin(program).as_bytes(), true)?;
    write(&places.nautilus, nautilus(program).as_bytes(), true)
}

pub fn unregister() -> Result<()> {
    remove(&Places::own()?)?;
    refresh();
    Ok(())
}

fn remove(places: &Places) -> Result<()> {
    for path in places.all() {
        if path.symlink_metadata().is_ok() {
            std::fs::remove_file(path).with_context(|| path.display().to_string())?;
        }
    }
    Ok(())
}

/// Báo cho màn hình nền đọc lại danh sách ứng dụng. Thiếu chương trình nào thì nó tự đọc lại ở lần đăng nhập sau.
fn refresh() {
    let Ok(places) = Places::own() else { return };
    let run = |name: &str, folder: Option<&Path>| {
        if let Some(program) = programs::find(&[name]) {
            let _ = Command::new(program).args(folder).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    };
    run("update-desktop-database", places.application.parent());
    run("kbuildsycoca6", None);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menus_hand_over_strange_names() {
        let folder = tempfile::tempdir().unwrap();
        let places = Places::new(&folder.path().join("share"));
        let output = folder.path().join("ra.txt");
        // Chương trình giả ghi lại các tham số nhận được; tên của nó có đủ ký tự khó.
        let program = folder.path().join("a $b's 100%.sh");
        write(&program, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n", in_shell(&output)).as_bytes(), true).unwrap();
        install(&places, &program).unwrap();
        assert!(places.all().iter().all(|p| p.is_file()));
        let files = "/tmp/a b.txt\n/tmp/đọc *.txt";
        assert!(Command::new(&places.nautilus).env("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS", format!("{files}\n")).status().unwrap().success());
        assert_eq!(std::fs::read_to_string(&output).unwrap().trim_end(), format!("--open\n{files}"));
        if let Some(check) = programs::find(&["desktop-file-validate"]) {
            let result = Command::new(check).arg(&places.application).output().unwrap();
            assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stdout));
        }
        if let Some(launcher) = programs::find(&["gio"]) {
            std::fs::remove_file(&output).unwrap();
            // GLib tìm chương trình trước khi đổi "%%" thành "%", nên không mở được đường dẫn có dấu này.
            let plain = folder.path().join("a $b's.sh");
            std::fs::copy(&program, &plain).unwrap();
            install(&places, &plain).unwrap();
            assert!(Command::new(launcher).arg("launch").arg(&places.application).arg("/tmp").status().unwrap().success());
            for _ in 0..50 {
                if output.exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            assert_eq!(std::fs::read_to_string(&output).unwrap().trim_end(), "--open\n/tmp");
        }
        remove(&places).unwrap();
        assert!(places.all().iter().all(|p| !p.exists()));
    }
}
