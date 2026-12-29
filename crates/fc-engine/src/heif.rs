//! Đóng gói và đọc HEIC. ffmpeg nén và giải nén được HEVC nhưng không ghi được loại file này,
//! và khi đọc ảnh ghép từ nhiều ô (ảnh iPhone) thì chỉ lấy một ô.

use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use image::RgbImage;

/// Cạnh dài nhất của một ô; bộ giải mã phần cứng thường không nhận hơn 4096.
const LARGEST: u32 = 4096;
const TILE: u32 = 2048;
/// HEVC không nén được ảnh quá nhỏ.
const SMALLEST: u32 = 64;

/// Cách chia một ảnh thành các ô bằng nhau.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tiling {
    pub width: u32,
    pub height: u32,
    pub tile: (u32, u32),
    pub columns: u32,
    pub rows: u32,
}

impl Tiling {
    /// Màu lưu thưa một nửa (4:2:0) nên kích thước phải chẵn; ảnh lẻ mất một hàng điểm ảnh ở mép.
    pub fn new(width: u32, height: u32) -> Tiling {
        let even = |size: u32| if size < 2 { size } else { size / 2 * 2 };
        let (width, height) = (even(width), even(height));
        if width.max(height) <= LARGEST {
            let tile = (width.max(SMALLEST), height.max(SMALLEST));
            return Tiling { width, height, tile, columns: 1, rows: 1 };
        }
        Tiling { width, height, tile: (TILE, TILE), columns: width.div_ceil(TILE), rows: height.div_ceil(TILE) }
    }

    pub fn count(&self) -> u32 {
        self.columns * self.rows
    }

    fn is_plain(&self) -> bool {
        self.count() == 1 && self.tile == (self.width, self.height)
    }

    /// Cắt cho chẵn, hoặc kéo dài các điểm ở mép cho đủ ô.
    pub fn fit(&self, image: RgbImage) -> RgbImage {
        let (width, height) = (self.tile.0 * self.columns, self.tile.1 * self.rows);
        if image.dimensions() == (width, height) {
            return image;
        }
        RgbImage::from_fn(width, height, |x, y| *image.get_pixel(x.min(self.width - 1), y.min(self.height - 1)))
    }

    /// Bộ lọc ffmpeg đổi hệ màu rồi tách mỗi ô thành một khung hình.
    pub fn filter(&self) -> String {
        let mut filter = "scale=out_color_matrix=smpte170m:out_range=pc,format=yuv420p".to_owned();
        if self.count() > 1 {
            filter += &format!(",untile={}x{}", self.columns, self.rows);
        }
        filter
    }
}

fn u16_at(data: &[u8], at: usize) -> Result<u16> {
    Ok(u16::from_be_bytes(data.get(at..at + 2).context("truncated file")?.try_into()?))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32> {
    Ok(u32::from_be_bytes(data.get(at..at + 4).context("truncated file")?.try_into()?))
}

/// Các hộp nằm cạnh nhau trong `data`: tên, vị trí nội dung, nội dung.
fn boxes(data: &[u8]) -> Vec<([u8; 4], usize, &[u8])> {
    let mut list = Vec::new();
    let mut at = 0;
    while let Ok(size) = u32_at(data, at) {
        let Some(name) = data.get(at + 4..at + 8) else { break };
        let (header, size) = match size {
            0 => (8, data.len() - at),
            1 => match (u32_at(data, at + 8), u32_at(data, at + 12)) {
                (Ok(high), Ok(low)) => (16, ((high as u64) << 32 | low as u64) as usize),
                _ => break,
            },
            size => (8, size as usize),
        };
        let Some(content) = at.checked_add(size).and_then(|end| data.get(at + header..end)) else { break };
        list.push((name.try_into().expect("4 byte"), at + header, content));
        at += size;
    }
    list
}

fn child<'a>(data: &'a [u8], name: &[u8; 4]) -> Result<&'a [u8]> {
    boxes(data).into_iter().find(|b| b.0 == *name).map(|b| b.2).with_context(|| format!("missing box {}", String::from_utf8_lossy(name)))
}

/// Cấu hình bộ giải mã và dữ liệu từng khung hình trong file MP4 mà ffmpeg vừa ghi.
fn samples(mp4: &[u8]) -> Result<(&[u8], Vec<&[u8]>)> {
    let mut table = mp4;
    for name in [b"moov", b"trak", b"mdia", b"minf", b"stbl"] {
        table = child(table, name)?;
    }
    // Hộp hvc1 có 78 byte mô tả trước các hộp con; stsd có 8 byte đầu.
    let entry = child(child(table, b"stsd")?.get(8..).context("bad stsd")?, b"hvc1")?;
    let configuration = child(entry.get(78..).context("bad hvc1")?, b"hvcC")?;
    let sizes = child(table, b"stsz")?;
    let (same, count) = (u32_at(sizes, 4)?, u32_at(sizes, 8)? as usize);
    // File chỉ có một luồng hình nên các khung nằm sát nhau trong mdat.
    let mut rest = child(mp4, b"mdat")?;
    let mut list = Vec::new();
    for index in 0..count {
        let size = if same > 0 { same } else { u32_at(sizes, 12 + index * 4)? } as usize;
        let (sample, after) = rest.split_at_checked(size).context("bad sample size")?;
        list.push(sample);
        rest = after;
    }
    Ok((configuration, list))
}

fn boxed(name: &[u8; 4], content: &[u8]) -> Vec<u8> {
    let mut out = (content.len() as u32 + 8).to_be_bytes().to_vec();
    out.extend(name);
    out.extend(content);
    out
}

/// Hộp có thêm một byte phiên bản và ba byte cờ.
fn full(name: &[u8; 4], version: u8, flags: u32, content: &[u8]) -> Vec<u8> {
    let mut inner = (((version as u32) << 24) | flags).to_be_bytes().to_vec();
    inner.extend(content);
    boxed(name, &inner)
}

fn words(values: &[u16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

struct Item<'a> {
    kind: &'static [u8; 4],
    data: std::borrow::Cow<'a, [u8]>,
    hidden: bool,
    /// Số thứ tự thuộc tính (từ 1); bit 0x80 nghĩa là bắt buộc phải hiểu.
    properties: Vec<u8>,
}

/// Đóng gói các ô đã nén (file MP4 của ffmpeg) thành một file HEIC.
pub fn build(mp4: &[u8], tiling: &Tiling, icc: Option<&[u8]>, exif: Option<&[u8]>) -> Result<Vec<u8>> {
    let (configuration, tiles) = samples(mp4)?;
    ensure!(tiles.len() == tiling.count() as usize, "ffmpeg wrote {} tiles instead of {}", tiles.len(), tiling.count());
    let size = |(width, height): (u32, u32)| full(b"ispe", 0, 0, &[width.to_be_bytes(), height.to_be_bytes()].concat());

    let mut properties = vec![
        boxed(b"hvcC", configuration),
        size(tiling.tile),
        full(b"pixi", 0, 0, &[3, 8, 8, 8]),
        // Màu gốc sRGB, ma trận BT.601, đủ dải sáng.
        boxed(b"colr", &[b"nclx".as_slice(), &words(&[1, 13, 6]), &[0x80]].concat()),
    ];
    let mut shown = vec![3, 4];
    if let Some(icc) = icc {
        properties.push(boxed(b"colr", &[b"prof".as_slice(), icc].concat()));
        shown.push(properties.len() as u8);
    }

    let plain = tiling.is_plain();
    let mut items: Vec<Item> = tiles
        .iter()
        .map(|tile| Item { kind: b"hvc1", data: (*tile).into(), hidden: !plain, properties: vec![0x81, 2] })
        .collect();
    let mut references = Vec::new();
    if plain {
        items[0].properties.extend(&shown);
    } else {
        properties.push(size((tiling.width, tiling.height)));
        shown.insert(0, properties.len() as u8);
        let mut grid = vec![0, 1, tiling.rows as u8 - 1, tiling.columns as u8 - 1];
        grid.extend(tiling.width.to_be_bytes());
        grid.extend(tiling.height.to_be_bytes());
        items.push(Item { kind: b"grid", data: grid.into(), hidden: false, properties: shown });
        let count = tiles.len() as u16;
        let list: Vec<u16> = [count + 1, count].into_iter().chain(1..=count).collect();
        references.extend(boxed(b"dimg", &words(&list)));
    }
    let primary = items.len() as u16;
    if let Some(exif) = exif {
        // Bốn byte đầu là khoảng cách tới phần TIFF.
        let data = [&6u32.to_be_bytes(), b"Exif\0\0".as_slice(), exif].concat();
        items.push(Item { kind: b"Exif", data: data.into(), hidden: true, properties: Vec::new() });
        references.extend(boxed(b"cdsc", &words(&[primary + 1, 1, primary])));
    }

    let mut information = words(&[items.len() as u16]);
    let mut association = Vec::new();
    let mut associated = 0u32;
    for (index, item) in items.iter().enumerate() {
        let id = index as u16 + 1;
        let mut entry = words(&[id, 0]);
        entry.extend(item.kind);
        entry.push(0);
        information.extend(full(b"infe", 2, item.hidden as u32, &entry));
        if !item.properties.is_empty() {
            associated += 1;
            association.extend(words(&[id]));
            association.push(item.properties.len() as u8);
            association.extend(&item.properties);
        }
    }
    let association = [associated.to_be_bytes().as_slice(), &association].concat();

    let file_type = boxed(b"ftyp", b"heic\0\0\0\0mif1heic");
    let meta = |start: u32| {
        let mut locations = vec![0x44, 0x00];
        locations.extend(words(&[items.len() as u16]));
        let mut offset = start;
        for (index, item) in items.iter().enumerate() {
            locations.extend(words(&[index as u16 + 1, 0, 1]));
            locations.extend(offset.to_be_bytes());
            locations.extend((item.data.len() as u32).to_be_bytes());
            offset += item.data.len() as u32;
        }
        let mut handler = vec![0; 4];
        handler.extend(b"pict");
        handler.extend([0; 13]);
        let mut content = full(b"hdlr", 0, 0, &handler);
        content.extend(full(b"pitm", 0, 0, &words(&[primary])));
        content.extend(full(b"iloc", 0, 0, &locations));
        content.extend(full(b"iinf", 0, 0, &information));
        if !references.is_empty() {
            content.extend(full(b"iref", 0, 0, &references));
        }
        content.extend(boxed(b"iprp", &[boxed(b"ipco", &properties.concat()), full(b"ipma", 0, 0, &association)].concat()));
        full(b"meta", 0, 0, &content)
    };
    // Vị trí dữ liệu phụ thuộc độ dài phần mô tả, mà độ dài đó không đổi theo vị trí.
    let start = file_type.len() + meta(0).len() + 8;
    let mut out = file_type;
    out.extend(meta(start as u32));
    out.extend((items.iter().map(|i| i.data.len()).sum::<usize>() as u32 + 8).to_be_bytes());
    out.extend(b"mdat");
    items.iter().for_each(|i| out.extend(i.data.iter()));
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Turn {
    /// Số lần xoay 90 độ ngược chiều kim đồng hồ.
    Rotate(u8),
    /// Lật trái phải; `false` là lật trên dưới.
    Mirror(bool),
}

/// Ảnh chính trong một file HEIC.
#[derive(Debug, Default, PartialEq)]
pub struct Layout {
    /// Mã các ô, cũng là mã luồng hình trong ffmpeg.
    tiles: Vec<u32>,
    columns: usize,
    /// Kích thước sau khi ghép; `None` khi không phải ảnh ghép.
    size: Option<(u32, u32)>,
    turns: Vec<Turn>,
    pub icc: Option<Vec<u8>>,
    pub exif: Option<Vec<u8>>,
}

struct Location {
    in_idat: bool,
    extents: Vec<(usize, usize)>,
}

fn locations(content: &[u8]) -> Result<Vec<(u32, Location)>> {
    let version = *content.first().context("bad iloc")?;
    let sizes = u16_at(content, 4)?;
    let width = |shift: u16| (sizes >> shift & 15) as usize;
    let (offset_size, length_size, base_size) = (width(12), width(8), width(4));
    let index_size = if version == 0 { 0 } else { width(0) };
    let mut at = 6;
    let mut number = |size: usize| -> Result<usize> {
        let bytes = content.get(at..at + size).context("truncated iloc")?;
        at += size;
        Ok(bytes.iter().fold(0u64, |value, byte| value << 8 | *byte as u64) as usize)
    };
    let id_size = if version < 2 { 2 } else { 4 };
    let count = number(id_size)?;
    let mut list = Vec::new();
    for _ in 0..count {
        let id = number(id_size)? as u32;
        let method = if version == 0 { 0 } else { number(2)? & 15 };
        number(2)?;
        let base = number(base_size)?;
        let mut extents = Vec::new();
        for _ in 0..number(2)? {
            number(index_size)?;
            extents.push((base.saturating_add(number(offset_size)?), number(length_size)?));
        }
        list.push((id, Location { in_idat: method == 1, extents }));
    }
    Ok(list)
}

pub fn read(file: &[u8]) -> Result<Layout> {
    let meta = child(file, b"meta")?.get(4..).context("bad meta")?;
    let id_at = |data: &[u8], at: usize, wide: bool| if wide { u32_at(data, at) } else { u16_at(data, at).map(u32::from) };

    let content = child(meta, b"pitm")?;
    let primary = id_at(content, 4, content.first() != Some(&0))?;

    let content = child(meta, b"iinf")?;
    let entries = content.get(if content.first() == Some(&0) { 6 } else { 8 }..).context("bad iinf")?;
    let mut kinds = Vec::new();
    for (_, _, entry) in boxes(entries) {
        let wide = entry.first() == Some(&3);
        let at = if wide { 10 } else { 8 };
        kinds.push((id_at(entry, 4, wide)?, entry.get(at..at + 4).context("bad infe")?));
    }
    let kind_of = |id: u32| kinds.iter().find(|k| k.0 == id).map(|k| k.1).unwrap_or_default();

    let located = locations(child(meta, b"iloc")?)?;
    let idat = child(meta, b"idat").unwrap_or_default();
    let data_of = |id: u32| -> Result<Vec<u8>> {
        let location = &located.iter().find(|l| l.0 == id).context("item without data")?.1;
        let source = if location.in_idat { idat } else { file };
        let mut data = Vec::new();
        for (offset, length) in &location.extents {
            data.extend(offset.checked_add(*length).and_then(|end| source.get(*offset..end)).context("item outside the file")?);
        }
        Ok(data)
    };

    // Quan hệ giữa các mục: loại, từ mục nào, tới những mục nào.
    let mut references = Vec::new();
    if let Ok(content) = child(meta, b"iref") {
        let wide = content.first() != Some(&0);
        let step = if wide { 4 } else { 2 };
        for (kind, _, entry) in boxes(content.get(4..).unwrap_or_default()) {
            let count = u16_at(entry, step)? as usize;
            let targets = (0..count).map(|i| id_at(entry, step + 2 + i * step, wide)).collect::<Result<Vec<_>>>()?;
            references.push((kind, id_at(entry, 0, wide)?, targets));
        }
    }

    let mut layout = Layout { tiles: vec![primary], columns: 1, ..Layout::default() };
    if kind_of(primary) == b"grid" {
        let grid = data_of(primary)?;
        let wide = *grid.get(1).context("bad grid")? & 1 != 0;
        let (rows, columns) = (*grid.get(2).context("bad grid")? as usize + 1, *grid.get(3).context("bad grid")? as usize + 1);
        layout.size = Some((id_at(&grid, 4, wide)?, id_at(&grid, if wide { 8 } else { 6 }, wide)?));
        layout.columns = columns;
        layout.tiles = references.iter().find(|r| r.0 == *b"dimg" && r.1 == primary).context("grid without tiles")?.2.clone();
        ensure!(layout.tiles.len() == rows * columns, "{} tiles for a {columns}x{rows} grid", layout.tiles.len());
    }
    if let Some(tile) = layout.tiles.iter().find(|t| kind_of(**t) != b"hvc1") {
        bail!("unsupported image item {}", String::from_utf8_lossy(kind_of(*tile)));
    }

    let container = child(meta, b"iprp")?;
    let properties = boxes(child(container, b"ipco")?);
    for (_, _, content) in boxes(container).into_iter().filter(|b| b.0 == *b"ipma") {
        let (wide_id, wide_index) = (content.first() != Some(&0), content.get(3).is_some_and(|f| f & 1 != 0));
        let mut at = 8;
        for _ in 0..u32_at(content, 4)? {
            let id = id_at(content, at, wide_id)?;
            at += if wide_id { 4 } else { 2 };
            let count = *content.get(at).context("bad ipma")? as usize;
            at += 1;
            for _ in 0..count {
                let index = if wide_index { u16_at(content, at)? as usize & 0x7fff } else { *content.get(at).context("bad ipma")? as usize & 0x7f };
                at += if wide_index { 2 } else { 1 };
                let Some((name, _, value)) = index.checked_sub(1).and_then(|i| properties.get(i)).filter(|_| id == primary) else { continue };
                match (name, value.first()) {
                    (b"irot", Some(angle)) => layout.turns.push(Turn::Rotate(angle & 3)),
                    (b"imir", Some(axis)) => layout.turns.push(Turn::Mirror(axis & 1 == 0)),
                    (b"colr", _) if value.starts_with(b"prof") || value.starts_with(b"rICC") => layout.icc = Some(value[4..].to_vec()),
                    _ => {}
                }
            }
        }
    }

    let described = |id: u32| references.iter().any(|r| r.0 == *b"cdsc" && r.1 == id && r.2.contains(&primary));
    if let Some((id, _)) = kinds.iter().find(|(id, kind)| *kind == b"Exif" && described(*id)) {
        layout.exif = data_of(*id).ok().and_then(|data| {
            let start = u32_at(&data, 0).ok()? as usize + 4;
            data.get(start..).filter(|e| !e.is_empty()).map(<[u8]>::to_vec)
        });
    }
    Ok(layout)
}

pub fn read_file(path: &Path) -> Result<Layout> {
    read(&std::fs::read(path)?)
}

impl Layout {
    /// Ảnh không cần xoay hay lật.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn is_upright(&self) -> bool {
        self.turns.is_empty()
    }

    /// Bộ lọc ffmpeg ghép các ô, bỏ phần thừa ở mép rồi xoay cho đúng chiều.
    pub fn graph(&self) -> String {
        let mut graph: String = self.tiles.iter().map(|id| format!("[0:i:{id}]")).collect();
        if self.tiles.len() > 1 {
            graph += &format!("xstack=inputs={}:grid={}x{},", self.tiles.len(), self.columns, self.tiles.len() / self.columns);
        }
        if let Some((width, height)) = self.size {
            graph += &format!("crop={width}:{height}:0:0:exact=1,");
        }
        for turn in &self.turns {
            graph += match turn {
                Turn::Rotate(1) => "transpose=2,",
                Turn::Rotate(2) => "hflip,vflip,",
                Turn::Rotate(3) => "transpose=1,",
                Turn::Rotate(_) => "",
                Turn::Mirror(true) => "vflip,",
                Turn::Mirror(false) => "hflip,",
            };
        }
        graph + "format=rgb24"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiling() {
        let small = Tiling::new(1501, 1001);
        assert_eq!((small.width, small.height, small.tile), (1500, 1000, (1500, 1000)));
        assert!(small.is_plain());
        let icon = Tiling::new(1, 33);
        assert_eq!((icon.width, icon.height, icon.tile, icon.is_plain()), (1, 32, (64, 64), false));
        let large = Tiling::new(8064, 6048);
        assert_eq!((large.columns, large.rows, large.count()), (4, 3, 12));
        assert!(large.filter().ends_with("untile=4x3"));
    }

    #[test]
    fn graph_joins_crops_and_turns() {
        let layout = Layout { tiles: vec![1, 2, 3, 4], columns: 2, size: Some((1000, 900)), turns: vec![Turn::Rotate(3)], ..Layout::default() };
        assert_eq!(layout.graph(), "[0:i:1][0:i:2][0:i:3][0:i:4]xstack=inputs=4:grid=2x2,crop=1000:900:0:0:exact=1,transpose=1,format=rgb24");
        let single = Layout { tiles: vec![7], columns: 1, ..Layout::default() };
        assert_eq!(single.graph(), "[0:i:7]format=rgb24");
    }

    #[test]
    fn broken_files_are_refused() {
        assert!(read(b"").is_err());
        assert!(read(&boxed(b"meta", &[0; 40])).is_err());
        assert!(boxes(&[0, 0, 0, 1, b'a', b'b', b'c', b'd']).is_empty());
        assert!(boxes(&[0, 0, 0, 2, b'a', b'b', b'c', b'd']).is_empty());
        // Hộp khai báo dài hơn file.
        assert!(boxes(&[0xff, 0xff, 0xff, 0xff, b'a', b'b', b'c', b'd']).is_empty());
    }
}
