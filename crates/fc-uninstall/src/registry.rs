//! Đọc, chép ra file .reg và xoá khoá registry.

use std::fmt::Write;

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, FILETIME};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, KEY_WOW64_32KEY, KEY_WOW64_64KEY, KEY_WRITE, REG_BINARY, REG_DWORD, REG_EXPAND_SZ, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegDeleteKeyExW, RegDeleteTreeW, RegDeleteValueW, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW, RegQueryInfoKeyW, RegQueryValueExW,
};
use windows::core::{HSTRING, PWSTR};

/// Nhánh registry. Chương trình 32 bit có nhánh riêng trong phần của cả máy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Hive {
    Machine,
    Machine32,
    User,
}

impl Hive {
    pub const ALL: [Hive; 3] = [Hive::Machine, Hive::Machine32, Hive::User];

    fn root(self) -> HKEY {
        if self == Hive::User { HKEY_CURRENT_USER } else { HKEY_LOCAL_MACHINE }
    }

    fn view(self) -> REG_SAM_FLAGS {
        if self == Hive::Machine32 { KEY_WOW64_32KEY } else { KEY_WOW64_64KEY }
    }

    /// Tên đầy đủ như trong Registry Editor, dùng được trong file .reg.
    pub fn full(self, path: &str) -> String {
        match self {
            Hive::User => format!("HKEY_CURRENT_USER\\{path}"),
            Hive::Machine => format!("HKEY_LOCAL_MACHINE\\{path}"),
            Hive::Machine32 => {
                let rest = path.get(..9).filter(|p| p.eq_ignore_ascii_case("software\\")).map(|_| &path[9..]);
                rest.map_or_else(|| format!("HKEY_LOCAL_MACHINE\\{path}"), |r| format!("HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\{r}"))
            }
        }
    }
}

pub struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        let _ = unsafe { RegCloseKey(self.0) };
    }
}

fn open(hive: Hive, path: &str, access: REG_SAM_FLAGS) -> Result<Key> {
    let mut key = HKEY::default();
    unsafe { RegOpenKeyExW(hive.root(), &HSTRING::from(path), None, access | hive.view(), &mut key) }.ok().with_context(|| hive.full(path))?;
    Ok(Key(key))
}

fn text_of(data: &[u8]) -> String {
    let units: Vec<u16> = data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..end])
}

impl Key {
    pub fn open(hive: Hive, path: &str) -> Option<Key> {
        open(hive, path, KEY_READ).ok()
    }

    pub fn subkeys(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0.. {
            let mut buffer = [0u16; 256];
            let mut length = buffer.len() as u32;
            if unsafe { RegEnumKeyExW(self.0, index, Some(PWSTR(buffer.as_mut_ptr())), &mut length, None, None, None, None) } != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        names
    }

    pub fn values(&self) -> Vec<String> {
        let mut names = Vec::new();
        for index in 0.. {
            // Tên giá trị dài tới 16383 chữ.
            let mut buffer = vec![0u16; 16384];
            let mut length = buffer.len() as u32;
            if unsafe { RegEnumValueW(self.0, index, Some(PWSTR(buffer.as_mut_ptr())), &mut length, None, None, None, None) } != ERROR_SUCCESS {
                break;
            }
            names.push(String::from_utf16_lossy(&buffer[..length as usize]));
        }
        names
    }

    pub fn raw(&self, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let name = HSTRING::from(name);
        let (mut kind, mut size) = (REG_VALUE_TYPE::default(), 0);
        unsafe { RegQueryValueExW(self.0, &name, None, Some(&mut kind), None, Some(&mut size)) }.ok().ok()?;
        let mut data = vec![0u8; size as usize];
        unsafe { RegQueryValueExW(self.0, &name, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut size)) }.ok().ok()?;
        data.truncate(size as usize);
        Some((kind, data))
    }

    /// Chữ đã bỏ khoảng trắng hai đầu; trống thì coi như không có. `%BIẾN%` được thay bằng giá trị thật.
    pub fn text(&self, name: &str) -> Option<String> {
        let (kind, data) = self.raw(name)?;
        if kind != REG_SZ && kind != REG_EXPAND_SZ {
            return None;
        }
        let text = text_of(&data);
        let text = if kind == REG_EXPAND_SZ { expand(&text) } else { text };
        Some(text.trim().to_owned()).filter(|t| !t.is_empty())
    }

    pub fn number(&self, name: &str) -> Option<u32> {
        let (kind, data) = self.raw(name)?;
        (kind == REG_DWORD).then(|| data.try_into().ok().map(u32::from_le_bytes))?
    }

    /// Lúc khoá được ghi lần cuối, tính bằng giây từ 1970.
    pub fn written(&self) -> Option<u64> {
        let mut time = FILETIME::default();
        unsafe { RegQueryInfoKeyW(self.0, None, None, None, None, None, None, None, None, None, None, Some(&mut time)) }.ok().ok()?;
        let ticks = u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime);
        (ticks / 10_000_000).checked_sub(11_644_473_600)
    }
}

pub fn expand(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        let Some(length) = rest[start + 1..].find('%') else { break };
        let name = &rest[start + 1..start + 1 + length];
        let known = match crate::safety::variable(if name.eq_ignore_ascii_case("SystemDrive") { "SystemRoot" } else { name }) {
            Some(path) if name.eq_ignore_ascii_case("SystemDrive") => path.to_str().and_then(|p| p.get(..2)).map(str::to_owned),
            path => path.and_then(|p| p.into_os_string().into_string().ok()),
        };
        match known.or_else(|| std::env::var(name).ok()).filter(|_| !name.is_empty()) {
            Some(value) => {
                result.push_str(&rest[..start]);
                result.push_str(&value);
                rest = &rest[start + length + 2..];
            }
            None => {
                result.push_str(&rest[..=start]);
                rest = &rest[start + 1..];
            }
        }
    }
    result + rest
}

pub fn exists(hive: Hive, path: &str) -> bool {
    Key::open(hive, path).is_some()
}

/// Xoá khoá cùng mọi thứ bên trong.
pub fn delete(hive: Hive, path: &str) -> Result<()> {
    let key = open(hive, path, KEY_READ | KEY_WRITE)?;
    unsafe { RegDeleteTreeW(key.0, None) }.ok().with_context(|| hive.full(path))?;
    drop(key);
    let status = unsafe { RegDeleteKeyExW(hive.root(), &HSTRING::from(path), hive.view().0, None) };
    if status == ERROR_FILE_NOT_FOUND { Ok(()) } else { status.ok().with_context(|| hive.full(path)) }
}

pub fn delete_value(hive: Hive, path: &str, name: &str) -> Result<()> {
    let key = open(hive, path, KEY_SET_VALUE)?;
    unsafe { RegDeleteValueW(key.0, &HSTRING::from(name)) }.ok().with_context(|| format!("{} [{name}]", hive.full(path)))
}

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

fn write_value(out: &mut String, key: &Key, name: &str) {
    let Some((kind, data)) = key.raw(name) else { return };
    let title = if name.is_empty() { "@".to_owned() } else { quoted(name) };
    let simple = (kind == REG_SZ && data.len() % 2 == 0).then(|| text_of(&data)).filter(|t| !t.contains(['\r', '\n', '\u{fffd}']) && (t.encode_utf16().count() + 1) * 2 == data.len());
    let value = match (simple, <[u8; 4]>::try_from(data.as_slice())) {
        (Some(text), _) => quoted(&text),
        (None, Ok(number)) if kind == REG_DWORD => format!("dword:{:08x}", u32::from_le_bytes(number)),
        _ => {
            let bytes: Vec<String> = data.iter().map(|b| format!("{b:02x}")).collect();
            let kind = if kind == REG_BINARY { "hex".to_owned() } else { format!("hex({:x})", kind.0) };
            format!("{kind}:{}", bytes.join(","))
        }
    };
    let _ = write!(out, "{title}={value}\r\n");
}

/// Ghi khoá và mọi khoá con theo kiểu của file .reg. `only`: chỉ một giá trị trong khoá.
pub fn export(out: &mut String, hive: Hive, path: &str, only: Option<&str>) -> Result<()> {
    let key = open(hive, path, KEY_READ)?;
    let _ = write!(out, "\r\n[{}]\r\n", hive.full(path));
    if let Some(name) = only {
        write_value(out, &key, name);
        return Ok(());
    }
    key.values().iter().for_each(|name| write_value(out, &key, name));
    key.subkeys().iter().try_for_each(|name| export(out, hive, &format!("{path}\\{name}"), None))
}

pub const HEADER: &str = "Windows Registry Editor Version 5.00\r\n";

#[cfg(test)]
pub mod trial {
    //! Khoá thử trong phần của người dùng, tự xoá khi xong.
    use super::*;
    use windows::Win32::System::Registry::{RegCreateKeyW, RegSetValueExW};

    pub struct Trial(pub String);

    impl Trial {
        pub fn new(name: &str) -> Trial {
            Trial(format!("Software\\CtrlAltKit-test-{}-{name}", std::process::id()))
        }

        pub fn set(&self, key: &str, name: &str, kind: REG_VALUE_TYPE, data: &[u8]) {
            let path = format!("{}{key}", self.0);
            let mut opened = HKEY::default();
            unsafe {
                RegCreateKeyW(HKEY_CURRENT_USER, &HSTRING::from(path), &mut opened).ok().unwrap();
                RegSetValueExW(opened, &HSTRING::from(name), None, kind, Some(data)).ok().unwrap();
            }
            drop(Key(opened));
        }

        pub fn text(&self, key: &str, name: &str, value: &str) {
            let data: Vec<u8> = value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
            self.set(key, name, REG_SZ, &data);
        }
    }

    impl Drop for Trial {
        fn drop(&mut self) {
            let _ = delete(Hive::User, &self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_keys_can_be_read_back() {
        let trial = trial::Trial::new("export");
        trial.text("", "", "mặc định");
        trial.text("\\con", "Đường dẫn", r#"C:\a "b"\c"#);
        trial.text("\\con", "nhiều dòng", "một\r\nhai");
        trial.set("\\con", "số", REG_DWORD, &42u32.to_le_bytes());
        trial.set("\\con", "mở", REG_EXPAND_SZ, &"%TEMP%\\x\0".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>());
        let before = Key::open(Hive::User, &format!("{}\\con", trial.0)).unwrap();
        assert_eq!(before.number("số"), Some(42));
        assert_eq!(before.text("mở").unwrap(), format!("{}\\x", std::env::var("TEMP").unwrap()));
        assert!(before.written().unwrap() > 1_700_000_000);
        let values: Vec<_> = before.values().iter().map(|v| (v.clone(), before.raw(v))).collect();
        drop(before);

        let mut text = HEADER.to_owned();
        export(&mut text, Hive::User, &trial.0, None).unwrap();
        assert!(text.contains("@=\"mặc định\"") && text.contains("\"số\"=dword:0000002a") && text.contains("hex(2):"), "{text}");
        delete(Hive::User, &trial.0).unwrap();
        assert!(!exists(Hive::User, &trial.0));

        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("lưu.reg");
        std::fs::write(&file, [0xff, 0xfe].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>()).unwrap();
        assert!(std::process::Command::new("reg").arg("import").arg(&file).output().unwrap().status.success());
        let after = Key::open(Hive::User, &format!("{}\\con", trial.0)).unwrap();
        let mut restored: Vec<_> = after.values().iter().map(|v| (v.clone(), after.raw(v))).collect();
        restored.sort_by(|a, b| a.0.cmp(&b.0));
        let mut values = values;
        values.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(restored, values);
    }

    #[test]
    fn names_of_the_32_bit_branch() {
        assert_eq!(Hive::Machine32.full("SOFTWARE\\A"), "HKEY_LOCAL_MACHINE\\SOFTWARE\\WOW6432Node\\A");
        assert_eq!(Hive::Machine.full("SOFTWARE\\A"), "HKEY_LOCAL_MACHINE\\SOFTWARE\\A");
        assert_eq!(expand("100% %KHÔNG_CÓ_BIẾN_NÀY% x"), "100% %KHÔNG_CÓ_BIẾN_NÀY% x");
    }
}
