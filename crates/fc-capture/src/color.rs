//! Các cách viết một màu.

pub const COLOR_FORMATS: [&str; 5] = ["#RRGGBB", "RRGGBB", "rgb(r, g, b)", "r, g, b", "0xRRGGBB"];

pub fn format_color([r, g, b]: [u8; 3], format: usize) -> String {
    match format {
        1 => format!("{r:02X}{g:02X}{b:02X}"),
        2 => format!("rgb({r}, {g}, {b})"),
        3 => format!("{r}, {g}, {b}"),
        4 => format!("0x{r:02X}{g:02X}{b:02X}"),
        _ => format!("#{r:02X}{g:02X}{b:02X}"),
    }
}
