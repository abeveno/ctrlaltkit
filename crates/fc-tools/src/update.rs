//! Hỏi GitHub xem có bản mới không, và tự cập nhật. Chỉ gửi đi yêu cầu GET, không kèm thông tin nào của máy.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail, ensure};
use fc_capture::tr;
use serde::{Deserialize, Serialize};

use crate::{Control, components, download};

const LATEST: &str = "https://api.github.com/repos/abeveno/ctrlaltkit/releases/latest";
const RELEASES: &str = "https://github.com/abeveno/ctrlaltkit/releases";
const DAY: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    pub fn current() -> Version {
        // Biến này chỉ đặt khi dựng bản thử của chính phần cập nhật.
        Version::parse(option_env!("CTRLALTKIT_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))).expect("số phiên bản hợp lệ")
    }

    /// `v0.7.0` hoặc `0.7.0`; dạng khác (bản thử...) thì bỏ qua.
    pub fn parse(text: &str) -> Option<Version> {
        let mut parts = text.trim().trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
        let version = Version(parts.next()??, parts.next()??, parts.next()??);
        parts.next().is_none().then_some(version)
    }

    /// Trang tải về, tự dựng từ số phiên bản để không mở địa chỉ lạ.
    pub fn page(self) -> String {
        format!("{RELEASES}/tag/v{self}")
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// Kết quả lần hỏi gần nhất, lưu cạnh file thiết lập.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct State {
    /// Giây tính từ 1970.
    checked: u64,
    latest: Option<Version>,
    /// Bản mà người dùng không muốn nhắc nữa.
    skipped: Option<Version>,
}

impl State {
    fn path() -> Option<PathBuf> {
        Some(fc_model::settings::user_settings_path()?.with_file_name("Update.json"))
    }

    fn load() -> State {
        State::path().and_then(|p| std::fs::read(p).ok()).and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()
    }

    fn save(&self) {
        let Some(path) = State::path() else { return };
        if let (Some(folder), Ok(text)) = (path.parent(), serde_json::to_vec(self)) {
            let _ = std::fs::create_dir_all(folder);
            let _ = std::fs::write(path, text);
        }
    }

    fn is_due(&self, now: u64) -> bool {
        // Đồng hồ bị chỉnh lùi thì cũng hỏi lại.
        now < self.checked || now - self.checked >= DAY.as_secs()
    }

    fn news(&self, current: Version) -> Option<Version> {
        self.latest.filter(|v| *v > current && self.skipped != Some(*v))
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    /// `sha256:...`, do GitHub tự tính khi file được đưa lên.
    #[serde(default)]
    digest: Option<String>,
}

/// Bản đang chạy được cài theo cách nào.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Copy {
    Installed,
    Portable,
}

impl Copy {
    /// `None` với bản tự dựng từ mã nguồn hay bản macOS: chỉ mở trang tải về.
    pub fn of(folder: &Path) -> Option<Copy> {
        if !cfg!(windows) {
            None
        } else if folder.join(fc_model::settings::PORTABLE_MARKER).is_file() {
            Some(Copy::Portable)
        } else {
            folder.join("Uninstall.exe").is_file().then_some(Copy::Installed)
        }
    }

    pub fn current() -> Option<Copy> {
        Copy::of(std::env::current_exe().ok()?.parent()?)
    }

    fn file(self, version: Version) -> String {
        format!("CtrlAltKit-{version}-{}", if self == Copy::Installed { "setup.exe" } else { "portable.zip" })
    }
}

/// Cỡ và mã kiểm tra của file cần tải, lấy từ trả lời của GitHub.
fn find_asset(release: &Release, version: Version, copy: Copy) -> Result<(u64, String)> {
    let page = || tr("This version cannot be installed automatically. Use the download page.", "Bản này chưa tự cài được. Hãy dùng trang tải về.");
    ensure!(Version::parse(&release.tag_name) == Some(version), page());
    let name = copy.file(version);
    let asset = release.assets.iter().find(|a| a.name == name).with_context(page)?;
    let digest = asset.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()));
    ensure!(asset.size > 0 && asset.size < 1 << 30, page());
    Ok((asset.size, digest.with_context(page)?.to_lowercase()))
}

/// Tải bộ cài hoặc bản portable của `version` vào `folder` và đối chiếu SHA-256. Trả về file đã kiểm tra.
pub fn fetch(version: Version, copy: Copy, folder: &Path, control: &Control) -> Result<PathBuf> {
    let release: Release = serde_json::from_slice(&download::fetch(LATEST, 1 << 20)?)?;
    let (size, sha256) = find_asset(&release, version, copy)?;
    std::fs::create_dir_all(folder)?;
    let name = copy.file(version);
    let (partial, file) = (folder.join(format!("{name}.part")), folder.join(&name));
    // Địa chỉ tự dựng, không lấy từ trả lời của máy chủ.
    let mut done = 0;
    download::download(&format!("{RELEASES}/download/v{version}/{name}"), &partial, size, control, |count| {
        done += count;
        control.set_progress((done as f64 / size as f64).min(1.0));
    })?;
    if !components::is_intact(&partial, &sha256, control)? {
        let _ = std::fs::remove_file(&partial);
        bail!(tr("The downloaded file is damaged. Nothing was changed; try again.", "File tải về bị hỏng. Chưa thay đổi gì; hãy thử lại."));
    }
    std::fs::rename(&partial, &file)?;
    Ok(file)
}

/// Các file của bản portable. Zip có gì khác thì bỏ qua; `portable.txt` giữ nguyên vì là của người dùng.
const FILES: &[&str] = &["CtrlAltKit.exe", "FileConverterShell.dll", "FileConverterMenu.msix", "ffmpeg.exe", "LICENSE.md", "ffmpeg-LICENSE.txt", "ffmpeg-README.txt"];
const OLD: &str = "before-update";

fn aside(path: &Path, number: u32) -> PathBuf {
    path.with_file_name(format!("{}.{number}.{OLD}", crate::output::name(path)))
}

/// Thay các file của bản portable trong `folder` bằng bản trong `zip`. Hỏng giữa chừng thì trả lại như cũ.
///
/// File exe và DLL đang chạy không ghi đè được nhưng đổi tên được, nên bản cũ được dời sang tên khác rồi dọn sau.
pub fn replace_portable(zip: &Path, folder: &Path) -> Result<()> {
    let fresh = folder.join(format!(".ctrlaltkit-update-{}", std::process::id()));
    std::fs::create_dir_all(&fresh).with_context(|| format!("{} {}", tr("Cannot write to", "Không ghi được vào"), folder.display()))?;
    let result = unpack(zip, &fresh).and_then(|names| swap(&fresh, folder, &names));
    let _ = std::fs::remove_dir_all(&fresh);
    clean(folder);
    result
}

fn unpack(zip: &Path, into: &Path) -> Result<Vec<&'static str>> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(zip)?)?;
    let mut names = Vec::new();
    for name in FILES {
        let Ok(mut file) = archive.by_name(&format!("CtrlAltKit/{name}")) else { continue };
        std::io::copy(&mut file, &mut std::fs::File::create(into.join(name))?)?;
        names.push(*name);
    }
    ensure!(names.contains(&FILES[0]), "the archive does not contain {}", FILES[0]);
    Ok(names)
}

fn swap(fresh: &Path, folder: &Path, names: &[&str]) -> Result<()> {
    // (chỗ thật, bản cũ đã dời đi nếu có, đã đặt bản mới vào chưa)
    let mut moved: Vec<(PathBuf, Option<PathBuf>, bool)> = Vec::new();
    let mut work = || -> Result<()> {
        for name in names {
            let target = folder.join(name);
            let old = if target.exists() {
                let free = (1..1000).map(|n| aside(&target, n)).find(|p| !p.exists()).context("too many old files")?;
                std::fs::rename(&target, &free).with_context(|| format!("{} {}", tr("Cannot replace", "Không thay được"), target.display()))?;
                Some(free)
            } else {
                None
            };
            moved.push((target.clone(), old, false));
            std::fs::rename(fresh.join(name), &target).with_context(|| format!("{} {}", tr("Cannot replace", "Không thay được"), target.display()))?;
            if let Some(last) = moved.last_mut() {
                last.2 = true;
            }
        }
        Ok(())
    };
    let result = work();
    if result.is_err() {
        for (target, old, placed) in moved.into_iter().rev() {
            if placed {
                let _ = std::fs::remove_file(&target);
            }
            if let Some(old) = old {
                let _ = std::fs::rename(old, &target);
            }
        }
    }
    result
}

/// Xoá các file của bản trước. File còn đang chạy thì để lần sau.
pub fn clean(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(&format!(".{OLD}")) && FILES.iter().any(|f| name.starts_with(f)) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Hỏi ngay, bất kể lần trước là khi nào. Trả về bản mới nhất đã phát hành.
pub fn check() -> Result<Version> {
    let release: Release = serde_json::from_slice(&download::fetch(LATEST, 1 << 20)?)?;
    let latest = Version::parse(&release.tag_name).with_context(|| format!("unknown version {}", release.tag_name))?;
    State { checked: now(), latest: Some(latest), ..State::load() }.save();
    Ok(latest)
}

/// Bản mới cần báo, nếu có. Mỗi ngày chỉ hỏi máy chủ một lần; không có mạng thì im lặng và thử lại hôm sau.
pub fn news() -> Option<Version> {
    let state = State::load();
    if state.is_due(now()) && check().is_err() {
        State { checked: now(), ..state }.save();
    }
    State::load().news(Version::current())
}

/// Không nhắc bản này nữa.
pub fn skip(version: Version) {
    State { skipped: Some(version), ..State::load() }.save();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(Version::parse("v0.10.2"), Some(Version(0, 10, 2)));
        assert!(Version::parse("0.10.0") > Version::parse("0.9.9"));
        for bad in ["", "v1", "1.2", "1.2.3.4", "1.2.3-beta", "../../x"] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        assert_eq!(Version(0, 7, 1).page(), "https://github.com/abeveno/ctrlaltkit/releases/tag/v0.7.1");
    }

    #[test]
    fn only_newer_and_not_skipped() {
        let current = Version(0, 7, 0);
        let state = |latest, skipped| State { checked: 0, latest, skipped };
        assert_eq!(state(None, None).news(current), None);
        assert_eq!(state(Some(Version(0, 6, 0)), None).news(current), None);
        assert_eq!(state(Some(current), None).news(current), None);
        assert_eq!(state(Some(Version(0, 8, 0)), None).news(current), Some(Version(0, 8, 0)));
        assert_eq!(state(Some(Version(0, 8, 0)), Some(Version(0, 8, 0))).news(current), None);
        assert_eq!(state(Some(Version(0, 8, 1)), Some(Version(0, 8, 0))).news(current), Some(Version(0, 8, 1)));
    }

    #[test]
    fn assets_must_be_complete() {
        let version = Version(0, 16, 0);
        let hash = "AB".repeat(32);
        let release = |digest: &str| -> Release {
            serde_json::from_str(&format!(r#"{{"tag_name":"v0.16.0","assets":[{{"name":"x","size":1}},{{"name":"CtrlAltKit-0.16.0-setup.exe","size":5,"digest":{digest}}}]}}"#)).unwrap()
        };
        let good = release(&format!("\"sha256:{hash}\""));
        assert_eq!(find_asset(&good, version, Copy::Installed).unwrap(), (5, hash.to_lowercase()));
        // Thiếu file, khác phiên bản, hay không có mã kiểm tra thì không tự cài.
        assert!(find_asset(&good, version, Copy::Portable).is_err());
        assert!(find_asset(&good, Version(0, 17, 0), Copy::Installed).is_err());
        for bad in ["null", "\"sha256:12\"", "\"md5:ab\""] {
            assert!(find_asset(&release(bad), version, Copy::Installed).is_err(), "{bad}");
        }
    }

    fn write_zip(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, text) in files {
            zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn portable_files_are_replaced() {
        let place = tempfile::tempdir().unwrap();
        let (folder, zip) = (place.path().join("app"), place.path().join("new.zip"));
        std::fs::create_dir(&folder).unwrap();
        let write = |name: &str, text: &str| std::fs::write(folder.join(name), text).unwrap();
        let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        write("CtrlAltKit.exe", "old");
        write("ffmpeg.exe", "old");
        write("portable.txt", "mine");
        write("Settings.user.xml", "mine");
        write_zip(&zip, &[("CtrlAltKit/CtrlAltKit.exe", "new"), ("CtrlAltKit/ffmpeg.exe", "new"), ("CtrlAltKit/LICENSE.md", "new"), ("CtrlAltKit/portable.txt", "theirs"), ("../evil.exe", "x")]);
        replace_portable(&zip, &folder).unwrap();
        assert_eq!([read("CtrlAltKit.exe"), read("ffmpeg.exe"), read("LICENSE.md")], ["new", "new", "new"]);
        assert_eq!([read("portable.txt"), read("Settings.user.xml")], ["mine", "mine"]);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 5);
        assert_eq!(std::fs::read_dir(place.path()).unwrap().count(), 2);

        // Zip không có chương trình thì không đụng vào gì.
        write_zip(&zip, &[("CtrlAltKit/ffmpeg.exe", "newer")]);
        assert!(replace_portable(&zip, &folder).is_err());
        assert_eq!(read("ffmpeg.exe"), "new");
    }

    #[test]
    fn a_failed_update_is_undone() {
        let place = tempfile::tempdir().unwrap();
        let (fresh, folder) = (place.path().join("fresh"), place.path().join("app"));
        std::fs::create_dir(&fresh).unwrap();
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("CtrlAltKit.exe"), "old").unwrap();
        std::fs::write(folder.join("ffmpeg.exe"), "old").unwrap();
        std::fs::write(fresh.join("CtrlAltKit.exe"), "new").unwrap();
        // Thiếu ffmpeg.exe trong bản mới: bước thứ hai hỏng.
        assert!(swap(&fresh, &folder, &["CtrlAltKit.exe", "ffmpeg.exe"]).is_err());
        for name in ["CtrlAltKit.exe", "ffmpeg.exe"] {
            assert_eq!(std::fs::read_to_string(folder.join(name)).unwrap(), "old", "{name}");
        }
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    }

    #[test]
    fn once_a_day() {
        let state = State { checked: 1_000_000, ..State::default() };
        assert!(!state.is_due(1_000_000 + 3600));
        assert!(state.is_due(1_000_000 + 24 * 3600));
        assert!(state.is_due(5));
    }
}
