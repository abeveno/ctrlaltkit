//! Ghép các khung hình chụp khi cuộn thành một ảnh dài.

use image::{GenericImage, RgbaImage, imageops};

#[derive(Debug, PartialEq)]
pub enum Step {
    Added(u32),
    /// Màn hình không nhúc nhích: đã tới cuối.
    Same,
    /// Không tìm được chỗ nối.
    Lost,
}

pub struct Stitcher {
    /// Phần đã ghép, chưa gồm chân trang cố định của khung cuối.
    pieces: Vec<RgbaImage>,
    last: RgbaImage,
    last_rows: Vec<Row>,
    /// Số hàng đầu và cuối đứng yên khi cuộn (tiêu đề, thanh dưới).
    fixed: Option<(u32, u32)>,
    height: u32,
    expected: u32,
}

#[derive(Clone, Copy, PartialEq)]
struct Row {
    hash: u64,
    /// Hàng chỉ có một màu thì khớp ở mọi chỗ nên không dùng làm bằng chứng.
    flat: bool,
}

/// Bỏ qua mép phải: thanh cuộn thay đổi theo vị trí.
const SCROLLBAR: usize = 24;

fn rows(image: &RgbaImage) -> Vec<Row> {
    let width = image.width() as usize;
    let used = if width > SCROLLBAR * 4 { width - SCROLLBAR } else { width };
    image
        .as_raw()
        .chunks_exact(width * 4)
        .map(|row| {
            let row = &row[..used * 4];
            let mut hash = 0xcbf2_9ce4_8422_2325u64;
            let mut flat = true;
            for pixel in row.chunks_exact(4) {
                // Bỏ 2 bit thấp để chịu được nhiễu nhỏ khi vẽ lại chữ.
                let value = u32::from_le_bytes([pixel[0] >> 2, pixel[1] >> 2, pixel[2] >> 2, 0]);
                hash = (hash ^ value as u64).wrapping_mul(0x0100_0000_01b3);
                flat &= pixel[..3] == row[..3];
            }
            Row { hash, flat }
        })
        .collect()
}

impl Stitcher {
    pub fn new(first: RgbaImage) -> Self {
        let last_rows = rows(&first);
        Stitcher { height: first.height(), pieces: Vec::new(), last: first, last_rows, fixed: None, expected: 0 }
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn add(&mut self, frame: RgbaImage) -> Step {
        if frame.dimensions() != self.last.dimensions() {
            return Step::Lost;
        }
        let next = rows(&frame);
        let previous = &self.last_rows;
        let total = next.len();
        let differing = next.iter().zip(previous).filter(|(a, b)| a != b).count();
        // Con trỏ nhấp nháy hay hiệu ứng nhỏ không tính là đã cuộn.
        if differing <= total / 100 {
            return Step::Same;
        }

        let same_top = next.iter().zip(previous).take_while(|(a, b)| a == b).count();
        let same_bottom = next.iter().rev().zip(previous.iter().rev()).take_while(|(a, b)| a == b).count();
        let (top, bottom) = self.fixed.map_or((same_top, same_bottom), |(t, b)| (same_top.min(t as usize), same_bottom.min(b as usize)));
        let (start, end) = (top, total - bottom);
        let span = end - start;

        let mut best: Option<(f32, usize)> = None;
        for shift in 1..span.saturating_sub(span / 12).max(2) {
            let overlap = span - shift;
            let (mut useful, mut equal, mut flat_equal) = (0u32, 0u32, 0u32);
            for y in 0..overlap {
                let (old, new) = (previous[start + shift + y], next[start + y]);
                if old.flat && new.flat {
                    flat_equal += (old == new) as u32;
                } else {
                    useful += 1;
                    equal += (old == new) as u32;
                }
            }
            if equal < 6 {
                continue;
            }
            let flat = overlap as u32 - useful;
            // Hàng một màu chỉ có trọng số nhỏ.
            let mut score = (equal as f32 + flat_equal as f32 * 0.1) / (useful as f32 + flat as f32 * 0.1);
            if self.expected as usize == shift {
                score += 0.02;
            }
            if best.is_none_or(|(s, _)| score > s) {
                best = Some((score, shift));
            }
        }
        let Some((_, shift)) = best.filter(|(score, _)| *score >= 0.55) else { return Step::Lost };

        let (top, bottom, shift) = (top as u32, bottom as u32, shift as u32);
        let width = frame.width();
        if self.fixed.is_none() {
            // Khung đầu giữ cả tiêu đề, chân trang được ghép một lần ở cuối.
            let first = imageops::crop_imm(&self.last, 0, 0, width, end as u32).to_image();
            self.pieces.push(first);
            self.fixed = Some((top, bottom));
        } else if let Some((_, old_bottom)) = self.fixed {
            if bottom < old_bottom {
                // Chân trang tưởng là cố định hoá ra thay đổi: phần nó che ở khung trước vẫn là nội dung.
                let strip = imageops::crop_imm(&self.last, 0, frame.height() - old_bottom, width, old_bottom - bottom).to_image();
                self.pieces.push(strip);
            }
            self.fixed = Some((top, bottom));
        }
        self.pieces.push(imageops::crop_imm(&frame, 0, end as u32 - shift, width, shift).to_image());
        self.height += shift;
        self.expected = shift;
        self.last = frame;
        self.last_rows = next;
        Step::Added(shift)
    }

    pub fn finish(self) -> RgbaImage {
        let Some((_, bottom)) = self.fixed else { return self.last };
        let width = self.last.width();
        let footer = imageops::crop_imm(&self.last, 0, self.last.height() - bottom, width, bottom).to_image();
        let height = self.pieces.iter().map(|p| p.height()).sum::<u32>() + bottom;
        let mut output = RgbaImage::new(width, height);
        let mut y = 0;
        for piece in self.pieces.iter().chain([&footer]) {
            if piece.height() > 0 {
                output.copy_from(piece, 0, y).expect("cùng bề rộng");
                y += piece.height();
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Trang giả: mỗi hàng khác nhau, xen kẽ khoảng trắng như đoạn văn.
    fn page(height: u32) -> RgbaImage {
        RgbaImage::from_fn(300, height, |x, y| {
            if y % 20 > 11 {
                return Rgba([255, 255, 255, 255]);
            }
            let v = (x.wrapping_mul(2654435761) ^ (y / 20).wrapping_mul(40503) ^ y.wrapping_mul(97)).wrapping_mul(2246822519) >> 24;
            Rgba([v as u8, v as u8, v as u8, 255])
        })
    }

    fn view(page: &RgbaImage, y: u32, height: u32, header: u32, footer: u32) -> RgbaImage {
        let mut frame = imageops::crop_imm(page, 0, y, 300, height).to_image();
        for (fx, fy, pixel) in frame.enumerate_pixels_mut() {
            if fy < header || fy >= height - footer {
                *pixel = Rgba([10, (fx % 7 * 30) as u8, (fy % 5 * 40) as u8, 255]);
            }
            // Thanh cuộn thay đổi theo vị trí.
            if fx >= 290 && fy.abs_diff(y / 8) < 20 {
                *pixel = Rgba([90, 90, 90, 255]);
            }
        }
        frame
    }

    fn run(header: u32, footer: u32) {
        let page = page(2000);
        let mut stitcher = Stitcher::new(view(&page, 0, 400, header, footer));
        let mut y = 0;
        // Bước cuối ngắn hơn, như khi chạm cuối trang.
        for step in [120, 240, 120, 200, 120, 280, 57] {
            y += step;
            assert_eq!(stitcher.add(view(&page, y, 400, header, footer)), Step::Added(step), "y={y}");
        }
        assert_eq!(stitcher.add(view(&page, y, 400, header, footer)), Step::Same);
        let result = stitcher.finish();
        assert_eq!(result.dimensions(), (300, 400 + y));
        let same = |a: &RgbaImage, b: &RgbaImage| {
            imageops::crop_imm(a, 0, header, 280, a.height() - header - footer).to_image()
                == imageops::crop_imm(b, 0, header, 280, a.height() - header - footer).to_image()
        };
        assert!(same(&result, &page));
    }

    #[test]
    fn plain_page() {
        run(0, 0);
    }

    #[test]
    fn sticky_header_and_footer() {
        run(48, 30);
    }

    #[test]
    fn unrelated_frame_is_rejected() {
        let mut stitcher = Stitcher::new(view(&page(2000), 0, 400, 0, 0));
        let other = RgbaImage::from_fn(300, 400, |x, y| Rgba([(x * y % 251) as u8, (x + y) as u8, y as u8, 255]));
        assert_eq!(stitcher.add(other), Step::Lost);
        assert_eq!(stitcher.finish().height(), 400);
    }
}
