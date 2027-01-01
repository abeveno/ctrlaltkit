//! Bảng mã tiếng Việt. Phần mềm và phông chữ cũ (.VnTime, VNI-Times) không hiểu Unicode, nên bộ gõ phải đưa ra đúng mã của chúng.

use fc_model::lang::tr;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Charset {
    #[default]
    Unicode,
    /// Dấu là ký tự riêng đứng sau chữ.
    Combining,
    /// TCVN3 (ABC), phông .Vn...
    Tcvn3,
    /// VNI Windows, phông VNI-...
    VniWindows,
}

impl Charset {
    pub const ALL: [Charset; 4] = [Charset::Unicode, Charset::Combining, Charset::Tcvn3, Charset::VniWindows];

    pub fn name(self) -> &'static str {
        match self {
            Charset::Unicode => "Unicode",
            Charset::Combining => tr("Unicode, separate marks", "Unicode tổ hợp"),
            Charset::Tcvn3 => "TCVN3 (ABC)",
            Charset::VniWindows => "VNI Windows",
        }
    }
}

const LETTERS: &str = "áàảãạăắằẳẵặâấầẩẫậđéèẻẽẹêếềểễệíìỉĩịóòỏõọôốồổỗộơớờởỡợúùủũụưứừửữựýỳỷỹỵ";
/// Cùng thứ tự với `LETTERS`.
const TCVN3: [u8; 67] = [
    0xb8, 0xb5, 0xb6, 0xb7, 0xb9, 0xa8, 0xbe, 0xbb, 0xbc, 0xbd, 0xc6, 0xa9, 0xca, 0xc7, 0xc8, 0xc9, 0xcb, 0xae, 0xd0, 0xcc, 0xce, 0xcf, 0xd1, 0xaa, 0xd5, 0xd2, 0xd3, 0xd4, 0xd6, 0xdd, 0xd7, 0xd8,
    0xdc, 0xde, 0xe3, 0xdf, 0xe1, 0xe2, 0xe4, 0xab, 0xe8, 0xe5, 0xe6, 0xe7, 0xe9, 0xac, 0xed, 0xea, 0xeb, 0xec, 0xee, 0xf3, 0xef, 0xf1, 0xf2, 0xf4, 0xad, 0xf8, 0xf5, 0xf6, 0xf7, 0xf9, 0xfd, 0xfa,
    0xfb, 0xfc, 0xfe,
];
/// Chữ hoa có mã riêng trong TCVN3; chữ hoa có thanh thì phông hoa (.VnTimeH) dùng chung mã với chữ thường.
const TCVN3_CAPITALS: [(char, u8); 7] = [('Ă', 0xa1), ('Â', 0xa2), ('Ê', 0xa3), ('Ô', 0xa4), ('Ơ', 0xa5), ('Ư', 0xa6), ('Đ', 0xa7)];
/// VNI: chữ gốc rồi một ký tự mang cả dấu lẫn thanh. Cùng thứ tự với `LETTERS`.
const VNI: [&str; 67] = [
    "aù", "aø", "aû", "aõ", "aï", "aê", "aé", "aè", "aú", "aü", "aë", "aâ", "aá", "aà", "aå", "aã", "aä", "ñ", "eù", "eø", "eû", "eõ", "eï", "eâ", "eá", "eà", "eå", "eã", "eä", "í", "ì", "æ",
    "ó", "ò", "où", "oø", "oû", "oõ", "oï", "oâ", "oá", "oà", "oå", "oã", "oä", "ô", "ôù", "ôø", "ôû", "ôõ", "ôï", "uù", "uø", "uû", "uõ", "uï", "ö", "öù", "öø", "öû", "öõ", "öï", "yù", "yø",
    "yû", "yõ", "î",
];
const COMBINING: [(char, &str, &str); 5] = [
    ('\u{301}', "áắấéếíóốớúứý", "aăâeêioôơuưy"), ('\u{300}', "àằầèềìòồờùừỳ", "aăâeêioôơuưy"), ('\u{309}', "ảẳẩẻểỉỏổởủửỷ", "aăâeêioôơuưy"), ('\u{303}', "ãẵẫẽễĩõỗỡũữỹ", "aăâeêioôơuưy"),
    ('\u{323}', "ạặậẹệịọộợụựỵ", "aăâeêioôơuưy"),
];

fn upper(c: char) -> char {
    c.to_uppercase().next().unwrap_or(c)
}

fn written(c: char, charset: Charset) -> String {
    let lower = c.to_lowercase().next().unwrap_or(c);
    let capital = lower != c;
    let index = LETTERS.chars().position(|l| l == lower);
    match (charset, index) {
        (Charset::Unicode, _) | (_, None) => c.to_string(),
        (Charset::Combining, Some(_)) => {
            let split = COMBINING.iter().find_map(|(mark, from, to)| Some((to.chars().nth(from.chars().position(|f| f == lower)?)?, *mark)));
            split.map_or(c.to_string(), |(base, mark)| [if capital { upper(base) } else { base }, mark].iter().collect())
        }
        (Charset::Tcvn3, Some(index)) => {
            let code = TCVN3_CAPITALS.iter().find(|(l, _)| *l == c).map_or(TCVN3[index], |(_, code)| *code);
            char::from(code).to_string()
        }
        (Charset::VniWindows, Some(index)) => VNI[index].chars().map(|l| if capital { upper(l) } else { l }).collect(),
    }
}

/// Chữ Unicode viết bằng bảng mã khác.
pub fn encode(text: &str, charset: Charset) -> String {
    if charset == Charset::Unicode { text.to_owned() } else { text.chars().map(|c| written(c, charset)).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_words() {
        assert_eq!(encode("Tiếng Việt", Charset::Tcvn3), "TiÕng ViÖt");
        assert_eq!(encode("Cộng hòa xã hội chủ nghĩa", Charset::Tcvn3), "Céng hßa x· héi chñ nghÜa");
        assert_eq!(encode("Đường", Charset::Tcvn3), "§\u{ad}êng");
        assert_eq!(encode("Tiếng Việt", Charset::VniWindows), "Tieáng Vieät");
        assert_eq!(encode("Đường ĐẸP", Charset::VniWindows), "Ñöôøng ÑEÏP");
        assert_eq!(encode("Ấ ự", Charset::Combining), "Â\u{301} ư\u{323}");
    }

    #[test]
    fn every_letter_has_its_own_code() {
        for charset in [Charset::Tcvn3, Charset::VniWindows, Charset::Combining] {
            let codes: std::collections::HashSet<String> = LETTERS.chars().map(|c| written(c, charset)).collect();
            assert_eq!(codes.len(), 67, "{charset:?}");
        }
        assert_eq!(LETTERS.chars().count(), 67);
    }
}
