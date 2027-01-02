//! Biểu tượng (ICO), con trỏ (CUR, ANI) và biểu tượng nằm trong file chương trình (EXE, DLL).

use std::time::Duration;

use anyhow::{Context, Result, bail};
use image::{ImageFormat, RgbaImage};

use super::Bytes;
use crate::{Frame, Picture};

const ICON: u32 = 3;
const CURSOR: u32 = 1;

/// Từng cỡ của một biểu tượng, cỡ lớn trước, mỗi cỡ thành một file ICO riêng.
pub fn sizes(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    let data = Bytes(data);
    let kind = data.le16(2)?;
    if data.le16(0)? != 0 || !matches!(kind, 1 | 2) {
        bail!("not an icon");
    }
    let (mut found, mut total) = (Vec::new(), 0);
    for index in 0..data.le16(4)? as usize {
        let entry = data.slice(6 + index * 16, 16)?;
        let (length, offset) = (Bytes(entry).le32(8)? as usize, Bytes(entry).le32(12)? as usize);
        let Ok(image) = data.slice(offset, length) else { continue };
        // Nhiều mục cùng trỏ vào một chỗ: file cố ý làm đầy bộ nhớ.
        total += length;
        if total > data.0.len() * 2 {
            bail!("not an icon");
        }
        let side = |b: u8| if b == 0 { 256 } else { b as u32 };
        // Con trỏ ghi toạ độ điểm nóng vào chỗ số bit màu, nên đọc số bit từ chính ảnh.
        let depth = if image.starts_with(b"\x89PNG") { 32 } else { Bytes(image).le16(14).unwrap_or(0) };
        found.push((side(entry[0]) * side(entry[1]), depth, single(entry[0], entry[1], depth, image)));
    }
    if found.is_empty() {
        bail!("no icon");
    }
    found.sort_by_key(|(area, depth, _)| std::cmp::Reverse((*area, *depth)));
    Ok(found.into_iter().map(|f| f.2).collect())
}

/// File ICO có đúng một cỡ.
fn single(width: u8, height: u8, depth: u16, image: &[u8]) -> Vec<u8> {
    let mut file = vec![0, 0, 1, 0, 1, 0, width, height, 0, 0, 1, 0];
    file.extend(depth.to_le_bytes());
    file.extend((image.len() as u32).to_le_bytes());
    file.extend(22u32.to_le_bytes());
    file.extend(image);
    file
}

pub fn decode(icon: &[u8]) -> Result<RgbaImage> {
    if let Some(png) = icon.get(22..).filter(|d| d.starts_with(b"\x89PNG")) {
        return Ok(image::load_from_memory_with_format(png, ImageFormat::Png)?.into_rgba8());
    }
    let mut image = image::load_from_memory_with_format(icon, ImageFormat::Ico)?.into_rgba8();
    // Điểm vừa trong suốt vừa có màu nghĩa là đảo màu nền, như con trỏ chữ thập: vẽ thành đen để còn nhìn thấy.
    if Bytes(icon).le16(12)? < 32 {
        image.pixels_mut().filter(|p| p.0[3] == 0 && p.0[..3] != [0; 3]).for_each(|p| p.0 = [0, 0, 0, 255]);
    }
    Ok(image)
}

/// Con trỏ động.
pub fn animated(data: &[u8]) -> Result<Picture> {
    let (mut icons, mut rates, mut order, mut rate) = (Vec::new(), Vec::new(), Vec::new(), 10);
    let numbers = |chunk: &[u8]| chunk.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect::<Vec<_>>();
    let mut waiting = vec![data.get(12..).context("ANI")?];
    let mut room = crate::picture::MEMORY;
    while let Some(part) = waiting.pop() {
        let mut at = 0;
        while let Ok(header) = Bytes(part).slice(at, 8) {
            let length = Bytes(header).le32(4)? as usize;
            let body = part.get(at + 8..(at + 8).saturating_add(length).min(part.len())).unwrap_or_default();
            match &header[..4] {
                b"anih" => rate = Bytes(body).le32(28)?,
                b"rate" => rates = numbers(body),
                b"seq " => order = numbers(body),
                b"LIST" if body.starts_with(b"fram") => waiting.push(&body[4..]),
                b"icon" => {
                    let image = decode(&sizes(body)?[0])?;
                    room = room.checked_sub(image.len() as u64).context("ANI")?;
                    icons.push(image);
                }
                _ => {}
            }
            at = at.saturating_add(8 + length + length % 2);
        }
    }
    if icons.is_empty() {
        bail!("ANI: no frame");
    }
    if order.is_empty() {
        order = (0..icons.len() as u32).collect();
    }
    let jiffies = |index: usize| rates.get(index).copied().unwrap_or(rate).max(1) as u64;
    let mut frames: Vec<Frame> = Vec::new();
    for (step, icon) in order.iter().enumerate() {
        let Some(image) = icons.get(*icon as usize) else { continue };
        // Ảnh động dài quá thì chỉ giữ phần đầu, như GIF.
        let Some(left) = room.checked_sub(image.len() as u64) else { break };
        room = left;
        frames.push(Frame { image: image.clone(), delay: Duration::from_millis(jiffies(step) * 1000 / 60) });
    }
    if frames.is_empty() {
        bail!("ANI: no frame");
    }
    Ok(Picture { frames, exif: None })
}

/// Các nhóm biểu tượng trong file chương trình, mỗi nhóm là một file ICO đủ cỡ.
pub fn in_program(data: &[u8]) -> Result<Vec<Vec<u8>>> {
    let file = Bytes(data);
    let header = file.le32(0x3c)? as usize;
    if !data.starts_with(b"MZ") || file.slice(header, 4)? != b"PE\0\0" {
        bail!("not a program");
    }
    let (sections, optional) = (file.le16(header + 6)? as usize, file.le16(header + 20)? as usize);
    let start = header + 24;
    let directories = start + if file.le16(start)? == 0x20b { 112 } else { 96 };
    let resources = file.le32(directories + 16)?;
    let place = |address: u32| -> Option<usize> {
        (0..sections).find_map(|i| {
            let entry = start + optional + i * 40;
            let (from, size, raw) = (file.le32(entry + 12).ok()?, file.le32(entry + 16).ok()?, file.le32(entry + 20).ok()?);
            (address >= from && address - from < size).then(|| (raw + (address - from)) as usize)
        })
    };
    let Some(root) = place(resources).filter(|_| resources != 0) else { return Ok(Vec::new()) };
    // Mục của một tầng: số hiệu, và vị trí tính từ gốc (bit cao là thư mục con).
    let entries = |at: usize| -> Vec<(u32, u32)> {
        let count = file.le16(at + 12).unwrap_or(0) as usize + file.le16(at + 14).unwrap_or(0) as usize;
        (0..count).filter_map(|i| Some((file.le32(at + 16 + i * 8).ok()?, file.le32(at + 20 + i * 8).ok()?))).collect()
    };
    let inner = |offset: u32| root + (offset & 0x7fff_ffff) as usize;
    let leaf = |mut offset: u32| -> Option<&[u8]> {
        for _ in 0..3 {
            if offset & 0x8000_0000 == 0 {
                break;
            }
            offset = entries(inner(offset)).first()?.1;
        }
        let at = inner(offset);
        file.slice(place(file.le32(at).ok()?)?, file.le32(at + 4).ok()? as usize).ok()
    };
    let of_kind = |kind: u32| entries(root).into_iter().find(|(id, offset)| *id == kind && offset & 0x8000_0000 != 0).map(|(_, offset)| entries(inner(offset))).unwrap_or_default();

    let (mut found, mut total) = (Vec::new(), 0);
    for (group, kind) in [(14, ICON), (12, CURSOR)] {
        let images = of_kind(kind);
        for (_, offset) in of_kind(group) {
            let Some(directory) = leaf(offset) else { continue };
            let count = Bytes(directory).le16(4).unwrap_or(0) as usize;
            let (mut head, mut body) = (vec![0u8, 0, 1, 0, 0, 0], Vec::<u8>::new());
            let parts: Vec<(&[u8], &[u8])> = (0..count)
                .filter_map(|i| {
                    let entry = directory.get(6 + i * 14..20 + i * 14)?;
                    let id = u16::from_le_bytes([entry[12], entry[13]]) as u32;
                    let image = leaf(images.iter().find(|(n, _)| *n == id)?.1)?;
                    // Trong chương trình, con trỏ có thêm 4 byte toạ độ điểm nóng ở đầu.
                    Some((entry, if kind == CURSOR { image.get(4..)? } else { image }))
                })
                .collect();
            for (entry, image) in &parts {
                let (width, height) = if kind == CURSOR { (entry[0], entry[2] / 2) } else { (entry[0], entry[1]) };
                head.extend([width, height, 0, 0, 1, 0, entry[6], entry[7]]);
                head.extend((image.len() as u32).to_le_bytes());
                head.extend(((6 + parts.len() * 16 + body.len()) as u32).to_le_bytes());
                body.extend(*image);
            }
            // Nhiều nhóm có thể dùng chung biểu tượng, nhưng không tới mức gấp mấy lần cả chương trình.
            total += body.len();
            if total > data.len().saturating_mul(4) {
                return Ok(found);
            }
            if !parts.is_empty() {
                head[4..6].copy_from_slice(&(parts.len() as u16).to_le_bytes());
                head.extend(body);
                found.push(head);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn icon(side: u32, color: [u8; 4]) -> Vec<u8> {
        let mut data = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(side, side, image::Rgba(color)).write_to(&mut data, ImageFormat::Ico).unwrap();
        data.into_inner()
    }

    #[test]
    fn animated_cursors_keep_order_and_speed() {
        let chunk = |name: &[u8], body: Vec<u8>| [name, &(body.len() as u32).to_le_bytes(), &body, if body.len() % 2 == 1 { &[0][..] } else { &[] }].concat();
        let words = |list: &[u32]| list.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
        let frames = [b"fram".to_vec(), chunk(b"icon", icon(16, [255, 0, 0, 255])), chunk(b"icon", icon(16, [0, 0, 255, 255]))].concat();
        let body = [b"ACON".to_vec(), chunk(b"anih", words(&[36, 2, 3, 0, 0, 0, 0, 6, 1])), chunk(b"rate", words(&[6, 60, 6])), chunk(b"seq ", words(&[1, 0, 1])), chunk(b"LIST", frames)].concat();
        let picture = animated(&chunk(b"RIFF", body)).unwrap();
        assert_eq!(picture.frames.iter().map(|f| f.delay.as_millis()).collect::<Vec<_>>(), [100, 1000, 100]);
        assert_eq!(picture.frames.iter().map(|f| f.image.get_pixel(3, 3).0[0]).collect::<Vec<_>>(), [0, 255, 0]);
    }

    #[test]
    fn entries_sharing_one_picture_cannot_fill_the_memory() {
        let one = icon(64, [9, 9, 9, 255]);
        let (entry, body) = (&one[6..22], &one[22..]);
        let count = 2000u16;
        let mut file = [&[0, 0, 1, 0][..], &count.to_le_bytes()].concat();
        let place = (6 + count as u32 * 16).to_le_bytes();
        (0..count).for_each(|_| file.extend([&entry[..12], &place].concat()));
        file.extend(vec![0; 64 << 10]);
        file[6 + count as usize * 16..][..body.len()].copy_from_slice(body);
        // Mỗi mục nhận cả phần còn lại của file.
        (0..count as usize).for_each(|i| file[6 + i * 16 + 8..][..4].copy_from_slice(&(64u32 << 10).to_le_bytes()));
        assert!(sizes(&file).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_programs_and_cursors_are_read() {
        let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let groups = in_program(&std::fs::read(windows.join("explorer.exe")).unwrap()).unwrap();
        assert!(!groups.is_empty());
        for group in &groups {
            let images = sizes(group).unwrap();
            assert!(decode(&images[0]).unwrap().width() >= decode(images.last().unwrap()).unwrap().width());
        }
        let cursors = std::fs::read_dir(windows.join("Cursors")).unwrap().flatten().map(|e| e.path());
        for path in cursors.filter(|p| p.extension().is_some_and(|e| e == "cur" || e == "ani")) {
            let data = std::fs::read(&path).unwrap();
            let image = if data.starts_with(b"RIFF") { animated(&data).map(|p| p.frames.into_iter().next().unwrap().image) } else { sizes(&data).and_then(|s| decode(&s[0])) };
            let image = image.unwrap_or_else(|e| panic!("{}: {e:#}", path.display()));
            assert!(image.pixels().any(|p| p.0[3] > 0), "{}", path.display());
        }
    }
}
