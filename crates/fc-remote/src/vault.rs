//! Kho tài khoản. Cả danh sách được mã hoá thành một khối (XChaCha20-Poly1305), kể cả địa chỉ và tên đăng nhập.
//!
//! Chìa khoá ngẫu nhiên 32 byte được Windows (DPAPI) hay Keychain của macOS giữ, hoặc, khi người dùng đặt mật khẩu chính,
//! được khoá bằng mật khẩu đó qua Argon2id. Không có bản nào không mã hoá được ghi ra đĩa.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chacha20poly1305::aead::{Aead, KeyInit, OsRng, Payload, rand_core::RngCore};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use fc_model::lang::tr;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::{Server, guard};

type Secret = Zeroizing<[u8; 32]>;

const KEY: &[u8] = b"key";
const DATA: &[u8] = b"servers";

/// Cách giữ chìa khoá.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum Lock {
    Computer(String),
    Password { salt: String, memory: u32, passes: u32, key: String },
}

#[derive(Clone, Serialize, Deserialize)]
struct Sealed {
    version: u32,
    lock: Lock,
    data: String,
}

pub struct Vault {
    path: PathBuf,
    /// Trống khi còn khoá bằng mật khẩu chính.
    key: Option<Secret>,
    lock: Option<Lock>,
    servers: Vec<Server>,
}

fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

fn seal(key: &Secret, data: &[u8], about: &[u8]) -> Result<String> {
    let nonce = random::<24>();
    let sealed = XChaCha20Poly1305::new(key.as_slice().into()).encrypt(XNonce::from_slice(&nonce), Payload { msg: data, aad: about });
    let sealed = sealed.map_err(|_| anyhow::anyhow!("encryption"))?;
    Ok(STANDARD.encode([&nonce[..], &sealed].concat()))
}

fn unseal(key: &Secret, text: &str, about: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let bytes = STANDARD.decode(text)?;
    let (nonce, sealed) = bytes.split_at_checked(24).context("short")?;
    let data = XChaCha20Poly1305::new(key.as_slice().into()).decrypt(XNonce::from_slice(nonce), Payload { msg: sealed, aad: about });
    Ok(Zeroizing::new(data.map_err(|_| anyhow::anyhow!("decryption"))?))
}

fn from_password(password: &str, salt: &[u8], memory: u32, passes: u32) -> Result<Secret> {
    let parameters = argon2::Params::new(memory, passes, 1, Some(32)).map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut key = Zeroizing::new([0; 32]);
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, parameters);
    argon.hash_password_into(password.as_bytes(), salt, key.as_mut_slice()).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(key)
}

fn array(bytes: &[u8]) -> Result<Secret> {
    Ok(Zeroizing::new(bytes.try_into().context("key length")?))
}

fn read(path: &Path) -> Result<Option<Sealed>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| path.display().to_string()),
    };
    let sealed: Sealed = serde_json::from_str(&text).ok().with_context(damaged)?;
    if sealed.version != 1 {
        bail!("{}", tr("The saved accounts were written by a newer version.", "Kho tài khoản do một phiên bản mới hơn ghi ra."));
    }
    Ok(Some(sealed))
}

fn damaged() -> &'static str {
    tr("The saved accounts file is damaged.", "File kho tài khoản bị hỏng.")
}

impl Vault {
    pub fn open(path: &Path) -> Result<Vault> {
        let mut vault = Vault { path: path.to_owned(), key: None, lock: None, servers: Vec::new() };
        match read(path)? {
            None => vault.key = Some(Zeroizing::new(random())),
            Some(sealed) => {
                if let Lock::Computer(key) = &sealed.lock {
                    let key = array(&Zeroizing::new(guard::unprotect(&STANDARD.decode(key)?)?))?;
                    vault.servers = servers(&key, &sealed.data)?;
                    vault.key = Some(key);
                }
                vault.lock = Some(sealed.lock);
            }
        }
        Ok(vault)
    }

    pub fn is_locked(&self) -> bool {
        self.key.is_none()
    }

    pub fn has_password(&self) -> bool {
        matches!(self.lock, Some(Lock::Password { .. }))
    }

    /// Mở bằng mật khẩu chính; mất chừng nửa giây, cố ý để không dò nhanh được.
    pub fn unlock(&mut self, password: &str) -> Result<()> {
        let Some(sealed) = read(&self.path)? else { return Ok(()) };
        let Lock::Password { salt, memory, passes, key } = &sealed.lock else {
            *self = Vault::open(&self.path)?;
            return Ok(());
        };
        // File có thể bị sửa: không để nó bắt ta dùng hết bộ nhớ.
        if *memory > 1 << 20 || *passes > 64 {
            bail!("{}", damaged());
        }
        let outer = from_password(password, &STANDARD.decode(salt)?, *memory, *passes)?;
        let key = unseal(&outer, key, KEY).ok().with_context(|| tr("Wrong master password.", "Sai mật khẩu chính."))?;
        let key = array(&key)?;
        self.servers = servers(&key, &sealed.data)?;
        self.key = Some(key);
        self.lock = Some(sealed.lock);
        Ok(())
    }

    pub fn servers(&self) -> &[Server] {
        &self.servers
    }

    pub fn find(&self, id: &str) -> Option<&Server> {
        self.servers.iter().find(|s| s.id == id)
    }

    /// Đọc lại những gì cửa sổ khác vừa ghi.
    pub fn refresh(&mut self) -> Result<()> {
        let (Some(key), Some(sealed)) = (&self.key, read(&self.path)?) else { return Ok(()) };
        if self.lock.as_ref() != Some(&sealed.lock) {
            *self = Vault::open(&self.path)?;
        } else {
            self.servers = servers(key, &sealed.data)?;
        }
        if self.is_locked() {
            bail!("{}", tr("The saved accounts are locked.", "Kho tài khoản đang khoá."));
        }
        Ok(())
    }

    /// Sửa danh sách rồi ghi ngay, trên bản mới nhất.
    pub fn change(&mut self, change: impl FnOnce(&mut Vec<Server>)) -> Result<()> {
        self.refresh()?;
        let mut servers = self.servers.clone();
        change(&mut servers);
        for server in &mut servers {
            if server.id.is_empty() {
                server.id = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(random::<9>());
            }
        }
        self.write(servers)
    }

    /// Đặt, đổi hay bỏ (`None`) mật khẩu chính. Chìa khoá được thay mới luôn.
    pub fn set_password(&mut self, password: Option<&str>) -> Result<()> {
        self.refresh()?;
        let key = Zeroizing::new(random());
        let lock = match password {
            None => Lock::Computer(STANDARD.encode(guard::protect(key.as_slice())?)),
            Some(password) => {
                let (salt, memory, passes) = (random::<16>(), 64 * 1024, 3);
                let outer = from_password(password, &salt, memory, passes)?;
                Lock::Password { salt: STANDARD.encode(salt), memory, passes, key: seal(&outer, key.as_slice(), KEY)? }
            }
        };
        let old = (self.key.replace(key), self.lock.replace(lock));
        let result = self.write(self.servers.clone());
        if result.is_err() {
            (self.key, self.lock) = old;
        }
        result
    }

    fn write(&mut self, servers: Vec<Server>) -> Result<()> {
        let key = self.key.as_ref().with_context(|| tr("The saved accounts are locked.", "Kho tài khoản đang khoá."))?;
        let lock = match &self.lock {
            Some(lock) => lock.clone(),
            None => Lock::Computer(STANDARD.encode(guard::protect(key.as_slice())?)),
        };
        let plain = Zeroizing::new(serde_json::to_vec(&servers)?);
        let sealed = Sealed { version: 1, lock, data: seal(key, &plain, DATA)? };
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        // Ghi ra tên tạm rồi mới thay, kẻo mất điện giữa chừng là mất hết tài khoản.
        let draft = self.path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&draft, serde_json::to_vec_pretty(&sealed)?)?;
        if let Err(error) = std::fs::rename(&draft, &self.path) {
            let _ = std::fs::remove_file(&draft);
            return Err(error.into());
        }
        self.lock = Some(sealed.lock);
        self.servers = servers;
        Ok(())
    }
}

fn servers(key: &Secret, data: &str) -> Result<Vec<Server>> {
    let plain = unseal(key, data, DATA).ok().with_context(damaged)?;
    serde_json::from_slice(&plain).ok().with_context(damaged)
}
