//! Xem phông chữ: trang mẫu, rồi bảng mọi ký tự.

use std::fmt::Write;

use anyhow::{Result, bail};
use resvg::usvg::fontdb;
use ttf_parser::{Face, GlyphId, OutlineBuilder, PlatformId};

use super::Vector;
use crate::{Content, Opened};

/// Số ô mỗi chiều của bảng ký tự.
const ACROSS: usize = 16;
const CELL: f32 = 60.0;

struct Outline(String);

impl OutlineBuilder for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        let _ = write!(self.0, "M{x} {y}");
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let _ = write!(self.0, "L{x} {y}");
    }

    fn quad_to(&mut self, a: f32, b: f32, x: f32, y: f32) {
        let _ = write!(self.0, "Q{a} {b} {x} {y}");
    }

    fn curve_to(&mut self, a: f32, b: f32, c: f32, d: f32, x: f32, y: f32) {
        let _ = write!(self.0, "C{a} {b} {c} {d} {x} {y}");
    }

    fn close(&mut self) {
        self.0.push('Z');
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;")
}

/// Phông ký hiệu cũ đặt hình ở vùng riêng F000 và không có bảng Unicode.
fn glyph(face: &Face, code: u32) -> Option<GlyphId> {
    let tables = || face.tables().cmap.into_iter().flat_map(|c| c.subtables);
    let old = |code: u32| tables().filter(|s| s.platform_id == PlatformId::Windows && s.encoding_id == 0).find_map(|s| s.glyph_index(code));
    char::from_u32(code).and_then(|c| face.glyph_index(c)).or_else(|| old(code)).or_else(|| old(code + 0xf000)).filter(|g| g.0 != 0)
}

/// Một dòng chữ vẽ bằng nét của phông, để không lệ thuộc vào cách tra tên phông. Trả về bề rộng.
fn line(svg: &mut String, face: &Face, text: &str, x: f32, y: f32, size: f32) -> f32 {
    let scale = size / face.units_per_em() as f32;
    let mut at = 0.0;
    for c in text.chars() {
        let glyph = glyph(face, c as u32).unwrap_or(GlyphId(0));
        let mut outline = Outline(String::new());
        face.outline_glyph(glyph, &mut outline);
        if !outline.0.is_empty() {
            let _ = write!(svg, r#"<path transform="translate({} {y}) scale({scale} {})" d="{}"/>"#, x + at, -scale, outline.0);
        }
        at += face.glyph_hor_advance(glyph).unwrap_or(0) as f32 * scale;
    }
    at
}

fn name_of(face: &Face) -> String {
    let names = face.names().into_iter().filter(|n| n.is_unicode());
    let find = |id: u16| names.clone().filter(|n| n.name_id == id).find_map(|n| n.to_string());
    find(4).or_else(|| find(1)).unwrap_or_else(|| "?".into())
}

fn sample(face: &Face, name: &str) -> Vec<u8> {
    let mut body = String::new();
    let (mut y, mut width) = (120.0, 1020f32);
    let has = |text: &str| text.chars().all(|c| c == ' ' || glyph(face, c as u32).is_some());
    let alphabet = ["ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz", "0123456789 .,:;!?@#%&amp;()[]{}"].map(|t| t.replace("&amp;", "&"));
    for text in &alphabet {
        width = width.max(line(&mut body, face, text, 40.0, y, 36.0));
        y += 52.0;
    }
    y += 16.0;
    let sentence = if has("ờổằữịđ") { "Do bạch kim rất quý, sẽ dùng để lắp vô xương – Tiếng Việt" } else { "The quick brown fox jumps over the lazy dog" };
    for size in [14.0, 20.0, 28.0, 40.0, 56.0, 76.0] {
        if width > 1500.0 {
            break;
        }
        y += size * 1.25;
        width = width.max(line(&mut body, face, sentence, 40.0, y, size));
    }
    page(name, width + 80.0, y + 60.0, &body, "")
}

/// `extra`: chữ nhỏ ghi bằng phông của máy.
fn page(name: &str, width: f32, height: f32, body: &str, extra: &str) -> Vec<u8> {
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}"><rect width="100%" height="100%" fill="#fff"/><text x="40" y="48" font-family="Segoe UI, Helvetica, Arial" font-size="20" fill="#555">{}</text><g fill="#111">{body}</g><g font-family="Segoe UI, Helvetica, Arial" font-size="10" fill="#888" text-anchor="middle">{extra}</g></svg>"##,
        escape(name)
    )
    .into_bytes()
}

fn charts(face: &Face, name: &str) -> Vec<(Option<String>, Vec<u8>)> {
    let mut characters = Vec::new();
    for table in face.tables().cmap.into_iter().flat_map(|c| c.subtables).filter(|s| s.is_unicode() || s.platform_id == PlatformId::Windows && s.encoding_id == 0) {
        table.codepoints(|c| characters.push(c));
    }
    characters.retain(|c| *c > 32 && glyph(face, *c).is_some());
    characters.sort_unstable();
    characters.dedup();
    let pages = characters.chunks(ACROSS * ACROSS).map(|page_characters| {
        let (mut body, mut codes) = (String::new(), String::new());
        for (index, code) in page_characters.iter().enumerate() {
            let (left, top) = (40.0 + (index % ACROSS) as f32 * CELL, 80.0 + (index / ACROSS) as f32 * (CELL + 14.0));
            let Some(c) = char::from_u32(*code) else { continue };
            let width = glyph(face, *code).and_then(|g| face.glyph_hor_advance(g)).unwrap_or(0) as f32 * 30.0 / face.units_per_em() as f32;
            line(&mut body, face, &c.to_string(), left + (CELL - width) / 2.0, top + 38.0, 30.0);
            let _ = write!(codes, r#"<text x="{}" y="{}">{code:04X}</text>"#, left + CELL / 2.0, top + 58.0);
        }
        let rows = page_characters.len().div_ceil(ACROSS) as f32;
        let (first, last) = (page_characters[0], page_characters[page_characters.len() - 1]);
        (Some(format!("U+{first:04X}–{last:04X}")), page(name, 80.0 + ACROSS as f32 * CELL, 110.0 + rows * (CELL + 14.0), &body, &codes))
    });
    pages.collect()
}

pub fn open(data: Vec<u8>) -> Result<Opened> {
    let mut sources = Vec::new();
    for index in 0..ttf_parser::fonts_in_collection(&data).unwrap_or(1) {
        let Ok(face) = Face::parse(&data, index) else { continue };
        let name = name_of(&face);
        sources.push((Some(name.clone()), sample(&face, &name)));
        sources.extend(charts(&face, &name));
    }
    if sources.is_empty() {
        bail!("not a font");
    }
    let mut options = fc_engine::image_io::svg_options(None);
    let database: &mut fontdb::Database = options.fontdb_mut();
    database.load_system_fonts();
    Ok(Content::Pages(Box::new(Vector { sources, options })).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Pages;

    #[cfg(windows)]
    #[test]
    fn fonts_show_a_sample_and_all_characters() {
        let fonts = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("Fonts");
        for (file, least) in [("arial.ttf", 10), ("webdings.ttf", 2)] {
            let Content::Pages(mut pages) = open(std::fs::read(fonts.join(file)).unwrap()).unwrap().content else { panic!() };
            assert!(pages.count() >= least, "{file} {}", pages.count());
            for index in [0, 1] {
                let image = Pages::render(&mut *pages, index, 0.5).unwrap();
                assert!(image.pixels().filter(|p| p.0[0] < 100).count() > 500, "{file} {index}");
            }
        }
    }
}
