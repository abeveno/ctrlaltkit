//! Trình bày lại JSON và XML mà không đổi nội dung: số dài, thứ tự khoá và cách viết chữ được giữ nguyên.

use anyhow::{Result, anyhow, bail};
use fc_model::lang::tr;

fn check(text: &str) -> Result<()> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).map(drop).map_err(|e| anyhow!("{} {}:{}. {e}", tr("This is not valid JSON, line", "JSON sai ở dòng"), e.line(), e.column()))
}

/// Từng phần của JSON, bỏ khoảng trắng giữa chúng.
fn tokens(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut list = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        match bytes[at] {
            b' ' | b'\t' | b'\n' | b'\r' => {
                at += 1;
                continue;
            }
            b'"' => {
                at += 1;
                while bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at += 1;
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => at += 1,
            _ => at += bytes[at..].iter().position(|b| b" \t\r\n,:{}[]\"".contains(b)).unwrap_or(bytes.len() - at),
        }
        list.push(&text[start..at]);
    }
    list
}

pub fn pretty_json(text: &str, unit: &str) -> Result<String> {
    check(text)?;
    let list = tokens(text);
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        (0..depth).for_each(|_| out.push_str(unit));
    };
    for (index, token) in list.iter().enumerate() {
        let next = list.get(index + 1).copied();
        match *token {
            "{" | "[" => {
                out.push_str(token);
                if !matches!(next, Some("}" | "]")) {
                    depth += 1;
                    line(&mut out, depth);
                }
            }
            "}" | "]" => {
                if !matches!(list.get(index.wrapping_sub(1)).copied(), Some("{" | "[")) {
                    depth = depth.saturating_sub(1);
                    line(&mut out, depth);
                }
                out.push_str(token);
            }
            "," => {
                out.push(',');
                line(&mut out, depth);
            }
            ":" => out.push_str(": "),
            other => out.push_str(other),
        }
    }
    Ok(out)
}

pub fn small_json(text: &str) -> Result<String> {
    check(text)?;
    Ok(tokens(text).concat())
}

/// Thụt các thẻ XML vào theo bậc. Thẻ có chữ bên trong được để nguyên, vì khoảng trắng ở đó là nội dung.
pub fn pretty_xml(text: &str, unit: &str) -> Result<String> {
    let mut pieces: Vec<&str> = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let length = if rest.starts_with('<') {
            let end = |mark: &str| rest.find(mark).map(|at| at + mark.len());
            let end = if rest.starts_with("<!--") { end("-->") } else if rest.starts_with("<![CDATA[") { end("]]>") } else if rest.starts_with("<?") { end("?>") } else { tag_end(rest) };
            end.ok_or_else(|| anyhow!(tr("A tag is never closed.", "Có một thẻ chưa đóng.")))?
        } else {
            rest.find('<').unwrap_or(rest.len())
        };
        pieces.push(&rest[..length]);
        rest = &rest[length..];
    }
    let opens = |p: &str| p.starts_with('<') && !p.starts_with("</") && !p.starts_with("<!") && !p.starts_with("<?") && !p.ends_with("/>");
    let is_text = |p: &str| (!p.starts_with('<') || p.starts_with("<![CDATA[")) && !p.trim().is_empty();
    let mut out = String::new();
    let mut depth = 0usize;
    let mut index = 0;
    while index < pieces.len() {
        let piece = pieces[index];
        if piece.trim().is_empty() {
            index += 1;
            continue;
        }
        let closes = piece.starts_with("</");
        if closes {
            if depth == 0 {
                bail!("{} {piece}", tr("This closing tag has no opening one:", "Thẻ đóng này không có thẻ mở:"));
            }
            depth -= 1;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        (0..depth).for_each(|_| out.push_str(unit));
        if opens(piece) {
            // Tới thẻ đóng của nó, xem có chữ nằm trực tiếp bên trong không.
            let (mut level, mut end, mut mixed) = (0usize, index, false);
            for (at, other) in pieces.iter().enumerate().skip(index) {
                if opens(other) {
                    level += 1;
                } else if other.starts_with("</") {
                    level -= 1;
                } else if level == 1 && is_text(other) {
                    mixed = true;
                }
                end = at;
                if level == 0 {
                    break;
                }
            }
            if mixed || end == index + 1 {
                out.push_str(&pieces[index..=end].concat());
                index = end + 1;
                continue;
            }
            depth += 1;
        }
        out.push_str(piece.trim());
        index += 1;
    }
    if depth > 0 {
        bail!(tr("A tag is never closed.", "Có một thẻ chưa đóng."));
    }
    Ok(out)
}

/// Dấu ">" nằm trong giá trị của thuộc tính không phải chỗ hết thẻ.
fn tag_end(text: &str) -> Option<usize> {
    let mut quote = None;
    for (at, byte) in text.bytes().enumerate() {
        match (quote, byte) {
            (None, b'>') => return Some(at + 1),
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), byte) if byte == open => quote = None,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_keeps_every_digit() {
        let text = r#"{"b":[1.00000000000000000001,{}, []],"a\"}":"x, y" , "c":null}"#;
        let pretty = pretty_json(text, "  ").unwrap();
        assert_eq!(pretty, "{\n  \"b\": [\n    1.00000000000000000001,\n    {},\n    []\n  ],\n  \"a\\\"}\": \"x, y\",\n  \"c\": null\n}");
        assert_eq!(small_json(&pretty).unwrap(), r#"{"b":[1.00000000000000000001,{},[]],"a\"}":"x, y","c":null}"#);
        assert!(pretty_json("{\"a\":}", " ").unwrap_err().to_string().contains('1'));
        assert!(pretty_json("", " ").is_err() && pretty_json("\"chưa xong", " ").is_err());
    }

    #[test]
    fn xml_keeps_text_together() {
        let text = "<?xml version=\"1.0\"?><a x=\"1>2\"><!-- y --><b>một <i>hai</i> ba</b><c/><d>\n</d></a>";
        assert_eq!(pretty_xml(text, "  ").unwrap(), "<?xml version=\"1.0\"?>\n<a x=\"1>2\">\n  <!-- y -->\n  <b>một <i>hai</i> ba</b>\n  <c/>\n  <d>\n  </d>\n</a>");
        assert!(pretty_xml("<a><b></a>", " ").is_err() && pretty_xml("</a>", " ").is_err() && pretty_xml("<a", " ").is_err());
    }
}
