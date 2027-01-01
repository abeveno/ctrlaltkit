//! Đọc và ghi chuỗi trong HKEY_CURRENT_USER.

use anyhow::{Context, Result};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteKeyValueW, RegDeleteTreeW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// Không có tên là giá trị mặc định của khoá.
fn pointer(name: &Option<HSTRING>) -> PCWSTR {
    name.as_ref().map_or(PCWSTR::null(), |n| PCWSTR(n.as_ptr()))
}

pub fn set(key: &str, name: Option<&str>, value: &str) -> Result<()> {
    let name = name.map(HSTRING::from);
    let value: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let size = (value.len() * 2) as u32;
    unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), pointer(&name), REG_SZ.0, Some(value.as_ptr().cast()), size) }
        .ok()
        .with_context(|| format!("HKCU\\{key}"))
}

pub fn read(key: &str, name: Option<&str>) -> Option<String> {
    let name = name.map(HSTRING::from);
    let mut buffer = vec![0u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(key), pointer(&name), RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut size)) };
    (status == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buffer[..(size as usize / 2).saturating_sub(1)]))
}

/// Tên mọi giá trị trong khoá, không kể giá trị mặc định.
pub fn names(key: &str) -> Vec<String> {
    let mut found = Vec::new();
    unsafe {
        let mut opened = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(key), None, KEY_READ, &mut opened) != ERROR_SUCCESS {
            return found;
        }
        for index in 0.. {
            let mut buffer = [0u16; 256];
            let mut length = buffer.len() as u32;
            if RegEnumValueW(opened, index, Some(PWSTR(buffer.as_mut_ptr())), &mut length, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            if length > 0 {
                found.push(String::from_utf16_lossy(&buffer[..length as usize]));
            }
        }
        let _ = RegCloseKey(opened);
    }
    found
}

/// Xoá khoá cùng mọi thứ bên trong.
pub fn delete(key: &str) -> Result<()> {
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(key)) };
    if status == ERROR_FILE_NOT_FOUND { Ok(()) } else { status.ok().with_context(|| format!("HKCU\\{key}")) }
}

pub fn delete_value(key: &str, name: Option<&str>) -> Result<()> {
    let name = name.map(HSTRING::from);
    let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), pointer(&name)) };
    if status == ERROR_FILE_NOT_FOUND { Ok(()) } else { status.ok().with_context(|| format!("HKCU\\{key}")) }
}
