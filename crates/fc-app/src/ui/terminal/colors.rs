//! Các bộ màu của cửa sổ dòng lệnh.

use eframe::egui::Color32;

pub struct Scheme {
    pub name: &'static str,
    text: Color32,
    ground: Color32,
    pub cursor: Color32,
    pub selection: Color32,
    pub selected_text: Color32,
    /// Tám màu thường rồi tám màu sáng.
    colors: [u32; 16],
}

const fn hex(value: u32) -> Color32 {
    Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}

pub const SCHEMES: [Scheme; 5] = [
    Scheme {
        name: "PuTTY",
        text: hex(0xbbbbbb),
        ground: hex(0x000000),
        cursor: hex(0x00ff00),
        selection: hex(0xbbbbbb),
        selected_text: hex(0x000000),
        colors: [0x000000, 0xbb0000, 0x00bb00, 0xbbbb00, 0x4455dd, 0xbb00bb, 0x00bbbb, 0xbbbbbb, 0x555555, 0xff5555, 0x55ff55, 0xffff55, 0x7788ff, 0xff55ff, 0x55ffff, 0xffffff],
    },
    Scheme {
        name: "Campbell",
        text: hex(0xcccccc),
        ground: hex(0x0c0c0c),
        cursor: hex(0xffffff),
        selection: hex(0x264f78),
        selected_text: hex(0xffffff),
        colors: [0x0c0c0c, 0xc50f1f, 0x13a10e, 0xc19c00, 0x3b78ff, 0x881798, 0x3a96dd, 0xcccccc, 0x767676, 0xe74856, 0x16c60c, 0xf9f1a5, 0x6b9bff, 0xb4009e, 0x61d6d6, 0xf2f2f2],
    },
    Scheme {
        name: "One Dark",
        text: hex(0xdcdfe4),
        ground: hex(0x282c34),
        cursor: hex(0xa3b3cc),
        selection: hex(0x474e5d),
        selected_text: hex(0xffffff),
        colors: [0x282c34, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xdcdfe4, 0x5a6374, 0xe06c75, 0x98c379, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xffffff],
    },
    Scheme {
        name: "Solarized Dark",
        text: hex(0x93a1a1),
        ground: hex(0x002b36),
        cursor: hex(0xeee8d5),
        selection: hex(0x073642),
        selected_text: hex(0xeee8d5),
        colors: [0x073642, 0xdc322f, 0x859900, 0xb58900, 0x268bd2, 0xd33682, 0x2aa198, 0xeee8d5, 0x586e75, 0xcb4b16, 0x93a1a1, 0x657b83, 0x839496, 0x6c71c4, 0x93a1a1, 0xfdf6e3],
    },
    Scheme {
        name: "One Light",
        text: hex(0x383a42),
        ground: hex(0xfafafa),
        cursor: hex(0x4f525d),
        selection: hex(0xbfceff),
        selected_text: hex(0x202020),
        colors: [0x383a42, 0xe45649, 0x50a14f, 0xa06f00, 0x0184bc, 0xa626a4, 0x0997b3, 0xa0a1a7, 0x4f525d, 0xdf6c75, 0x3f8f3e, 0x986801, 0x4078f2, 0xa626a4, 0x0997b3, 0x202020],
    },
];

impl Scheme {
    /// Theo cách đánh số của alacritty: 0-255 là bảng màu xterm, từ 256 là màu chữ, nền, con trỏ và các bản mờ.
    pub fn at(&self, index: usize) -> Color32 {
        match index {
            0..=15 => hex(self.colors[index]),
            16..=231 => {
                let step = |n: usize| if n == 0 { 0 } else { (n * 40 + 55) as u8 };
                let index = index - 16;
                Color32::from_rgb(step(index / 36), step(index / 6 % 6), step(index % 6))
            }
            232..=255 => Color32::from_gray((8 + (index - 232) * 10) as u8),
            257 => self.ground,
            258 => self.cursor,
            259..=266 => hex(self.colors[index - 259]).gamma_multiply(0.66).to_opaque(),
            _ => self.text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_256_colors_follow_xterm() {
        let scheme = &SCHEMES[0];
        assert_eq!(scheme.at(16), Color32::BLACK);
        assert_eq!(scheme.at(196), Color32::from_rgb(255, 0, 0));
        assert_eq!(scheme.at(231), Color32::WHITE);
        assert_eq!(scheme.at(244), Color32::from_gray(128));
    }

    /// Chữ nào cũng phải đọc được trên nền của nó.
    #[test]
    fn text_stands_out_from_the_ground() {
        let light = |c: Color32| c.r() as i32 * 3 + c.g() as i32 * 6 + c.b() as i32;
        for scheme in &SCHEMES {
            assert!((light(scheme.text) - light(scheme.ground)).abs() > 1000, "{}", scheme.name);
            assert!((light(scheme.selected_text) - light(scheme.selection)).abs() > 800, "{}", scheme.name);
        }
    }
}
