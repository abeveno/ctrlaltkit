//! Biểu tượng nét mảnh trên lưới 24x24.

use crate::config::Mode;

pub fn mode(mode: Mode) -> &'static str {
    match mode {
        Mode::ActiveWindow => r#"<rect x="3" y="4" width="18" height="16" rx="2"/><path d="M3 9h18"/><path d="M6 6.5h.01M8.5 6.5h.01"/>"#,
        Mode::Object => r#"<path d="M3 8V5a2 2 0 0 1 2-2h3M16 3h3a2 2 0 0 1 2 2v3M21 13v-1M3 16v3a2 2 0 0 0 2 2h3"/><path d="M11 11l10 4-4.3 1.7L15 21z"/>"#,
        Mode::Region => r#"<rect x="3" y="5" width="18" height="14" stroke-dasharray="3 2.4"/><path d="M12 9.5v5M9.5 12h5"/>"#,
        Mode::Freehand => r#"<path d="M12 4c5 0 9 2.4 9 6s-4 5.500-8 5.500c-5 0-9.500-1.500-9.500-5.500S7 4 12 4z" stroke-dasharray="3 2.200"/><path d="M8 15c-1.500 1.800-.5 3.600-3 5"/>"#,
        Mode::FullScreen => r#"<rect x="2.500" y="4" width="19" height="13" rx="1.500"/><path d="M8 21h8M12 17v4"/>"#,
        Mode::Scrolling => r#"<rect x="4" y="3" width="16" height="18" rx="2"/><path d="M12 7v10M9 14l3 3 3-3"/>"#,
        Mode::Fixed => r#"<rect x="6" y="6" width="12" height="12"/><path d="M3 6h1.500M3 18h1.500M6 3v1.500M18 3v1.500M19.500 6H21M19.500 18H21M6 19.500V21M18 19.500V21"/>"#,
        Mode::Repeat => r#"<path d="M4 12a8 8 0 0 1 14-5.300L20 9M20 4v5h-5M20 12a8 8 0 0 1-14 5.300L4 15M4 20v-5h5"/>"#,
        Mode::Text => r#"<path d="M3 8V5a2 2 0 0 1 2-2h3M16 3h3a2 2 0 0 1 2 2v3M21 16v3a2 2 0 0 1-2 2h-3M8 21H5a2 2 0 0 1-2-2v-3"/><path d="M8 9V8h8v1M12 8v8M10.500 16h3"/>"#,
        Mode::Clipboard => r#"<rect x="5" y="4" width="14" height="17" rx="2"/><path d="M9 4V3h6v1.500H9zM12 9v7M9 13.500l3 3 3-3"/>"#,
        Mode::Record => r##"<rect x="2.500" y="6" width="13" height="12" rx="2"/><path d="M15.500 11l6-3.500v9l-6-3.500"/><circle cx="9" cy="12" r="2.500" fill="#e5484d" stroke="#e5484d"/>"##,
        Mode::ColorPicker => r#"<path d="M14 6l4 4M12.500 7.500l4 4L8 20H4v-4zM15.500 4.500a2.100 2.100 0 0 1 4 4L18 10l-4-4z"/>"#,
        Mode::Magnifier => r#"<circle cx="10.500" cy="10.500" r="7"/><path d="M15.700 15.700L21 21M10.500 7.500v6M7.500 10.500h6"/>"#,
        Mode::Ruler => r#"<path d="M3 16L16 3l5 5L8 21zM7 12l2 2M10 9l3 3M13 6l2 2"/>"#,
        Mode::Crosshair => r#"<circle cx="12" cy="12" r="6"/><path d="M12 2v7M12 15v7M2 12h7M15 12h7"/>"#,
        Mode::Focus => r#"<rect x="7" y="8" width="10" height="8"/><path d="M3 3l2.500 2.500M21 3l-2.500 2.500M3 21l2.500-2.500M21 21l-2.500-2.500"/>"#,
        Mode::Command => r#"<rect x="2.5" y="6" width="19" height="12" rx="2"/><path d="M6 10l2.5 2L6 14M11 14h5"/>"#,
        Mode::TogglePanel => r#"<rect x="3" y="4" width="18" height="6" rx="1.500"/><path d="M9 17l3-3 3 3M12 14v7"/>"#,
    }
}

pub const EDITOR: &str = r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M8 16l1-3.500 6.500-6.500 2.500 2.500-6.500 6.500z"/>"#;
pub const OUTPUT: &str = r#"<path d="M12 3v11M8 10l4 4 4-4M4 15v4a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-4"/>"#;
pub const MENU: &str = r#"<path d="M4 7h16M4 12h16M4 17h16"/>"#;
pub const PAUSE: &str = r#"<path d="M8 5v14M16 5v14" stroke-width="3.500"/>"#;
pub const PLAY: &str = r#"<path d="M7 5l12 7-12 7z" fill="white"/>"#;
pub const STOP: &str = r##"<rect x="6" y="6" width="12" height="12" rx="1.500" fill="#e5484d" stroke="#e5484d"/>"##;
pub const CLOSE: &str = r#"<path d="M6 6l12 12M18 6L6 18"/>"#;

/// Đặt biểu tượng vào vị trí cho trước.
pub fn place(icon: &str, x: f32, y: f32, size: f32, color: &str) -> String {
    format!(
        "<g transform=\"translate({x} {y}) scale({})\" fill=\"none\" stroke=\"{color}\" stroke-width=\"1.7\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{icon}</g>",
        size / 24.0
    )
}

/// Biểu tượng của công cụ vẽ trong trình chỉnh sửa.
pub fn kind(kind: crate::annotate::Kind) -> &'static str {
    use crate::annotate::Kind;
    match kind {
        Kind::Rectangle => r#"<rect x="4" y="6" width="16" height="12"/>"#,
        Kind::Rounded => r#"<rect x="4" y="6" width="16" height="12" rx="4"/>"#,
        Kind::Ellipse => r#"<ellipse cx="12" cy="12" rx="9" ry="6.500"/>"#,
        Kind::Line => r#"<path d="M5 19L19 5"/>"#,
        Kind::Arrow => r#"<path d="M5 19L19 5M10 5h9v9"/>"#,
        Kind::DoubleArrow => r#"<path d="M5 19L19 5M12.500 5H19v6.500M11.500 19H5v-6.500"/>"#,
        Kind::Pencil => r#"<path d="M4 17c3-9 5-9 6-5s3 5 5 1 3-5 5-6"/>"#,
        Kind::Polyline => r#"<path d="M4 18l5-10 5 7 6-9"/>"#,
        Kind::Polygon => r#"<path d="M12 4l8 6-3 9H7l-3-9z"/>"#,
        Kind::Bracket => r#"<path d="M16 4H9v16h7"/>"#,
        Kind::Marker => r#"<path d="M9 14l7-9 4 3-7 9-4.500 1zM8.500 18L6 20H3l3-4"/>"#,
        Kind::Highlight => r#"<path d="M4 8h16v8H4z" fill="white" fill-opacity="0.45"/><path d="M7 12h10"/>"#,
        Kind::Text => r#"<path d="M5 7V5h14v2M12 5v14M9.500 19h5"/>"#,
        Kind::Callout => r#"<path d="M5 4h14a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2h-8l-5 5v-5H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z"/>"#,
        Kind::Step => r#"<circle cx="12" cy="12" r="9"/><path d="M10 9.500L12.500 8v8.500"/>"#,
        Kind::Blur => r#"<path d="M12 3.500c4 5 6 7.500 6 10.500a6 6 0 0 1-12 0c0-3 2-5.500 6-10.500z"/>"#,
        Kind::Pixelate => r#"<path d="M4 4h16v16H4z"/><path d="M4 4h5.300v5.300H4zM14.700 4H20v5.300h-5.300zM9.300 9.300h5.400v5.400H9.300zM4 14.700h5.300V20H4zM14.700 14.700H20V20h-5.300z" fill="white" stroke="none"/>"#,
        Kind::Image => r#"<rect x="3" y="5" width="18" height="14" rx="1.500"/><path d="M4 17l5-5 4 4 3-3 4 4M15.500 9h.01"/>"#,
    }
}

pub const SELECT: &str = r#"<path d="M6 3l13 9-6 1.500L10 20z"/>"#;
pub const AREA: &str = r#"<rect x="4" y="5" width="16" height="14" stroke-dasharray="3 2.500"/>"#;
pub const FILL: &str = r#"<path d="M11 4l8 8-7 7-8-7 7-8zM4.500 12H18M20.500 15c1.500 2 1.500 4 0 4s-1.500-2 0-4z"/>"#;

// Cửa sổ cắt không mã hoá lại.
pub const SET_START: &str = r#"<path d="M7 4H4v16h3M20 12H9M13 8l-4 4 4 4"/>"#;
pub const SET_END: &str = r#"<path d="M17 4h3v16h-3M4 12h11M11 8l4 4-4 4"/>"#;
pub const FRAME_BACK: &str = r#"<path d="M15 6l-6 6 6 6"/>"#;
pub const FRAME_NEXT: &str = r#"<path d="M9 6l6 6-6 6"/>"#;
pub const KEY_BACK: &str = r#"<path d="M18 6l-6 6 6 6M12 6l-6 6 6 6"/>"#;
pub const KEY_NEXT: &str = r#"<path d="M6 6l6 6-6 6M12 6l6 6-6 6"/>"#;
pub const SPLIT: &str = r#"<circle cx="6" cy="6" r="2.500"/><circle cx="6" cy="18" r="2.500"/><path d="M8 7.500L20 18M8 16.500L20 6"/>"#;
pub const CAMERA: &str = r#"<path d="M4 8h3l1.500-2.500h7L17 8h3v11H4z"/><circle cx="12" cy="13" r="3.500"/>"#;
pub const ROTATE: &str = r#"<path d="M19 12a7 7 0 1 1-2.500-5.400M17 2.500V7h-4.500"/>"#;
pub const TRASH: &str = r#"<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/>"#;
pub const PLUS: &str = r#"<path d="M12 5v14M5 12h14"/>"#;
pub const UNDO: &str = r#"<path d="M8 5L4 9l4 4M4 9h10a5 5 0 0 1 0 10h-4"/>"#;
pub const REDO: &str = r#"<path d="M16 5l4 4-4 4M20 9H10a5 5 0 0 0 0 10h4"/>"#;
pub const PLAY_SEGMENT: &str = r#"<path d="M4 4v16M20 4v16M9 8l7 4-7 4z"/>"#;
