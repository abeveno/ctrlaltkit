//! Máy chủ của Surfshark: danh sách công khai, và cấu hình dành cho ứng dụng khác.

use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use fc_model::lang::tr;
use serde::{Deserialize, Serialize};

use crate::ovpn::{self, Ovpn};
use crate::wireguard::{Peer, WireGuard};

const LIST: &str = "https://api.surfshark.com/v4/server/clusters";
const PROFILES: &str = "https://my.surfshark.com/vpn/api/v1/server/configurations";
/// Trang lấy tên, mật khẩu dịch vụ và đăng ký khoá WireGuard.
pub const MANUAL_PAGE: &str = "https://my.surfshark.com/vpn/manual-setup/main";

const PORT: u16 = 51820;
const ADDRESS: &str = "10.14.0.2/16";
const DNS: [&str; 2] = ["162.252.172.57", "149.154.159.92"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    #[default]
    WireGuard,
    OpenVpnUdp,
    OpenVpnTcp,
}

impl Protocol {
    pub const ALL: [Protocol; 3] = [Protocol::WireGuard, Protocol::OpenVpnUdp, Protocol::OpenVpnTcp];

    pub fn name(self) -> &'static str {
        match self {
            Protocol::WireGuard => "WireGuard",
            Protocol::OpenVpnUdp => "OpenVPN (UDP)",
            Protocol::OpenVpnTcp => "OpenVPN (TCP)",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Place {
    pub country: String,
    pub country_code: String,
    pub location: String,
    pub connection_name: String,
    pub pub_key: String,
    pub load: u32,
    pub tags: Vec<String>,
}

impl Place {
    pub fn title(&self) -> String {
        if self.location == self.country || self.location.is_empty() { self.country.clone() } else { format!("{} - {}", self.country, self.location) }
    }

    /// Chỉ cho phép đúng máy chủ của Surfshark: danh sách tải về không được đưa ta đi nơi khác.
    fn is_sound(&self) -> bool {
        let host = self.connection_name.strip_suffix(".surfshark.com");
        host.is_some_and(|h| !h.is_empty() && h.chars().all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)))
    }
}

pub fn parse(data: &[u8]) -> Result<Vec<Place>> {
    let mut places: Vec<Place> = serde_json::from_slice(data).ok().with_context(|| tr("Surfshark's answer could not be read.", "Không đọc được câu trả lời của Surfshark."))?;
    places.retain(Place::is_sound);
    ensure!(!places.is_empty(), "{}", tr("Surfshark's answer could not be read.", "Không đọc được câu trả lời của Surfshark."));
    places.sort_by(|a, b| (&a.country, &a.location).cmp(&(&b.country, &b.location)));
    Ok(places)
}

pub fn fetch_places() -> Result<Vec<Place>> {
    parse(&fc_tools::download::fetch(LIST, 8 << 20)?)
}

/// Tải bộ cấu hình OpenVPN của mọi máy chủ về `file`.
pub fn fetch_profiles(file: &Path) -> Result<()> {
    let data = fc_tools::download::fetch(PROFILES, 16 << 20)?;
    zip::ZipArchive::new(std::io::Cursor::new(&data))?;
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(file, data)?;
    Ok(())
}

pub fn openvpn(file: &Path, place: &Place, tcp: bool) -> Result<Ovpn> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(file)?)?;
    let wanted = format!("{}_{}.ovpn", place.connection_name, if tcp { "tcp" } else { "udp" });
    let name = archive.file_names().filter_map(Result::ok).find(|n| n.rsplit('/').next() == Some(&wanted)).map(|n| n.into_owned()).with_context(|| tr("Surfshark has no OpenVPN profile for this place. Choose WireGuard or another place.", "Surfshark không có cấu hình OpenVPN cho nơi này. Hãy chọn WireGuard hoặc nơi khác."))?;
    let mut text = String::new();
    archive.by_name(&name)?.take(1 << 20).read_to_string(&mut text)?;
    let mut found = ovpn::read(&text, None)?;
    found.modernize();
    Ok(found)
}

pub fn wireguard(place: &Place, private_key: &str) -> WireGuard {
    WireGuard {
        private_key: private_key.to_owned(),
        addresses: vec![ADDRESS.into()],
        dns: DNS.map(str::to_owned).to_vec(),
        peers: vec![Peer { public_key: place.pub_key.clone(), allowed: vec!["0.0.0.0/0".into()], endpoint: Some(format!("{}:{PORT}", place.connection_name)), keepalive: Some(25), ..Peer::default() }],
        ..WireGuard::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"[{"country":"Vietnam","countryCode":"VN","region":"Asia Pacific","load":21,"location":"Ho Chi Minh City","connectionName":"vn-hcm.prod.surfshark.com","pubKey":"xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=","tags":["physical"],"info":[]},
        {"country":"Albania","countryCode":"AL","load":5,"location":"Tirana","connectionName":"al-tia.prod.surfshark.com","pubKey":"k","type":"generic"},
        {"country":"X","connectionName":"evil.example"},{"country":"Y","connectionName":"a b.surfshark.com"}]"#;

    #[test]
    fn only_their_own_servers_are_listed() {
        let places = parse(LIST.as_bytes()).unwrap();
        assert_eq!(places.iter().map(Place::title).collect::<Vec<_>>(), ["Albania - Tirana", "Vietnam - Ho Chi Minh City"]);
        assert!(parse(b"[]").is_err() && parse(b"<html>").is_err());
        let found = wireguard(&places[1], "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=");
        assert_eq!(crate::wireguard::read(&found.text(true)).unwrap(), found);
    }

    #[test]
    fn profiles_come_out_of_the_archive() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("a.zip");
        let mut writer = zip::ZipWriter::new(std::fs::File::create(&file).unwrap());
        writer.start_file("vn-hcm.prod.surfshark.com_udp.ovpn", zip::write::SimpleFileOptions::default()).unwrap();
        std::io::Write::write_all(&mut writer, b"client\ndev tun\nremote vn-hcm.prod.surfshark.com 1194\ncipher AES-256-CBC\nup x\n").unwrap();
        writer.finish().unwrap();
        let places = parse(LIST.as_bytes()).unwrap();
        let found = openvpn(&file, &places[1], false).unwrap();
        assert_eq!(found.dropped, ["up"]);
        assert!(!found.needs_tap() && openvpn(&file, &places[1], true).is_err());
    }
}
