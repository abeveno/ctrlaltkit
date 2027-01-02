//! Lấy các phiên đã lưu trong PuTTY. Chỉ đọc; PuTTY không lưu mật khẩu nên cũng không có gì bí mật để lấy.

#[cfg(any(windows, test))]
use std::collections::HashMap;

use crate::Server;
#[cfg(any(windows, test))]
use crate::{Forward, Protocol, Serial};

#[cfg(any(windows, test))]
/// "My%20server" → "My server".
fn plain(name: &str) -> String {
    let bytes = name.as_bytes();
    let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
    while at < bytes.len() {
        let code = name.get(at + 1..at + 3).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (bytes[at], code) {
            (b'%', Some(code)) => {
                out.push(code);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| e.into_bytes().iter().map(|b| *b as char).collect())
}

#[cfg(any(windows, test))]
/// `texts` và `numbers` là các giá trị của một phiên trong Registry.
fn session(name: &str, texts: &HashMap<String, String>, numbers: &HashMap<String, u32>) -> Option<Server> {
    let text = |key: &str| texts.get(key).map(|t| t.trim()).unwrap_or_default();
    let number = |key: &str| numbers.get(key).copied().unwrap_or(0);
    let protocol = match text("Protocol") {
        "ssh" | "" => Protocol::Ssh,
        "telnet" => Protocol::Telnet,
        "raw" => Protocol::Raw,
        "serial" => Protocol::Serial,
        _ => return None,
    };
    let (login, host) = text("HostName").rsplit_once('@').unwrap_or(("", text("HostName")));
    let host = if protocol == Protocol::Serial { text("SerialLine") } else { host };
    if host.is_empty() {
        return None;
    }
    let port = u16::try_from(number("PortNumber")).unwrap_or(0);
    let forwards = text("PortForwardings").split(',').filter_map(|f| {
        // "L8080=host:80", "D1080"; có thể có "4" hay "6" đứng trước.
        let f = f.trim_start_matches(['4', '6']);
        let (from, to) = f.split_once('=').unwrap_or((f, ""));
        let port = from[1.min(from.len())..].rsplit(':').next()?.parse().ok()?;
        match from.chars().next()? {
            'D' => Some(Forward { port, ..Forward::default() }),
            'L' => to.rsplit_once(':').and_then(|(host, to)| Some(Forward { port, host: host.to_owned(), to: to.parse().ok()? })),
            _ => None,
        }
    });
    let pick = |value: u32, letters: &str| letters.chars().nth(value as usize).unwrap_or('N');
    Some(Server {
        name: name.to_owned(),
        group: "PuTTY".into(),
        protocol,
        host: host.to_owned(),
        port: if port == protocol.port() { 0 } else { port },
        user: if login.is_empty() { text("UserName").to_owned() } else { login.to_owned() },
        key: Some(text("PublicKeyFile")).filter(|k| !k.is_empty()).map(Into::into),
        agent: numbers.get("TryAgent").is_none_or(|a| *a != 0),
        compress: number("Compression") != 0,
        keep_alive: number("PingInterval") * 60 + number("PingIntervalSecs"),
        command: text("RemoteCommand").to_owned(),
        forwards: forwards.collect(),
        serial: Serial {
            speed: numbers.get("SerialSpeed").copied().unwrap_or(9600),
            bits: numbers.get("SerialDataBits").map_or(8, |b| *b as u8),
            // PuTTY ghi số nửa bit: 2 là một bit dừng.
            stops: if number("SerialStopHalfbits") >= 3 { 2 } else { 1 },
            parity: pick(number("SerialParity"), "NOE"),
            flow: pick(number("SerialFlowControl"), "NXR"),
        },
        ..Server::default()
    })
}

#[cfg(windows)]
pub fn sessions() -> Vec<Server> {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegEnumKeyExW, RegEnumValueW, RegOpenKeyExW};
    use windows::core::{HSTRING, PWSTR, w};

    let mut found = Vec::new();
    let mut root = HKEY::default();
    // SAFETY: mọi vùng nhận dữ liệu đều còn sống và khai đúng độ dài; khoá nào mở được thì đóng lại.
    unsafe {
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software\\SimonTatham\\PuTTY\\Sessions"), None, KEY_READ, &mut root) != ERROR_SUCCESS {
            return found;
        }
        for index in 0.. {
            let mut name = [0u16; 512];
            let mut length = name.len() as u32;
            if RegEnumKeyExW(root, index, Some(PWSTR(name.as_mut_ptr())), &mut length, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            let name = String::from_utf16_lossy(&name[..length as usize]);
            let mut key = HKEY::default();
            if RegOpenKeyExW(root, &HSTRING::from(&name), None, KEY_READ, &mut key) != ERROR_SUCCESS {
                continue;
            }
            let (mut texts, mut numbers) = (HashMap::new(), HashMap::new());
            for index in 0.. {
                let (mut label, mut data) = ([0u16; 256], [0u8; 8192]);
                let (mut label_length, mut data_length, mut kind) = (label.len() as u32, data.len() as u32, 0u32);
                let result = RegEnumValueW(key, index, Some(PWSTR(label.as_mut_ptr())), &mut label_length, None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut data_length));
                if result == windows::Win32::Foundation::ERROR_MORE_DATA {
                    continue;
                }
                if result != ERROR_SUCCESS {
                    break;
                }
                let label = String::from_utf16_lossy(&label[..label_length as usize]);
                let data = &data[..data_length as usize];
                match REG_VALUE_TYPE(kind) {
                    REG_SZ => {
                        let wide: Vec<u16> = data.chunks_exact(2).map(|p| u16::from_le_bytes([p[0], p[1]])).take_while(|c| *c != 0).collect();
                        texts.insert(label, String::from_utf16_lossy(&wide));
                    }
                    REG_DWORD if data.len() == 4 => {
                        numbers.insert(label, u32::from_le_bytes([data[0], data[1], data[2], data[3]]));
                    }
                    _ => {}
                }
            }
            let _ = RegCloseKey(key);
            found.extend(session(&plain(&name), &texts, &numbers));
        }
        let _ = RegCloseKey(root);
    }
    found
}

#[cfg(not(windows))]
pub fn sessions() -> Vec<Server> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_are_read() {
        let texts = [("HostName", "root@10.0.0.5"), ("Protocol", "ssh"), ("PublicKeyFile", r"C:\k.ppk"), ("PortForwardings", "4L8080=web:80,D1080,R9=x:1")];
        let texts = texts.map(|(k, v)| (k.to_owned(), v.to_owned())).into();
        let numbers = [("PortNumber", 2222), ("PingIntervalSecs", 30), ("TryAgent", 0)].map(|(k, v)| (k.to_owned(), v)).into();
        let server = session(&plain("M%C3%A1y%20ch%E1%BB%A7"), &texts, &numbers).unwrap();
        assert_eq!((server.name.as_str(), server.host.as_str(), server.port, server.user.as_str()), ("Máy chủ", "10.0.0.5", 2222, "root"));
        assert_eq!((server.keep_alive, server.agent, server.key.is_some()), (30, false, true));
        assert_eq!(server.forwards, [Forward { port: 8080, host: "web".into(), to: 80 }, Forward { port: 1080, ..Forward::default() }]);
        assert!(session("Default%20Settings", &HashMap::new(), &HashMap::new()).is_none());
    }
}
