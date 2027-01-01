//! Metafile là các lệnh vẽ của Windows, macOS không có gì để vẽ chúng.

use std::path::Path;

use anyhow::{Result, bail};
use fc_model::lang::tr;

use crate::Pages;

pub fn open(_path: &Path) -> Result<Box<dyn Pages>> {
    bail!(tr("Windows metafiles can only be shown on Windows.", "Chỉ Windows mới xem được metafile."))
}
