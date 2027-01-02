//! Chỗ nào được phép dọn. Nhiều bộ cài ghi thư mục cài là "Documents", "Temp" hay cả "Program Files\Microsoft SQL Server"
//! dùng chung, nên không thể tin thông tin đó mà xoá.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Component, Path, PathBuf, Prefix};

use unicode_normalization::UnicodeNormalization;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles, FOLDERID_ProgramFilesX86, FOLDERID_Public, FOLDERID_RoamingAppData, FOLDERID_Windows, KF_FLAG_DONT_VERIFY, SHGetKnownFolderPath};

/// Các thư mục của Windows và của người dùng trên máy này.
pub struct Places {
    /// Chỗ ứng dụng hay để đồ: được dọn một thư mục nằm bên trong, không bao giờ dọn chính nó.
    bases: Vec<PathBuf>,
    /// Không đụng tới, kể cả mọi thứ bên trong.
    closed: Vec<PathBuf>,
}

/// Chỗ mà biến môi trường này nói tới. Những chỗ quan trọng thì hỏi thẳng Windows: người dùng thường sửa được biến của
/// mình, và tiến trình quản trị cũng nhận những biến đó, nên sửa `SystemRoot` là mọi thứ của Windows trông như đã mất.
pub fn variable(name: &str) -> Option<PathBuf> {
    let known = match name.to_ascii_lowercase().as_str() {
        "systemroot" | "windir" => Some(FOLDERID_Windows),
        "programfiles" | "programw6432" => Some(FOLDERID_ProgramFiles),
        "programfiles(x86)" => Some(FOLDERID_ProgramFilesX86),
        "programdata" | "allusersprofile" => Some(FOLDERID_ProgramData),
        "public" => Some(FOLDERID_Public),
        "userprofile" => Some(FOLDERID_Profile),
        "appdata" => Some(FOLDERID_RoamingAppData),
        "localappdata" => Some(FOLDERID_LocalAppData),
        _ => None,
    };
    if let Some(known) = known {
        return unsafe {
            let text = SHGetKnownFolderPath(&known, KF_FLAG_DONT_VERIFY, None).ok()?;
            let path = PathBuf::from(OsString::from_wide(text.as_wide()));
            CoTaskMemFree(Some(text.0.cast()));
            Some(path)
        };
    }
    std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Tên quá chung: nhiều hãng cùng dùng.
const COMMON: &[&str] = &[
    "microsoft", "windows", "common files", "commonfiles", "package cache", "packages", "temp", "tmp", "programs", "program", "google", "adobe", "apple", "intel", "amd", "nvidia", "nvidia corporation",
    "update", "updater", "updates", "setup", "install", "installer", "uninstall", "common", "shared", "data", "cache", "config", "settings", "app", "apps", "application", "tools", "tool", "player",
    "driver", "drivers", "service", "services", "software", "system", "user", "users", "public", "default", "desktop", "documents", "downloads", "pictures", "music", "videos", "java", "python", "node",
    "runtime", "sdk", "classes", "policies", "clients", "registeredapplications", "wow6432node", "odbc", "crashdumps", "connecteddevicesplatform", "virtualstore", "npm", "pip", "ssh", "git", "host", "test",
    "windowsapps", "modifiablewindowsapps", "windows defender", "windows nt", "windows mail", "windows media player", "windows photo viewer", "internet explorer", "reference assemblies", "msbuild", "dotnet",
    "samsung", "sony", "asus", "msi", "dell", "lenovo", "acer", "realtek", "logitech", "logi", "oracle", "mozilla", "valve", "steam games",
];

impl Places {
    pub fn of_this_computer() -> Places {
        let profile = variable("USERPROFILE");
        let local = variable("LOCALAPPDATA");
        let bases = [variable("ProgramFiles"), variable("ProgramFiles(x86)"), variable("ProgramData"), variable("APPDATA"), local.clone(), local.as_ref().map(|l| l.join("Programs")), profile.as_ref().map(|p| p.join("AppData\\LocalLow"))];
        let inside = |base: &Option<PathBuf>, names: &[&str]| names.iter().filter_map(|n| base.as_ref().map(|b| b.join(n))).collect::<Vec<_>>();
        let mut closed = inside(&profile, &["Documents", "Desktop", "Downloads", "Pictures", "Music", "Videos", "OneDrive", "Saved Games", ".ssh", ".cargo", ".rustup"]);
        closed.extend(inside(&local, &["Temp", "Microsoft", "Packages", "Package Cache", "FileConverterRust"]));
        closed.extend(inside(&variable("APPDATA"), &["Microsoft", "FileConverterRust"]));
        closed.extend(inside(&variable("ProgramData"), &["Microsoft", "Package Cache", "Packages"]));
        for name in ["ProgramFiles", "ProgramFiles(x86)"] {
            closed.extend(inside(&variable(name), &["Common Files", "WindowsApps", "Windows NT", "Windows Defender", "Reference Assemblies"]));
        }
        closed.extend([variable("SystemRoot"), variable("PUBLIC"), variable("OneDrive"), variable("TEMP"), variable("TMP")].into_iter().flatten());
        Places { bases: bases.into_iter().flatten().collect(), closed }
    }

    pub fn bases(&self) -> &[PathBuf] {
        &self.bases
    }

    /// Thư mục này có dọn được không, xét riêng chỗ của nó trên ổ đĩa.
    pub fn allows(&self, path: &Path) -> bool {
        if !is_plain(path) || self.closed.iter().any(|c| within(path, c) || within(c, path)) {
            return false;
        }
        if self.bases.iter().any(|b| within(b, path)) || variable("USERPROFILE").is_some_and(|p| within(&p, path)) {
            return false;
        }
        // Ngay trong Program Files hay AppData: tên chung như "Google" là của nhiều ứng dụng.
        let top = path.parent().is_some_and(|parent| self.bases.iter().any(|b| same(b, parent)));
        if top && path.file_name().is_none_or(|n| is_common(&n.to_string_lossy())) {
            return false;
        }
        !passes_through_a_link(path)
    }

    /// Nằm trong một chỗ quen thuộc của ứng dụng.
    pub fn is_usual(&self, path: &Path) -> bool {
        self.bases.iter().any(|b| within(path, b) && !same(path, b))
    }
}

/// Đường dẫn đầy đủ trên một ổ có chữ cái, không có "..", và không phải gốc của ổ.
fn is_plain(path: &Path) -> bool {
    let mut parts = path.components();
    let drive = matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_)));
    drive && parts.next() == Some(Component::RootDir) && path.components().count() > 2 && path.components().skip(2).all(|c| matches!(c, Component::Normal(_)))
}

/// Liên kết có thể dẫn việc xoá sang chỗ khác.
fn passes_through_a_link(path: &Path) -> bool {
    path.ancestors().any(|p| p.symlink_metadata().is_ok_and(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x400 != 0 && p.parent().is_some()
    }))
}

/// Gộp cả "\\.\\" và dấu gạch thừa, không thì "X\\." trông như một thư mục khác với "X".
fn folded(path: &Path) -> String {
    path.components().collect::<PathBuf>().to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

pub fn same(a: &Path, b: &Path) -> bool {
    folded(a) == folded(b)
}

/// `path` là `folder` hoặc nằm bên trong nó.
pub fn within(path: &Path, folder: &Path) -> bool {
    let (path, folder) = (folded(path), folded(folder));
    path == folder || path.strip_prefix(&folder).is_some_and(|rest| rest.starts_with('\\'))
}

pub fn is_common(name: &str) -> bool {
    let name = plain_name(name);
    name.chars().filter(|c| c.is_alphanumeric()).count() < 3 || COMMON.contains(&name.as_str())
}

/// Tên ứng dụng để so với tên thư mục: bỏ số phiên bản, "(64-bit)" và những chữ của bộ cài.
pub fn plain_name(name: &str) -> String {
    let name: String = name.nfc().collect::<String>().to_lowercase();
    // Phần trong ngoặc chỉ nói về bản 32/64 bit, ngôn ngữ hay người dùng.
    let mut open = 0;
    let name: String = name.chars().filter(|c| {
        open += i32::from(matches!(c, '(' | '['));
        let keep = open == 0;
        open -= i32::from(matches!(c, ')' | ']') && open > 0);
        keep
    }).collect();
    let is_version = |word: &str| {
        let word = word.trim_start_matches('v');
        word.contains('.') && word.starts_with(|c: char| c.is_ascii_digit()) && word.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+'))
    };
    let skip = ["version", "release", "x64", "x86", "64-bit", "32-bit", "64bit", "32bit", "win64", "win32", "-", "–"];
    let words: Vec<&str> = name.split_whitespace().filter(|w| !is_version(w) && !skip.contains(w)).collect();
    words.join(" ").trim_matches(|c: char| !c.is_alphanumeric() && c != '+' && c != '#').to_owned()
}

/// Cùng tên, không kể khoảng trắng và dấu nối: "Air Explorer" với thư mục "AirExplorer".
pub fn same_name(folder: &str, program: &str) -> bool {
    let tight = |text: &str| plain_name(text).chars().filter(|c| c.is_alphanumeric() || *c == '+' || *c == '#').collect::<String>();
    let (folder, program) = (tight(folder), tight(program));
    !program.is_empty() && folder == program
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trùng với biến môi trường khi không ai sửa nó.
    #[test]
    fn places_come_from_windows() {
        for name in ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramData", "PUBLIC", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            assert_eq!(variable(name), std::env::var_os(name).map(PathBuf::from), "{name}");
        }
    }

    #[test]
    fn names_without_versions() {
        for (given, plain) in [("Audacity 3.7.9", "audacity"), ("7-Zip 26.02 (x64)", "7-zip"), ("Notepad++ (64-bit x64)", "notepad++"), ("WizTree v4.32", "wiztree"), ("FL Cloud Plugins version 1.9.6", "fl cloud plugins"), ("PuTTY release 0.83 (64-bit)", "putty"), ("FL Studio 2025", "fl studio 2025"), ("Ứng dụng (a", "ứng dụng")] {
            assert_eq!(plain_name(given), plain);
        }
        assert!(same_name("AirExplorer", "Air Explorer") && same_name("Notepad++", "Notepad++ (64-bit x64)"));
        assert!(!same_name("Notepad", "Notepad++") && !same_name("Zalo PC", "Zalo") && !same_name("", "") && !same_name("x", "1.0"));
        assert!(is_common("Microsoft") && is_common("ab") && !is_common("Zalo"));
    }

    #[test]
    fn places_that_are_never_cleaned() {
        let places = Places::of_this_computer();
        let var = |name: &str| std::env::var(name).unwrap();
        let (files, local, profile, windows) = (var("ProgramFiles"), var("LOCALAPPDATA"), var("USERPROFILE"), var("SystemRoot"));
        let closed = [
            r"C:\".to_owned(), r"C:".into(), "".into(), r"Program Files\X".into(), r"\\may\chung\X".into(), r"\\?\C:\X".into(),
            files.clone(), format!(r"{files}\"), files.to_uppercase(), format!(r"{files}\Common Files"), format!(r"{files}\Common Files\X"), format!(r"{files}\Microsoft"), format!(r"{files}\Google"),
            format!(r"{files}\X\..\..\Windows"), windows.clone(), format!(r"{windows}\FP_CLOCK"), profile.clone(), format!(r"{profile}\AppData"), format!(r"{profile}\Documents\X"),
            r"C:\Users".into(), r"C:\Users\Public\Documents\".into(), local.clone(), format!(r"{local}\Temp\"), format!(r"{local}\Temp\X"), format!(r"{local}\Microsoft\X"), format!(r"{local}\Programs"), format!(r"{local}\FileConverterRust"),
        ];
        for path in closed {
            assert!(!places.allows(Path::new(&path)), "{path}");
        }
        for path in [format!(r"{files}\7-Zip"), format!(r"{files}\7-Zip\"), format!(r"{files}\VideoLAN\VLC"), format!(r"{local}\Programs\Zalo"), format!(r"{local}\CapCut"), r"C:\xampp".into()] {
            assert!(places.allows(Path::new(&path)), "{path}");
        }
        assert!(places.is_usual(Path::new(&format!(r"{files}\7-Zip"))) && !places.is_usual(Path::new(r"C:\xampp")));
    }

    #[test]
    fn links_are_refused() {
        let folder = tempfile::tempdir_in(std::env::var("ProgramData").unwrap()).unwrap();
        let (real, link) = (folder.path().join("thật"), folder.path().join("nối"));
        std::fs::create_dir(&real).unwrap();
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&real).output().unwrap().status.success());
        let places = Places::of_this_computer();
        assert!(places.allows(&real));
        assert!(!places.allows(&link) && !places.allows(&link.join("trong")));
    }

    #[test]
    fn inside_means_the_whole_name() {
        assert!(within(Path::new(r"C:\A\B"), Path::new(r"c:\a\")) && within(Path::new("C:/a"), Path::new(r"C:\A")));
        assert!(within(Path::new(r"C:\A\B"), Path::new(r"C:\A\.")) && same(Path::new(r"C:\A\\B\."), Path::new(r"c:\a\b")));
        assert!(!within(Path::new(r"C:\AB"), Path::new(r"C:\A")) && !within(Path::new(r"C:\A"), Path::new(r"C:\A\B")));
    }
}
