//! Hỏi GitHub xem có bản mới không. Chỉ gửi đi một yêu cầu GET, không kèm thông tin nào của máy.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::download;

const LATEST: &str = "https://api.github.com/repos/abeveno/ctrlaltkit/releases/latest";
const RELEASES: &str = "https://github.com/abeveno/ctrlaltkit/releases";
const DAY: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Version(pub u32, pub u32, pub u32);

impl Version {
    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("số phiên bản hợp lệ")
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
    fn once_a_day() {
        let state = State { checked: 1_000_000, ..State::default() };
        assert!(!state.is_due(1_000_000 + 3600));
        assert!(state.is_due(1_000_000 + 24 * 3600));
        assert!(state.is_due(5));
    }
}
