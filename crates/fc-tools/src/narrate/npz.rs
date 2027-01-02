//! Đọc mảng số thực trong file .npz của NumPy.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use anyhow::{Context, Result, ensure};

pub fn read(path: &Path) -> Result<HashMap<String, Vec<f32>>> {
    let mut archive = zip::ZipArchive::new(File::open(path).with_context(|| path.display().to_string())?)?;
    let mut arrays = HashMap::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name()?.trim_end_matches(".npy").to_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        arrays.insert(name, array(&bytes)?);
    }
    Ok(arrays)
}

fn array(bytes: &[u8]) -> Result<Vec<f32>> {
    ensure!(bytes.len() > 12 && bytes.starts_with(b"\x93NUMPY"), "not a NumPy array");
    let (start, length) = if bytes[6] == 1 { (10, usize::from(u16::from_le_bytes([bytes[8], bytes[9]]))) } else { (12, u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize) };
    let header = String::from_utf8_lossy(bytes.get(start..start + length).context("short NumPy header")?);
    ensure!(header.contains("'<f4'") && header.contains("'fortran_order': False"), "unexpected NumPy array: {header}");
    Ok(bytes[start + length..].chunks_exact(4).map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect())
}
