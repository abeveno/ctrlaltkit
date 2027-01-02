//! Đổi cách viết của đoạn chữ đang chọn: Base64, mã trong địa chỉ web, ký tự HTML; và mã băm.

use anyhow::{Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE_NO_PAD};
use fc_model::lang::tr;
use md5::Digest;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Recode {
    ToBase64,
    FromBase64,
    ToUrl,
    FromUrl,
    ToHtml,
    FromHtml,
}

fn text_of(bytes: Vec<u8>) -> Result<String> {
    String::from_utf8(bytes).map_err(|_| anyhow!(tr("The decoded data is not text.", "Dữ liệu giải ra không phải chữ.")))
}

pub fn recode(text: &str, way: Recode) -> Result<String> {
    Ok(match way {
        Recode::ToBase64 => STANDARD.encode(text),
        Recode::FromBase64 => {
            let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
            let bare = compact.trim_end_matches('=');
            let bytes = STANDARD_NO_PAD.decode(bare).or_else(|_| URL_SAFE_NO_PAD.decode(bare)).map_err(|_| anyhow!(tr("This is not Base64.", "Đây không phải Base64.")))?;
            text_of(bytes)?
        }
        Recode::ToUrl => text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect(),
        Recode::FromUrl => {
            let bytes = text.as_bytes();
            let (mut out, mut at) = (Vec::with_capacity(bytes.len()), 0);
            while at < bytes.len() {
                let code = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit())).and_then(|d| u8::from_str_radix(d, 16).ok());
                out.push(code.unwrap_or(bytes[at]));
                at += if code.is_some() { 3 } else { 1 };
            }
            text_of(out)?
        }
        Recode::ToHtml => text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;"),
        Recode::FromHtml => from_html(text),
    })
}

fn from_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let found = rest.find(';').filter(|end| *end <= 10).and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                _ => {
                    let code = name.strip_prefix('#')?;
                    let code = match code.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => code.parse(),
                    };
                    char::from_u32(code.ok()?)?
                }
            };
            Some((c, end + 1))
        });
        let (c, length) = found.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[length..];
    }
    out + rest
}

/// Tên và mã băm của dữ liệu.
pub fn hashes(data: &[u8]) -> [(&'static str, String); 4] {
    let hex = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    [("MD5", hex(&md5::Md5::digest(data))), ("SHA-1", hex(&sha1::Sha1::digest(data))), ("SHA-256", hex(&sha2::Sha256::digest(data))), ("SHA-512", hex(&sha2::Sha512::digest(data)))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let text = "Tiếng Việt <b>&\"x\"</b> 100%";
        for (there, back) in [(Recode::ToBase64, Recode::FromBase64), (Recode::ToUrl, Recode::FromUrl), (Recode::ToHtml, Recode::FromHtml)] {
            let changed = recode(text, there).unwrap();
            assert!(changed != text && recode(&changed, back).unwrap() == text, "{there:?}");
        }
        assert_eq!(recode("YQ", Recode::FromBase64).unwrap(), "a");
        assert_eq!(recode("50% ế%C3%AA", Recode::FromUrl).unwrap(), "50% ếê");
        assert_eq!(recode("&#7871;&#x41; &lạ; &", Recode::FromHtml).unwrap(), "ếA &lạ; &");
        assert!(recode("!!", Recode::FromBase64).is_err() && recode("/w==", Recode::FromBase64).is_err());
        assert_eq!(hashes(b"abc")[0].1, "900150983cd24fb0d6963f7d28e17f72");
    }
}
