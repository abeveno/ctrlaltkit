//! Giữ chìa khoá của kho tài khoản bằng chính hệ điều hành, để file chép sang máy hay tài khoản khác không đọc được.

use anyhow::Result;

#[cfg(windows)]
mod system {
    use anyhow::Result;
    use fc_model::lang::tr;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData};
    use windows::core::PCWSTR;

    /// Chương trình khác gọi DPAPI mà không biết phần này thì không mở được.
    const EXTRA: &[u8] = b"Ctrl-Alt-Kit servers 1";

    fn blob(data: &[u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        // SAFETY: Windows vừa cấp vùng nhớ này, đúng độ dài ghi kèm, và giao cho ta giải phóng.
        unsafe {
            let data = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            std::ptr::write_bytes(out.pbData, 0, out.cbData as usize);
            LocalFree(Some(HLOCAL(out.pbData.cast())));
            data
        }
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: hai vùng dữ liệu vào còn sống suốt lời gọi, `out` nhận vùng nhớ mới.
        unsafe { CryptProtectData(&blob(data), PCWSTR::null(), Some(&blob(EXTRA)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)? };
        Ok(take(out))
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: như trên.
        let result = unsafe { CryptUnprotectData(&blob(data), None, Some(&blob(EXTRA)), None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out) };
        result.map_err(|_| anyhow::anyhow!("{}", tr("The saved accounts belong to another Windows account or computer and cannot be opened here.", "Kho tài khoản này thuộc về tài khoản Windows hay máy khác nên không mở được ở đây.")))?;
        Ok(take(out))
    }
}

#[cfg(target_os = "macos")]
mod system {
    use anyhow::{Context, Result};
    use fc_model::lang::tr;
    use security_framework::passwords::{get_generic_password, set_generic_password};

    const SERVICE: &str = "Ctrl-Alt-Kit servers";

    /// Chìa khoá nằm trong Keychain; file chỉ giữ tên của nó.
    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        let name = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &sha2::Digest::finalize(<sha2::Sha256 as sha2::Digest>::new_with_prefix(data))[..12]);
        set_generic_password(SERVICE, &name, data)?;
        Ok(name.into_bytes())
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
        let name = std::str::from_utf8(data)?;
        get_generic_password(SERVICE, name).context(tr("The key of the saved accounts is not in the Keychain of this Mac.", "Chìa khoá của kho tài khoản không có trong Keychain của máy này."))
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use std::collections::HashMap;

    use anyhow::{Context, Result};
    use fc_model::lang::tr;
    use secret_service::EncryptionType;
    use secret_service::blocking::SecretService;

    const SERVICE: &str = "Ctrl-Alt-Kit servers";

    fn open() -> Result<SecretService<'static>> {
        SecretService::connect(EncryptionType::Dh).context(tr("No password store (KWallet or GNOME Keyring) is running. Set a master password for the saved accounts instead.", "Máy không có kho mật khẩu (KWallet hoặc GNOME Keyring) nào đang chạy. Hãy đặt mật khẩu chung cho kho tài khoản."))
    }

    /// Chìa khoá nằm trong KWallet hoặc GNOME Keyring; file chỉ giữ tên của nó.
    pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
        let name = base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, &sha2::Digest::finalize(<sha2::Sha256 as sha2::Digest>::new_with_prefix(data))[..12]);
        let service = open()?;
        let store = service.get_default_collection()?;
        store.ensure_unlocked()?;
        store.create_item(SERVICE, HashMap::from([("service", SERVICE), ("name", name.as_str())]), data, true, "application/octet-stream")?;
        Ok(name.into_bytes())
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
        let missing = || tr("The key of the saved accounts is not in the password store of this computer.", "Chìa khoá của kho tài khoản không có trong kho mật khẩu của máy này.");
        let service = open()?;
        let found = service.search_items(HashMap::from([("service", SERVICE), ("name", std::str::from_utf8(data)?)]))?;
        let item = found.unlocked.first().or(found.locked.first()).with_context(missing)?;
        item.ensure_unlocked()?;
        item.get_secret().context(missing())
    }
}

pub fn protect(data: &[u8]) -> Result<Vec<u8>> {
    system::protect(data)
}

pub fn unprotect(data: &[u8]) -> Result<Vec<u8>> {
    system::unprotect(data)
}
