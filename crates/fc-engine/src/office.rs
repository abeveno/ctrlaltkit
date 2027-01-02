//! Tài liệu Office: trên Windows nhờ chính Microsoft Office mở và đổi sang PDF.

#[cfg(target_os = "macos")]
#[path = "office/mac.rs"]
mod system;
#[cfg(not(any(windows, target_os = "macos")))]
#[path = "office/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "office/win.rs"]
mod system;

pub use system::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeApp {
    Word,
    Excel,
    PowerPoint,
}

impl OfficeApp {
    pub fn for_extension(extension: &str) -> Option<Self> {
        match extension {
            "doc" | "docx" | "odt" | "rtf" => Some(OfficeApp::Word),
            "xls" | "xlsx" | "ods" => Some(OfficeApp::Excel),
            "ppt" | "pptx" | "odp" => Some(OfficeApp::PowerPoint),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            OfficeApp::Word => "Word",
            OfficeApp::Excel => "Excel",
            OfficeApp::PowerPoint => "PowerPoint",
        }
    }
}
