//! Đọc file .ovpn và viết lại bản an toàn.
//!
//! OpenVPN chạy bằng quyền quản trị, mà file cấu hình có thể bảo nó chạy lệnh hay ghi đè file bất kỳ. Vì vậy chỉ nhận
//! những dòng trong danh sách biết rõ là vô hại; khoá và chứng chỉ được chép thẳng vào, không còn đường dẫn nào.

use std::io::Read;
use std::path::{Component, Path};

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use fc_model::lang::tr;

/// Dòng dài hơn mức này OpenVPN cũng không nhận.
const LONGEST: usize = 250;
const LARGEST: usize = 4 << 20;

/// Tên và số tham số nhiều nhất.
const ALLOWED: &[(&str, usize)] = &[
    ("allow-compression", 1), ("allow-recursive-routing", 0), ("auth", 1), ("auth-nocache", 0), ("auth-user-pass", 0), ("block-ipv6", 0), ("block-outside-dns", 0),
    ("cipher", 1), ("client", 0), ("comp-lzo", 1), ("comp-noadapt", 0), ("compress", 1), ("connect-retry", 2), ("connect-retry-max", 1), ("connect-timeout", 1),
    ("data-ciphers", 1), ("data-ciphers-fallback", 1), ("dev", 1), ("dev-type", 1), ("dhcp-option", 3), ("dhcp-renew", 0), ("dhcp-release", 0), ("disable-dco", 0),
    ("dns", 8), ("ecdh-curve", 1), ("explicit-exit-notify", 1), ("fast-io", 0), ("float", 0), ("fragment", 2), ("hand-window", 1), ("http-proxy", 2),
    ("http-proxy-option", 3), ("ifconfig", 2), ("ifconfig-ipv6", 2), ("ifconfig-nowarn", 0), ("inactive", 2), ("ip-win32", 3), ("keepalive", 2), ("key-direction", 1),
    ("link-mtu", 1), ("local", 1), ("lport", 1), ("mssfix", 2), ("mtu-disc", 1), ("mute", 1), ("mute-replay-warnings", 0), ("nobind", 0), ("no-replay", 0),
    ("ns-cert-type", 1), ("persist-key", 0), ("persist-tun", 0), ("ping", 1), ("ping-exit", 1), ("ping-restart", 1), ("port", 1), ("proto", 1), ("proto-force", 1),
    ("pull", 0), ("pull-filter", 2), ("push-peer-info", 0), ("rcvbuf", 1), ("redirect-gateway", 8), ("redirect-private", 8), ("register-dns", 0), ("remote", 3),
    ("remote-cert-eku", 1), ("remote-cert-ku", 8), ("remote-cert-tls", 1), ("remote-random", 0), ("remote-random-hostname", 0), ("reneg-bytes", 1), ("reneg-pkts", 1),
    ("reneg-sec", 2), ("replay-window", 2), ("resolv-retry", 1), ("route", 4), ("route-delay", 2), ("route-gateway", 2), ("route-ipv6", 3), ("route-method", 1),
    ("route-metric", 1), ("route-nopull", 0), ("rport", 1), ("server-poll-timeout", 1), ("sndbuf", 1), ("socks-proxy", 2), ("static-challenge", 3), ("tap-sleep", 1),
    ("tls-cipher", 1), ("tls-ciphersuites", 1), ("tls-client", 0), ("tls-groups", 1), ("tls-timeout", 1), ("tls-version-max", 1), ("tls-version-min", 2), ("topology", 1),
    ("tran-window", 1), ("tun-mtu", 2), ("tun-mtu-extra", 1), ("tun-mtu-max", 1), ("verify-hash", 2), ("verify-x509-name", 2),
];
/// Bỏ đi mà không cần báo: chỉ để hiện chữ, chỉ cho hệ khác, hoặc chương trình tự đặt.
const QUIET: &[&str] = &["auth-retry", "explicit", "group", "link-mtu-test", "management-query-passwords", "max-routes", "ncp-disable", "nice", "route-noexec", "script-security", "setenv", "setenv-safe", "show-net-up", "txqueuelen", "up-delay", "user", "verb", "windows-driver"];
const INLINE: &[&str] = &["ca", "cert", "crl-verify", "extra-certs", "key", "peer-fingerprint", "pkcs12", "tls-auth", "tls-crypt", "tls-crypt-v2"];

#[derive(Clone, Debug, PartialEq)]
enum Part {
    Line(Vec<String>),
    Block(String, String),
    Connection(Vec<Vec<String>>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ovpn {
    parts: Vec<Part>,
    /// Tên các dòng đã bỏ vì không an toàn hoặc không biết.
    pub dropped: Vec<String>,
    /// Tên và mật khẩu viết sẵn trong file.
    pub login: Option<(String, String)>,
}

/// Nội dung một file nhỏ. Xem cỡ trước khi đọc, và không đụng tới thiết bị như "CON".
fn small(path: &Path) -> Result<Vec<u8>> {
    let about = path.metadata()?;
    ensure!(about.is_file() && about.len() <= LARGEST as u64, "{}", path.display());
    let mut data = Vec::new();
    std::fs::File::open(path)?.take(LARGEST as u64 + 1).read_to_end(&mut data)?;
    ensure!(data.len() <= LARGEST, "{}", path.display());
    Ok(data)
}

/// Cắt một dòng thành từ, theo đúng luật của OpenVPN: nháy kép, nháy đơn, gạch chéo ngược, chú thích `#` và `;`.
fn words(line: &str) -> Result<Vec<String>> {
    let (mut words, mut word, mut quote, mut escaped) = (Vec::new(), None::<String>, None, false);
    for c in line.chars() {
        ensure!(!c.is_control() || c == '\t', "{}", tr("The file has strange characters.", "File có ký tự lạ."));
        if escaped {
            word.get_or_insert_default().push(c);
            escaped = false;
        } else if c == '\\' && quote != Some('\'') {
            escaped = true;
            word.get_or_insert_default();
        } else if let Some(mark) = quote {
            if c == mark { quote = None } else { word.get_or_insert_default().push(c) }
        } else if word.is_none() && matches!(c, '#' | ';') {
            break;
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            word.get_or_insert_default();
        } else if c.is_whitespace() {
            words.extend(word.take());
        } else {
            word.get_or_insert_default().push(c);
        }
    }
    ensure!(quote.is_none() && !escaped, "{}: {line}", tr("This line is not closed", "Dòng này thiếu dấu đóng"));
    words.extend(word);
    Ok(words)
}

fn written(words: &[String]) -> String {
    let plain = |w: &String| !w.is_empty() && w.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/,=+@%*".contains(c));
    words.iter().map(|w| if plain(w) { w.clone() } else { format!("\"{}\"", w.replace('\\', "\\\\").replace('"', "\\\"")) }).collect::<Vec<_>>().join(" ")
}

/// Dòng được giữ lại; `None` là bỏ.
fn checked(mut words: Vec<String>, dropped: &mut Vec<String>) -> Result<Option<Vec<String>>> {
    // OpenVPN coi "--up" như "up", và "setenv opt up" cũng thành "up".
    loop {
        let Some(first) = words.first_mut() else { return Ok(None) };
        if let Some(bare) = first.strip_prefix("--") {
            *first = bare.to_owned();
        } else if first == "setenv" && words.get(1).is_some_and(|w| w == "opt") {
            words.drain(..2);
        } else {
            break;
        }
    }
    let name = words[0].clone();
    if name == "ncp-ciphers" {
        words[0] = "data-ciphers".into();
    }
    let most = ALLOWED.iter().find(|(known, _)| *known == words[0]).map(|(_, most)| *most);
    let Some(most) = most else {
        if !QUIET.contains(&name.as_str()) && !dropped.contains(&name) {
            dropped.push(name);
        }
        return Ok(None);
    };
    match name.as_str() {
        // Tên thiết bị của máy khác không có nghĩa ở đây, chỉ cần biết loại.
        "dev" => words.truncate(2),
        "http-proxy" | "socks-proxy" if words.len() > 3 => {
            words.truncate(3);
            dropped.push(format!("{name} (auth)"));
        }
        _ => {}
    }
    if name == "dev" && let_type(&words).is_none() && words.len() > 1 {
        words[1] = "tun".into();
    }
    ensure!(words.len() <= most + 1, "{}: {name}", tr("Too many values on this line", "Dòng này có quá nhiều giá trị"));
    ensure!(written(&words).len() <= LONGEST, "{}: {name}", tr("This line is too long", "Dòng này quá dài"));
    Ok(Some(words))
}

fn let_type(words: &[String]) -> Option<&'static str> {
    let name = words.get(1)?;
    if name.starts_with("tun") { Some("tun") } else if name.starts_with("tap") { Some("tap") } else { None }
}

/// `folder`: nơi tìm các file khoá mà cấu hình nhắc tới. `None`: mọi thứ phải nằm sẵn bên trong.
pub fn read(text: &str, folder: Option<&Path>) -> Result<Ovpn> {
    ensure!(text.len() <= LARGEST, "{}", tr("This file is too large to be an OpenVPN profile.", "File này quá lớn, không phải cấu hình OpenVPN."));
    let mut found = Ovpn::default();
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    while let Some(line) = lines.next() {
        let trimmed = line.trim();
        if let Some(tag) = trimmed.strip_prefix('<').and_then(|t| t.strip_suffix('>')) {
            let end = format!("</{tag}>");
            let mut inside = Vec::new();
            loop {
                let line = lines.next().with_context(|| format!("{} <{tag}>", tr("This part is not closed:", "Phần này thiếu dấu đóng:")))?;
                if line.trim() == end {
                    break;
                }
                inside.push(line.trim_end());
            }
            found.block(tag, &inside)?;
            continue;
        }
        let words = words(trimmed)?;
        let Some(name) = words.first().map(|n| n.trim_start_matches("--").to_owned()) else { continue };
        if INLINE.contains(&name.as_str()) && words.len() > 1 && words[1] != "[inline]" {
            found.attach(&name, &words, folder)?;
        } else if name == "auth-user-pass" && words.len() > 1 {
            // Chỉ tìm ngay cạnh cấu hình: file lạ không được lấy chữ ở nơi khác làm mật khẩu gửi đi.
            if let (Some(folder), Some(name)) = (folder, Path::new(&words[1]).file_name()) {
                if let Some(text) = small(&folder.join(name)).ok().and_then(|d| String::from_utf8(d).ok()) {
                    found.take_login(&text.lines().collect::<Vec<_>>());
                }
            }
            found.parts.push(Part::Line(vec!["auth-user-pass".into()]));
        } else if INLINE.contains(&name.as_str()) {
            if name == "tls-auth" && words.len() > 2 {
                found.direction(&words[2])?;
            }
        } else if let Some(words) = checked(words, &mut found.dropped)? {
            found.parts.push(Part::Line(words));
        }
    }
    ensure!(!found.remotes().is_empty(), "{}", tr("This file names no server, so it is not an OpenVPN client profile.", "File này không có địa chỉ máy chủ nên không phải cấu hình OpenVPN cho máy khách."));
    Ok(found)
}

impl Ovpn {
    fn block(&mut self, tag: &str, inside: &[&str]) -> Result<()> {
        match tag {
            "connection" => {
                let mut lines = Vec::new();
                for line in inside {
                    lines.extend(checked(words(line.trim())?, &mut self.dropped)?);
                }
                self.parts.push(Part::Connection(lines));
            }
            "auth-user-pass" => {
                self.take_login(inside);
                if !self.has("auth-user-pass") {
                    self.parts.push(Part::Line(vec!["auth-user-pass".into()]));
                }
            }
            _ if INLINE.contains(&tag) => {
                // OpenVPN đọc từng khúc 255 chữ, nên "</ca>" nằm giữa một dòng dài cũng có thể đóng phần này lại.
                let strange = inside.iter().any(|l| l.trim_start().starts_with('<') || l.contains("</") || l.chars().any(|c| c.is_control() && c != '\t') || l.len() > 8000);
                ensure!(!strange, "{}: {tag}", tr("The file has strange characters.", "File có ký tự lạ."));
                self.parts.push(Part::Block(tag.to_owned(), inside.join("\n")));
            }
            _ => self.dropped.push(format!("<{tag}>")),
        }
        Ok(())
    }

    fn take_login(&mut self, lines: &[&str]) {
        if let [user, password, ..] = lines {
            self.login = Some((user.trim().to_owned(), password.trim().to_owned()));
        }
    }

    fn direction(&mut self, value: &str) -> Result<()> {
        let line = checked(vec!["key-direction".into(), value.to_owned()], &mut self.dropped)?;
        self.parts.extend(line.map(Part::Line));
        Ok(())
    }

    /// Chép file khoá vào trong.
    fn attach(&mut self, name: &str, words: &[String], folder: Option<&Path>) -> Result<()> {
        let folder = folder.with_context(|| format!("{}: {name}", tr("The profile points to another file", "Cấu hình trỏ tới file khác")))?;
        // Chỉ lấy file nằm cùng chỗ với cấu hình: đường dẫn lạ có thể dẫn tới máy khác hay file riêng của người dùng.
        let wanted = Path::new(&words[1]);
        let beside = wanted.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        let path = folder.join(if beside { wanted } else { Path::new(wanted.file_name().unwrap_or_default()) });
        let data = small(&path).with_context(|| format!("{} {}", tr("The profile needs this file, put it in the same folder:", "Cấu hình cần file này, hãy để nó cùng thư mục:"), path.display()))?;
        let text = if name == "pkcs12" {
            let code = base64::engine::general_purpose::STANDARD.encode(data);
            code.as_bytes().chunks(64).map(|c| String::from_utf8_lossy(c).into_owned()).collect::<Vec<_>>().join("\n")
        } else {
            String::from_utf8(data).ok().with_context(|| format!("{} {}", tr("This is not a key file:", "Đây không phải file khoá:"), path.display()))?
        };
        if name == "tls-auth" && words.len() > 2 {
            self.direction(&words[2])?;
        }
        self.block(name, &text.lines().map(str::trim_end).collect::<Vec<_>>())
    }

    fn lines(&self) -> impl Iterator<Item = &Vec<String>> {
        self.parts.iter().flat_map(|p| match p {
            Part::Line(line) => std::slice::from_ref(line),
            Part::Connection(lines) => lines.as_slice(),
            Part::Block(..) => &[],
        })
    }

    fn has(&self, name: &str) -> bool {
        self.lines().any(|l| l[0] == name)
    }

    fn value(&self, name: &str) -> Option<&str> {
        self.lines().filter(|l| l[0] == name).filter_map(|l| l.get(1)).last().map(String::as_str)
    }

    /// Các máy chủ, dạng `tên:cổng`.
    pub fn remotes(&self) -> Vec<String> {
        let port = self.value("port").or(self.value("rport")).unwrap_or("1194");
        let mut all: Vec<String> = self.lines().filter(|l| l[0] == "remote").filter_map(|l| Some(format!("{}:{}", l.get(1)?, l.get(2).map_or(port, String::as_str)))).collect();
        all.dedup();
        all
    }

    pub fn wants_login(&self) -> bool {
        self.has("auth-user-pass")
    }

    pub fn is_tcp(&self) -> bool {
        self.lines().any(|l| l[0] == "proto" && l.get(1).is_some_and(|p| p.starts_with("tcp")) || l[0] == "remote" && l.get(3).is_some_and(|p| p.starts_with("tcp")))
    }

    /// Cần loại thiết bị mạng kiểu cũ (TAP) thay cho DCO.
    pub fn needs_tap(&self) -> bool {
        let old = ["fragment", "comp-lzo", "compress", "http-proxy", "socks-proxy", "disable-dco", "data-ciphers-fallback"];
        let type_of = |name: &str| self.value(name).is_some_and(|d| d.starts_with("tap"));
        type_of("dev") || type_of("dev-type") || old.iter().any(|name| self.has(name)) || self.value("data-ciphers").is_some_and(|c| c.to_ascii_uppercase().contains("-CBC"))
    }

    /// Bỏ các kiểu mã hoá cũ, để dùng được thiết bị mạng nhanh. Máy chủ còn mới thì luôn có kiểu thay thế.
    pub fn modernize(&mut self) {
        for part in &mut self.parts {
            if let Part::Line(line) = part {
                if line[0] == "data-ciphers" && line.len() > 1 {
                    let kept: Vec<&str> = line[1].split(':').filter(|c| !c.to_ascii_uppercase().contains("-CBC")).collect();
                    line[1] = if kept.is_empty() { "AES-256-GCM:AES-128-GCM:CHACHA20-POLY1305".into() } else { kept.join(":") };
                }
            }
        }
    }

    /// Cho phép kiểu mã hoá của máy chủ cũ không biết thương lượng.
    pub fn allow_old_cipher(&mut self) {
        if !self.has("data-ciphers-fallback") {
            let cipher = self.value("cipher").unwrap_or("BF-CBC").to_owned();
            self.parts.push(Part::Line(vec!["data-ciphers-fallback".into(), cipher]));
        }
    }

    pub fn text(&self) -> String {
        let mut text = String::new();
        for part in &self.parts {
            match part {
                Part::Line(line) => text.push_str(&(written(line) + "\n")),
                Part::Block(tag, inside) => text.push_str(&format!("<{tag}>\n{inside}\n</{tag}>\n")),
                Part::Connection(lines) => {
                    text.push_str("<connection>\n");
                    lines.iter().for_each(|l| text.push_str(&(written(l) + "\n")));
                    text.push_str("</connection>\n");
                }
            }
        }
        text
    }
}

/// Bản dùng để chạy: đọc lại từ đầu, không cho trỏ ra file ngoài.
pub fn strict(text: &str) -> Result<Ovpn> {
    let found = read(text, None)?;
    if let Some(name) = found.dropped.first() {
        bail!("{}: {name}", tr("This line is not allowed", "Dòng này không được phép"));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "client\ndev tun\nproto udp\nremote vn-hcm.prod.surfshark.com 1194\nremote-random\nnobind\ntun-mtu 1500\nmssfix 1450\nping 15\nping-restart 0\nreneg-sec 0\nremote-cert-tls server\nauth-user-pass\nverb 3\nfast-io\ncipher AES-256-CBC\nauth SHA512\n<ca>\n-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n</ca>\nkey-direction 1\n<tls-auth>\n#\n# 2048 bit OpenVPN static key\n#\n-----BEGIN OpenVPN Static key V1-----\n00\n-----END OpenVPN Static key V1-----\n</tls-auth>\n";

    #[test]
    fn a_usual_profile_passes_and_reads_back_the_same() {
        let found = read(SAMPLE, None).unwrap();
        assert!(found.dropped.is_empty() && found.wants_login() && !found.needs_tap() && !found.is_tcp());
        assert_eq!(found.remotes(), ["vn-hcm.prod.surfshark.com:1194"]);
        let text = found.text();
        assert!(!text.contains("verb") && text.contains("# 2048 bit"));
        assert_eq!(strict(&text).unwrap(), found);
    }

    #[test]
    fn nothing_that_runs_or_writes_gets_through() {
        let bad = ["up evil.exe", "--up evil.exe", "setenv opt up evil.exe", "setenv opt --up evil.exe", "\"up\" evil.exe", "u\\p evil.exe", "down x", "plugin x.dll", "log C:/a", "log-append a", "status a", "writepid a", "management 127.0.0.1 1", "config b.ovpn", "cd C:/", "tls-verify x", "route-up x", "route-pre-down x", "ipchange x", "engine x", "providers x", "pkcs11-providers x", "tmp-dir x", "dns-updown x", "iproute x", "auth-user-pass-verify x via-file", "tls-export-cert x", "capath C:/", "service x", "askpass x", "replay-persist x", "secret x", "dev-node x", "http-proxy-user-pass x"];
        for line in bad {
            for text in [format!("remote a 1\n{line}\n"), format!("<connection>\nremote a 1\n{line}\n</connection>\n")] {
                let found = read(&text, None).unwrap();
                assert_eq!(found.dropped.len(), 1, "{line}");
                assert_eq!(found.lines().count(), 1, "{line}");
                assert!(strict(&text).is_err() && strict(&found.text()).is_ok());
            }
        }
        // Chữ trong ngoặc không được biến thành dòng mới hay phần mới.
        assert!(read("remote \"a\u{b}up x\" 1", None).is_err());
        assert!(read("remote a 1\n<ca>\n<up>\n</ca>", None).is_err());
        assert!(read("remote a 1\n<ca>\nAAAA\n", None).is_err());
        assert!(read("remote a 1\nca C:/ca.crt", None).is_err());
        assert!(read("# chỉ có chú thích", None).is_err());
    }

    /// OpenVPN thật chạy dòng giấu trong khoá; bản của ta thì từ chối từ đầu. Dòng thử chỉ ghi nhật ký vào thư mục tạm.
    #[test]
    fn nothing_hides_inside_a_long_key_line() {
        let folder = tempfile::tempdir().unwrap();
        let log = folder.path().join("hidden.txt");
        let hidden = |before: usize| format!("client\ndev null\nremote 127.0.0.1 9\n<ca>\n{}</ca>{}log \"{}\"\n</ca>\n", "A".repeat(before), " ".repeat(250), log.display().to_string().replace('\\', "/"));
        for before in [1, 254, 255, 256, 510] {
            assert!(read(&hidden(before), None).is_err() && strict(&hidden(before)).is_err(), "{before}");
        }
        std::fs::write(folder.path().join("ca.crt"), "A".repeat(255) + "</ca>").unwrap();
        assert!(read("remote a 1\nca ca.crt", Some(folder.path())).is_err());
        assert!(read(&format!("remote a 1\ntls-auth [inline] {}", "1".repeat(300)), None).is_err());
        // Khoá viết liền một dòng dài vẫn là khoá thường.
        assert!(strict(&format!("remote a 1\n<pkcs12>\n{}\n</pkcs12>", "A".repeat(4000))).is_ok());

        let Some(program) = std::env::var_os("FC_OPENVPN") else { return };
        let profile = folder.path().join("a.ovpn");
        std::fs::write(&profile, hidden(255)).unwrap();
        let _ = std::process::Command::new(Path::new(&program).join("openvpn.exe")).arg("--config").arg(&profile).args(["--script-security", "0"]).output().unwrap();
        assert!(log.exists());
    }

    #[test]
    fn keys_are_only_taken_from_the_folder_of_the_profile() {
        let place = tempfile::tempdir().unwrap();
        let folder = place.path().join("vpn");
        std::fs::create_dir_all(folder.join("keys")).unwrap();
        std::fs::write(place.path().join("secret"), "PRIVATE").unwrap();
        std::fs::write(folder.join("keys").join("a.crt"), "INSIDE").unwrap();
        let outside = place.path().join("secret").display().to_string().replace('\\', "/");
        for bad in ["../secret", &outside] {
            assert!(read(&format!("remote a 1\nca \"{bad}\""), Some(&folder)).is_err(), "{bad}");
        }
        assert!(read("remote a 1\nca keys/a.crt", Some(&folder)).unwrap().text().contains("INSIDE"));
        // Đường dẫn của máy khác: tìm file cùng tên ngay cạnh, không hỏi máy đó.
        std::fs::write(folder.join("far.crt"), "BESIDE").unwrap();
        if cfg!(windows) {
            assert!(read(r"remote a 1
ca \\\\192.0.2.1\\share\\far.crt", Some(&folder)).unwrap().text().contains("BESIDE"));
        }
        std::fs::File::create(folder.join("big.crt")).unwrap().set_len(LARGEST as u64 + 1).unwrap();
        assert!(read("remote a 1\nca big.crt", Some(&folder)).is_err());
    }

    #[test]
    fn words_follow_the_rules_of_openvpn() {
        assert_eq!(words(r#"  dhcp-option DOMAIN "a b"  # ghi chú"#).unwrap(), ["dhcp-option", "DOMAIN", "a b"]);
        assert_eq!(words(r#"x 'a\b' "c\"d" e\ f;g"#).unwrap(), ["x", "a\\b", "c\"d", "e f;g"]);
        assert!(words("x \"a").is_err() && words("x \\").is_err());
        for list in [vec!["a", "", "b c"], vec!["\"", "\\", "#x"]] {
            let list: Vec<String> = list.into_iter().map(str::to_owned).collect();
            assert_eq!(words(&written(&list)).unwrap(), list);
        }
    }

    #[test]
    fn key_files_are_copied_in() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("ca.crt"), "-----BEGIN-----\r\nA\r\n").unwrap();
        std::fs::write(folder.path().join("ta.key"), "K\n").unwrap();
        std::fs::write(folder.path().join("me.p12"), [1, 2, 3]).unwrap();
        std::fs::write(folder.path().join("login.txt"), "user\npass word\n").unwrap();
        let text = "client\nremote a.b 443 tcp\nca ca.crt\ntls-auth ta.key 1\npkcs12 me.p12\nauth-user-pass login.txt\n";
        let found = read(text, Some(folder.path())).unwrap();
        assert_eq!(found.text(), "client\nremote a.b 443 tcp\n<ca>\n-----BEGIN-----\nA\n</ca>\nkey-direction 1\n<tls-auth>\nK\n</tls-auth>\n<pkcs12>\nAQID\n</pkcs12>\nauth-user-pass\n");
        assert_eq!(found.login, Some(("user".into(), "pass word".into())));
        assert!(found.is_tcp() && strict(&found.text()).is_ok());
        let missing = read("remote a 1\nca no.crt", Some(folder.path())).unwrap_err().to_string();
        assert!(missing.contains("no.crt"));
    }

    #[test]
    fn old_ciphers_decide_the_kind_of_adapter() {
        let mut found = read("remote a 1\ncipher AES-256-CBC\nncp-ciphers AES-256-GCM:AES-256-CBC\n", None).unwrap();
        assert!(found.needs_tap());
        found.modernize();
        assert!(!found.needs_tap() && found.text().contains("data-ciphers AES-256-GCM\n"));
        found.allow_old_cipher();
        assert!(found.needs_tap() && found.text().contains("data-ciphers-fallback AES-256-CBC\n"));
        assert!(read("dev tap0\nremote a 1", None).unwrap().needs_tap());
    }
}
