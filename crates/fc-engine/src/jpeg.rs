//! Đọc phần đầu file JPEG mà không giải mã ảnh.

pub struct Header {
    pub width: u32,
    pub height: u32,
    pub bits: u8,
    pub components: u8,
    pub rotated: bool,
    /// Độ phân giải kênh sáng so với kênh màu theo chiều ngang và dọc; (2, 2) là 4:2:0.
    pub sampling: Option<(u8, u8)>,
}

pub fn parse_header(data: &[u8]) -> Option<Header> {
    if !data.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut rotated = false;
    let mut position = 2;
    loop {
        while *data.get(position)? == 0xff && *data.get(position + 1)? == 0xff {
            position += 1;
        }
        if data[position] != 0xff {
            return None;
        }
        let marker = data[position + 1];
        let length = u16::from_be_bytes([*data.get(position + 2)?, *data.get(position + 3)?]) as usize;
        let segment = data.get(position + 4..position + 2 + length)?;
        match marker {
            0xe1 => {
                if let Some(exif) = segment.strip_prefix(b"Exif\0\0") {
                    let orientation = image::metadata::Orientation::from_exif_chunk(exif);
                    rotated |= orientation.is_some_and(|o| o != image::metadata::Orientation::NoTransforms);
                }
            }
            // SOF0..SOF2: baseline, mở rộng và luỹ tiến.
            0xc0..=0xc2 => {
                return Some(Header {
                    bits: *segment.first()?,
                    height: u16::from_be_bytes([*segment.get(1)?, *segment.get(2)?]) as u32,
                    width: u16::from_be_bytes([*segment.get(3)?, *segment.get(4)?]) as u32,
                    components: *segment.get(5)?,
                    rotated,
                    sampling: sampling(segment),
                });
            }
            0xda | 0xd9 => return None,
            _ => {}
        }
        position += 2 + length;
    }
}

fn sampling(frame: &[u8]) -> Option<(u8, u8)> {
    let (luma, chroma) = (*frame.get(7)?, *frame.get(10)?);
    let ratio = |a: u8, b: u8| if b == 0 { None } else { Some(a / b) };
    Some((ratio(luma >> 4, chroma >> 4)?, ratio(luma & 15, chroma & 15)?))
}
