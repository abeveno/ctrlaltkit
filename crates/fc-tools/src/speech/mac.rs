//! Đọc chữ bằng giọng của hệ thống: bản macOS chưa có, hãy dùng công cụ audiobook.

use std::path::Path;

use anyhow::{Result, bail};
use fc_capture::tr;

use crate::Control;

pub struct Voice {
    pub id: String,
    pub name: String,
    pub language: String,
}

pub fn voices() -> Vec<Voice> {
    Vec::new()
}

pub fn voice_for(_: &str) -> Result<Voice> {
    bail!(tr("Reading aloud with system voices is not available on macOS yet. Use the audiobook tool instead.", "Bản macOS chưa đọc được bằng giọng của hệ thống. Hãy dùng công cụ làm audiobook."))
}

pub fn speak(_: &str, voice: &str, _speed: f64, _: &Path, _: &Control) -> Result<()> {
    voice_for(voice).map(drop)
}
