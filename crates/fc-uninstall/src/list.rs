//! Danh sách ứng dụng đã cài, đọc từ registry và từ Microsoft Store.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::registry::{Hive, Key};
use crate::safety::within;
use crate::store;

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Desktop { hive: Hive, key: String },
    /// Ứng dụng Microsoft Store, với tên đầy đủ của gói.
    Store { package: String },
}

#[derive(Clone, Debug)]
pub struct Program {
    pub kind: Kind,
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// Byte; trống khi bộ cài không ghi.
    pub size: Option<u64>,
    /// Giây từ 1970.
    pub installed: Option<u64>,
    pub folder: Option<PathBuf>,
    /// Đường dẫn và số thứ tự của biểu tượng trong file.
    pub icon: Option<(PathBuf, i32)>,
    pub(crate) uninstall: String,
    pub(crate) quiet: Option<String>,
    /// Mã sản phẩm khi cài bằng Windows Installer.
    pub(crate) product: Option<String>,
    pub page: Option<String>,
}

pub const ROOT: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

impl Program {
    pub fn is_store(&self) -> bool {
        matches!(self.kind, Kind::Store { .. })
    }

    /// Cài cho mọi người dùng nên lúc gỡ Windows sẽ hỏi quyền quản trị.
    pub fn for_everyone(&self) -> bool {
        matches!(self.kind, Kind::Desktop { hive: Hive::Machine | Hive::Machine32, .. })
    }

    /// Mục trong danh sách của Windows còn không.
    pub fn is_listed(&self) -> bool {
        match &self.kind {
            Kind::Desktop { hive, key } => crate::registry::exists(*hive, key),
            Kind::Store { package } => store::is_installed(package),
        }
    }

    /// Bộ gỡ đã mất: chỉ còn cách dọn tay.
    pub fn is_broken(&self) -> bool {
        !self.is_store() && self.product.is_none() && !crate::run::split(&self.uninstall).is_some_and(|(program, _)| crate::run::is_there(&program))
    }

    /// Đây là chính Ctrl-Alt-Kit.
    pub fn is_ours(&self) -> bool {
        matches!(&self.kind, Kind::Desktop { key, .. } if key.ends_with("\\FileConverterRust"))
    }

    /// Thư mục riêng của ứng dụng; bỏ qua những chỗ dùng chung mà bộ cài ghi nhầm.
    pub fn own_folder(&self) -> Option<PathBuf> {
        let places = crate::safety::Places::of_this_computer();
        let beside = self.icon.as_ref().and_then(|(path, _)| path.parent()).map(Path::to_owned).filter(|f| places.is_usual(f));
        [self.folder.clone(), beside].into_iter().flatten().find(|f| f.is_dir() && (self.is_store() || places.allows(f)))
    }

    /// Mọi chỗ trên đĩa mà mục này nhắc tới.
    pub(crate) fn paths(&self) -> Vec<PathBuf> {
        let command = crate::run::split(&self.uninstall).map(|(program, _)| program).filter(|p| p.is_absolute());
        [self.folder.clone(), self.icon.as_ref().map(|(path, _)| path.clone()), command].into_iter().flatten().collect()
    }
}

/// "C:\...\a.exe,-101" thành đường dẫn và số thứ tự.
fn icon_of(text: &str) -> Option<(PathBuf, i32)> {
    let text = text.trim();
    let (path, index) = match text.rsplit_once(',') {
        Some((path, index)) if index.trim().parse::<i32>().is_ok() => (path, index.trim().parse().unwrap_or(0)),
        _ => (text, 0),
    };
    let path = path.trim().trim_matches('"');
    (!path.is_empty()).then(|| (PathBuf::from(path), index))
}

/// Có bộ cài ghi cả dấu nháy, hay ghi file .exe thay vì thư mục.
fn folder_of(text: &str) -> Option<PathBuf> {
    let text = text.trim().trim_matches('"').trim_end_matches('\\');
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return None;
    }
    if path.is_file() { path.parent().map(Path::to_owned) } else { Some(path) }
}

/// "20260131" thành giây từ 1970.
fn day(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.len() != 8 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, month, day): (i64, i64, i64) = (text[..4].parse().ok()?, text[4..6].parse().ok()?, text[6..].parse().ok()?);
    if !(1990..2100).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // Số ngày theo lịch, tính năm bắt đầu từ tháng 3 để ngày nhuận nằm cuối năm.
    let (y, m) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + day - 1 - 719_468;
    // Giữa trưa, để múi giờ nào cũng hiện đúng ngày.
    u64::try_from(days * 86_400 + 43_200).ok()
}

fn is_guid(text: &str) -> bool {
    text.len() == 38 && text.starts_with('{') && text.ends_with('}') && text[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// Một mục trong khoá Uninstall. Trống khi đó là bản vá hay thành phần ẩn.
fn read(hive: Hive, root: &str, id: &str) -> Option<Program> {
    let path = format!("{root}\\{id}");
    let key = Key::open(hive, &path)?;
    let name = key.text("DisplayName")?;
    if key.number("SystemComponent") == Some(1) || key.text("ParentKeyName").is_some() || key.text("ReleaseType").is_some_and(|t| t.contains("Update") || t.contains("Hotfix")) {
        return None;
    }
    let product = (key.number("WindowsInstaller") == Some(1) && is_guid(id)).then(|| id.to_owned());
    let uninstall = key.text("UninstallString").unwrap_or_default();
    if uninstall.is_empty() && product.is_none() {
        return None;
    }
    Some(Program {
        name,
        version: key.text("DisplayVersion").unwrap_or_default(),
        publisher: key.text("Publisher").unwrap_or_default(),
        size: key.number("EstimatedSize").filter(|s| *s > 0).map(|kb| u64::from(kb) * 1024),
        installed: key.text("InstallDate").and_then(|d| day(&d)).or_else(|| key.written()),
        folder: key.text("InstallLocation").and_then(|f| folder_of(&f)),
        icon: key.text("DisplayIcon").and_then(|i| icon_of(&i)),
        quiet: key.text("QuietUninstallString"),
        page: key.text("URLInfoAbout").or_else(|| key.text("HelpLink")).filter(|p| p.starts_with("https://") || p.starts_with("http://")),
        uninstall,
        product,
        kind: Kind::Desktop { hive, key: path },
    })
}

pub(crate) fn desktop(roots: &[(Hive, &str)]) -> Vec<Program> {
    let mut programs: Vec<Program> = Vec::new();
    for (hive, root) in roots {
        let Some(key) = Key::open(*hive, root) else { continue };
        for program in key.subkeys().iter().filter_map(|id| read(*hive, root, id)) {
            // Bộ cài kiểu Advanced Installer ghi hai mục cho cùng một ứng dụng.
            let twin = programs.iter().position(|p| p.name == program.name && p.version == program.version && p.folder.is_some() && p.folder == program.folder);
            match twin {
                Some(at) if programs[at].size.is_none() => programs[at].size = program.size,
                Some(_) => {}
                None => programs.push(program),
            }
        }
    }
    programs
}

/// Mọi ứng dụng, xếp theo tên.
pub fn list() -> Vec<Program> {
    let mut programs = desktop(&Hive::ALL.map(|h| (h, ROOT)));
    programs.extend(store::list());
    programs.sort_by_cached_key(|p| p.name.to_lowercase());
    programs
}

/// Ứng dụng có file này, khi mở từ một lối tắt hay file .exe.
pub fn owner_of(programs: &[Program], file: &Path) -> Option<usize> {
    let inside = |p: &Program| p.folder.iter().cloned().chain(p.paths().iter().filter(|f| f.is_file()).filter_map(|f| f.parent().map(Path::to_owned))).filter(|f| within(file, f) && f.components().count() > 3).map(|f| f.components().count()).max();
    (0..programs.len()).filter_map(|i| Some((inside(&programs[i])?, i))).max().map(|(_, i)| i)
}

/// Dung lượng thật của thư mục, không đi theo liên kết.
pub fn folder_size(folder: &Path, stop: &AtomicBool) -> u64 {
    let mut total = 0;
    let mut waiting = vec![folder.to_owned()];
    while let Some(folder) = waiting.pop() {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            match entry.metadata() {
                Ok(data) if data.is_dir() && !data.is_symlink() => waiting.push(entry.path()),
                Ok(data) if data.is_file() => total += data.len(),
                _ => {}
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::trial::Trial;
    use windows::Win32::System::Registry::REG_DWORD;

    #[test]
    fn entries_that_people_may_remove() {
        let trial = Trial::new("list");
        trial.text("\\{11111111-2222-3333-4444-555555555555}", "DisplayName", "Bộ cài MSI 1.0");
        trial.set("\\{11111111-2222-3333-4444-555555555555}", "WindowsInstaller", REG_DWORD, &1u32.to_le_bytes());
        trial.text("\\Zalo", "DisplayName", "Zalo 26.12.20");
        trial.text("\\Zalo", "UninstallString", r#""C:\Zalo\Uninstall Zalo.exe" /currentuser"#);
        trial.text("\\Zalo", "InstallDate", "20260131");
        trial.text("\\Zalo", "DisplayIcon", r#""C:\Zalo\Zalo.exe",-101"#);
        trial.set("\\Zalo", "EstimatedSize", REG_DWORD, &2048u32.to_le_bytes());
        trial.text("\\hidden", "DisplayName", "Thành phần ẩn");
        trial.text("\\hidden", "UninstallString", "x.exe");
        trial.set("\\hidden", "SystemComponent", REG_DWORD, &1u32.to_le_bytes());
        trial.text("\\KB1", "DisplayName", "Bản vá");
        trial.text("\\KB1", "UninstallString", "x.exe");
        trial.text("\\KB1", "ParentKeyName", "Office");
        trial.text("\\none", "DisplayName", "Không gỡ được");

        let programs = desktop(&[(Hive::User, &trial.0)]);
        assert_eq!(programs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Zalo 26.12.20", "Bộ cài MSI 1.0"]);
        assert!(programs[1].product.is_some() && !programs[1].is_broken());
        let zalo = &programs[0];
        assert_eq!((zalo.size, zalo.installed), (Some(2 << 20), Some(1_769_860_800)));
        assert_eq!(zalo.icon, Some((PathBuf::from(r"C:\Zalo\Zalo.exe"), -101)));
        assert!(zalo.is_broken() && zalo.is_listed() && !zalo.for_everyone());
    }

    #[test]
    fn odd_entries() {
        assert_eq!(folder_of(r#""C:\Program Files (x86)\X""#), Some(PathBuf::from(r"C:\Program Files (x86)\X")));
        assert_eq!(folder_of("X"), None);
        let exe = std::env::current_exe().unwrap();
        assert_eq!(folder_of(exe.to_str().unwrap()).as_deref(), exe.parent());
        assert_eq!((day("20261301"), day("2026"), day("19700101")), (None, None, None));
        assert_eq!(icon_of("C:\\a, b\\c.exe"), Some((PathBuf::from("C:\\a, b\\c.exe"), 0)));
    }

    /// Chỉ đọc danh sách của máy đang chạy bài thử.
    #[test]
    fn this_computer_has_programs() {
        let programs = list();
        assert!(programs.iter().any(|p| !p.is_store()));
        assert!(programs.iter().all(|p| !p.name.is_empty()));
        let with_folder = programs.iter().find(|p| p.folder.as_ref().is_some_and(|f| f.is_dir() && f.components().count() > 3));
        if let Some(program) = with_folder {
            let file = program.folder.as_ref().unwrap().join("x.exe");
            assert!(owner_of(&programs, &file).is_some());
        }
        assert!(owner_of(&programs, Path::new(r"C:\không có\x.exe")).is_none());
    }
}
