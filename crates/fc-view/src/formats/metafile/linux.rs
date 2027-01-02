//! Metafile là các lệnh vẽ của Windows; trên Linux nhờ LibreOffice vẽ lại thành PDF.

use std::path::Path;

use anyhow::Result;
use fc_engine::office;
use fc_engine::platform::{TemporaryFile, temporary_file};

use super::document::Pdf;
use crate::Pages;

pub fn open(path: &Path) -> Result<Box<dyn Pages>> {
    let pages = TemporaryFile(temporary_file("metafile.pdf"));
    office::convert(path, "pdf", |made| Ok(std::fs::copy(made, &pages.0).map(drop)?))?;
    Ok(Box::new(Pdf::open(&pages.0.clone(), Some(pages))?))
}
