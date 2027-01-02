//! Cấu hình WireGuard: đọc, kiểm, viết lại; và tạo cặp khoá.

use std::net::IpAddr;

use anyhow::{Context, Result, bail, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use curve25519_dalek::montgomery::MontgomeryPoint;
use fc_model::lang::tr;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Peer {
    pub public_key: String,
    pub preshared_key: Option<String>,
    pub allowed: Vec<String>,
    pub endpoint: Option<String>,
    pub keepalive: Option<u16>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WireGuard {
    pub private_key: String,
    pub addresses: Vec<String>,
    /// Địa chỉ máy chủ tên miền, hoặc đuôi tên miền để tìm.
    pub dns: Vec<String>,
    pub mtu: Option<u16>,
    pub port: Option<u16>,
    pub peers: Vec<Peer>,
    /// Tên các dòng đã bỏ, như lệnh chạy lúc nối.
    pub dropped: Vec<String>,
}

fn is_key(text: &str) -> bool {
    text.len() == 44 && STANDARD.decode(text).is_ok_and(|k| k.len() == 32)
}

fn is_network(text: &str) -> bool {
    let (address, length) = text.split_once('/').map_or((text, None), |(a, l)| (a, Some(l)));
    let Ok(address) = address.parse::<IpAddr>() else { return false };
    length.is_none_or(|l| l.parse::<u8>().is_ok_and(|l| l <= if address.is_ipv4() { 32 } else { 128 }))
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.len() <= 253 && text.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
}

fn is_endpoint(text: &str) -> bool {
    let Some((host, port)) = text.rsplit_once(':') else { return false };
    let inner = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    port.parse::<u16>().is_ok_and(|p| p > 0) && inner.map_or_else(|| is_name(host), |h| h.parse::<std::net::Ipv6Addr>().is_ok())
}

pub fn read(text: &str) -> Result<WireGuard> {
    let mut found = WireGuard::default();
    let mut section = "";
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("[Interface]") {
            section = "interface";
            continue;
        } else if line.eq_ignore_ascii_case("[Peer]") {
            section = "peer";
            found.peers.push(Peer::default());
            continue;
        }
        let wrong = || format!("{}: {line}", tr("This line is wrong", "Dòng này sai"));
        let (name, value) = line.split_once('=').map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim())).with_context(wrong)?;
        let list = || value.split(',').map(str::trim).filter(|v| !v.is_empty()).map(str::to_owned).collect::<Vec<_>>();
        let good = match (section, name.as_str(), found.peers.last_mut()) {
            ("interface", "privatekey", _) => {
                found.private_key = value.to_owned();
                is_key(value)
            }
            ("interface", "address", _) => {
                found.addresses.extend(list());
                found.addresses.iter().all(|a| is_network(a))
            }
            ("interface", "dns", _) => {
                found.dns.extend(list());
                found.dns.iter().all(|d| d.parse::<IpAddr>().is_ok() || is_name(d))
            }
            ("interface", "mtu", _) => {
                found.mtu = value.parse().ok();
                found.mtu.is_some_and(|m| m >= 576)
            }
            ("interface", "listenport", _) => {
                found.port = value.parse().ok();
                found.port.is_some()
            }
            ("peer", "publickey", Some(peer)) => {
                peer.public_key = value.to_owned();
                is_key(value)
            }
            ("peer", "presharedkey", Some(peer)) => {
                peer.preshared_key = Some(value.to_owned());
                is_key(value)
            }
            ("peer", "allowedips", Some(peer)) => {
                peer.allowed.extend(list());
                peer.allowed.iter().all(|a| is_network(a))
            }
            ("peer", "endpoint", Some(peer)) => {
                peer.endpoint = Some(value.to_owned());
                is_endpoint(value)
            }
            ("peer", "persistentkeepalive", Some(peer)) => {
                peer.keepalive = if value.eq_ignore_ascii_case("off") { None } else { value.parse().ok() };
                value.eq_ignore_ascii_case("off") || peer.keepalive.is_some()
            }
            ("", ..) => bail!("{}", tr("This is not a WireGuard profile.", "Đây không phải cấu hình WireGuard.")),
            _ => {
                found.dropped.push(line.split('=').next().unwrap_or_default().trim().to_owned());
                true
            }
        };
        ensure!(good, wrong());
    }
    ensure!(is_key(&found.private_key) && !found.addresses.is_empty() && !found.peers.is_empty() && found.peers.iter().all(|p| is_key(&p.public_key)), "{}", tr("This is not a WireGuard profile.", "Đây không phải cấu hình WireGuard."));
    Ok(found)
}

impl WireGuard {
    /// `strict`: WireGuard tự chặn mọi đường khác khi mạng "0.0.0.0/0" để nguyên; tách làm đôi thì nó không chặn.
    pub fn text(&self, strict: bool) -> String {
        let mut text = format!("[Interface]\nPrivateKey = {}\nAddress = {}\n", self.private_key, self.addresses.join(", "));
        if !self.dns.is_empty() {
            text.push_str(&format!("DNS = {}\n", self.dns.join(", ")));
        }
        if let Some(mtu) = self.mtu {
            text.push_str(&format!("MTU = {mtu}\n"));
        }
        if let Some(port) = self.port {
            text.push_str(&format!("ListenPort = {port}\n"));
        }
        for peer in &self.peers {
            text.push_str(&format!("\n[Peer]\nPublicKey = {}\n", peer.public_key));
            if let Some(key) = &peer.preshared_key {
                text.push_str(&format!("PresharedKey = {key}\n"));
            }
            let allowed: Vec<&str> = peer.allowed.iter().flat_map(|a| match a.as_str() {
                "0.0.0.0/0" if !strict => vec!["0.0.0.0/1", "128.0.0.0/1"],
                "::/0" if !strict => vec!["::/1", "8000::/1"],
                other => vec![other],
            }).collect();
            if !allowed.is_empty() {
                text.push_str(&format!("AllowedIPs = {}\n", allowed.join(", ")));
            }
            if let Some(endpoint) = &peer.endpoint {
                text.push_str(&format!("Endpoint = {endpoint}\n"));
            }
            if let Some(keepalive) = peer.keepalive {
                text.push_str(&format!("PersistentKeepalive = {keepalive}\n"));
            }
        }
        text
    }

    /// Mọi đường mạng đều đi qua đây.
    pub fn takes_everything(&self) -> bool {
        self.peers.iter().any(|p| p.allowed.iter().any(|a| a == "0.0.0.0/0") || ["0.0.0.0/1", "128.0.0.0/1"].iter().all(|h| p.allowed.iter().any(|a| a == h)))
    }
}

/// Khoá riêng mới, viết bằng Base64.
pub fn new_key() -> Result<String> {
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("{e}"))?;
    key[0] &= 248;
    key[31] = key[31] & 127 | 64;
    Ok(STANDARD.encode(key))
}

pub fn public_of(private_key: &str) -> Result<String> {
    let bytes = STANDARD.decode(private_key)?;
    let key: [u8; 32] = bytes.try_into().ok().context("key length")?;
    Ok(STANDARD.encode(MontgomeryPoint::mul_base_clamped(key).as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[Interface]\nPrivateKey = yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=\nAddress = 10.14.0.2/16\nDNS = 162.252.172.57, 149.154.159.92\nPostUp = calc.exe\n\n[Peer] \nPublicKey = xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\nAllowedIPs = 0.0.0.0/0, ::/0\nEndpoint = vn-hcm.prod.surfshark.com:51820 # ghi chú\n";

    #[test]
    fn keys_match_the_known_pair() {
        // Cặp khoá mẫu trong tài liệu của WireGuard.
        assert_eq!(public_of("yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=").unwrap(), "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=");
        let key = new_key().unwrap();
        assert!(is_key(&key) && key != new_key().unwrap() && is_key(&public_of(&key).unwrap()));
    }

    #[test]
    fn profiles_are_read_without_their_commands() {
        let found = read(SAMPLE).unwrap();
        assert_eq!(found.dropped, ["PostUp"]);
        assert!(found.takes_everything());
        let text = found.text(true);
        assert!(!text.contains("calc") && text.contains("AllowedIPs = 0.0.0.0/0, ::/0\n") && text.contains("Endpoint = vn-hcm.prod.surfshark.com:51820\n"));
        assert_eq!(read(&text).unwrap(), WireGuard { dropped: Vec::new(), ..found.clone() });
        let split = read(&found.text(false)).unwrap();
        assert_eq!(split.peers[0].allowed, ["0.0.0.0/1", "128.0.0.0/1", "::/1", "8000::/1"]);
        assert!(split.takes_everything());
    }

    #[test]
    fn wrong_values_are_refused() {
        for (from, to) in [("10.14.0.2/16", "10.14.0.2/33"), ("51820", "99999"), ("xTIBA5", "x"), ("162.252.172.57", "a b"), ("[Interface]", "x = 1"), ("0.0.0.0/0", "all")] {
            assert!(read(&SAMPLE.replace(from, to)).is_err(), "{from}");
        }
        assert!(read("").is_err());
    }
}
