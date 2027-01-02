//! Các cấu hình đã lưu. Cả file được Windows mã hoá theo tài khoản người dùng, vì trong đó có khoá và mật khẩu.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use fc_model::lang::tr;
use serde::{Deserialize, Serialize};

use crate::plan::{Engine, Plan};
use crate::surfshark::Protocol;
use crate::{ovpn, wireguard};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Kind {
    OpenVpn,
    WireGuard,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub text: String,
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub key_password: String,
    /// Máy chủ cũ: cho phép kiểu mã hoá cũ.
    #[serde(default)]
    pub old: bool,
}

/// Tài khoản Surfshark dùng cho cài đặt thủ công, không phải tài khoản đăng nhập trang web.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Surfshark {
    pub user: String,
    pub password: String,
    pub private_key: String,
    /// Người dùng đã đăng ký khoá công khai trên trang của Surfshark.
    pub registered: bool,
    pub protocol: Protocol,
    pub favourites: Vec<String>,
    pub last: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    pub profiles: Vec<Profile>,
    pub surfshark: Surfshark,
    pub protect: bool,
    pub local: bool,
}

impl Default for Store {
    fn default() -> Store {
        Store { profiles: Vec::new(), surfshark: Surfshark::default(), protect: false, local: true }
    }
}

pub fn path() -> Option<PathBuf> {
    Some(fc_model::settings::user_settings_path()?.with_file_name("Vpn.json"))
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    version: u32,
    data: String,
}

impl Store {
    pub fn load(path: &Path) -> Result<Store> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Store::default()),
            Err(error) => return Err(error.into()),
        };
        let damaged = || tr("The file with the VPN profiles is damaged.", "File chứa các cấu hình VPN bị hỏng.");
        let sealed: Sealed = serde_json::from_str(&text).ok().with_context(damaged)?;
        let plain = fc_remote::guard::unprotect(&STANDARD.decode(sealed.data).ok().with_context(damaged)?)?;
        serde_json::from_slice(&plain).ok().with_context(damaged)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let data = STANDARD.encode(fc_remote::guard::protect(&serde_json::to_vec(self)?)?);
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        let draft = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&draft, serde_json::to_vec(&Sealed { version: 1, data })?)?;
        std::fs::rename(&draft, path)?;
        Ok(())
    }

    pub fn new_id() -> Result<String> {
        let mut bytes = [0; 9];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes))
    }
}

/// Đọc một file .ovpn hoặc .conf. Kèm tên các dòng đã bỏ.
pub fn import(path: &Path) -> Result<(Profile, Vec<String>)> {
    let size = path.metadata()?.len();
    anyhow::ensure!(size < 4 << 20, "{}", tr("This file is too large to be a VPN profile.", "File này quá lớn, không phải cấu hình VPN."));
    let text = String::from_utf8_lossy(&std::fs::read(path)?).into_owned();
    let name = path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut profile = Profile { id: Store::new_id()?, name, kind: Kind::OpenVpn, text: String::new(), user: String::new(), password: String::new(), key_password: String::new(), old: false };
    if text.lines().any(|l| l.trim().eq_ignore_ascii_case("[interface]")) {
        let found = wireguard::read(&text)?;
        profile.kind = Kind::WireGuard;
        profile.text = found.text(true);
        return Ok((profile, found.dropped));
    }
    let found = ovpn::read(&text, path.parent())?;
    profile.text = found.text();
    if let Some((user, password)) = &found.login {
        (profile.user, profile.password) = (user.clone(), password.clone());
    }
    Ok((profile, found.dropped))
}

impl Profile {
    pub fn servers(&self) -> Vec<String> {
        match self.kind {
            Kind::OpenVpn => ovpn::read(&self.text, None).map(|o| o.remotes()).unwrap_or_default(),
            Kind::WireGuard => wireguard::read(&self.text).map(|w| w.peers.into_iter().filter_map(|p| p.endpoint).collect()).unwrap_or_default(),
        }
    }

    pub fn plan(&self, store: &Store) -> Result<Plan> {
        let engine = match self.kind {
            Kind::WireGuard => Engine::WireGuard { text: self.text.clone() },
            Kind::OpenVpn => {
                let mut found = ovpn::read(&self.text, None)?;
                if self.old { found.allow_old_cipher() } else { found.modernize() }
                Engine::OpenVpn { text: found.text(), user: self.user.clone(), password: self.password.clone(), key_password: self.key_password.clone() }
            }
        };
        Ok(Plan { id: self.id.clone(), name: self.name.clone(), engine, protect: store.protect, local: store.local })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_are_not_readable_on_disk() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Vpn.json");
        assert_eq!(Store::load(&path).unwrap(), Store::default());
        let source = folder.path().join("Nhà.ovpn");
        std::fs::write(&source, "client\nremote vpn.example 1194\nup x\n<auth-user-pass>\nann\nsecret-word\n</auth-user-pass>\n").unwrap();
        let (profile, dropped) = import(&source).unwrap();
        assert_eq!((profile.name.as_str(), profile.user.as_str(), dropped), ("Nhà", "ann", vec!["up".to_owned()]));
        let store = Store { profiles: vec![profile], ..Store::default() };
        store.save(&path).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("secret-word") && !raw.contains("vpn.example") && !raw.contains("ann"));
        assert_eq!(Store::load(&path).unwrap(), store);
        let plan = store.profiles[0].plan(&store).unwrap();
        assert!(matches!(&plan.engine, Engine::OpenVpn { text, password, .. } if password == "secret-word" && !text.contains("secret-word")));
        std::fs::write(&path, "{}").unwrap();
        assert!(Store::load(&path).is_err());
    }
}
