//! Linux không có bộ đọc ảnh chung. HEIC, AVIF do ffmpeg đọc, RAW lấy ảnh JPEG nằm sẵn bên trong; ở đây chỉ còn TIFF nhiều trang.

use super::*;

pub fn decode(path: &Path, _apply_orientation: bool, page: usize) -> Result<Picture> {
    if page == 0 || !matches!(fc_model::paths::extension_of(path).as_str(), "tif" | "tiff") {
        bail!("Linux has no reader for this picture");
    }
    let mut data = std::fs::read(path)?;
    start_at_page(&mut data, page)?;
    decode_bytes(data)
}

/// Mỗi trang TIFF có một bảng mô tả, bảng này chỉ tới bảng sau. Cho phần đầu file chỉ thẳng tới trang cần đọc.
fn start_at_page(data: &mut [u8], page: usize) -> Result<()> {
    let little = match data.get(..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => bail!("not a TIFF file"),
    };
    let number = |at: usize, size: usize| -> Result<usize> {
        let bytes = data.get(at..at.checked_add(size).context("damaged TIFF")?).context("damaged TIFF")?;
        let step = |total: usize, byte: &u8| total << 8 | *byte as usize;
        Ok(if little { bytes.iter().rev().fold(0, step) } else { bytes.iter().fold(0, step) })
    };
    let mut table = number(4, 4)?;
    for _ in 0..page {
        let next = table + 2 + number(table, 2)? * 12;
        table = number(next, 4)?;
        if table == 0 {
            bail!("the picture has no page {}", page + 1);
        }
    }
    let table = table as u32;
    data[4..8].copy_from_slice(&if little { table.to_le_bytes() } else { table.to_be_bytes() });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_page_of_a_tiff_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.tiff");
        let mut encoder = tiff::encoder::TiffEncoder::new(File::create(&path).unwrap()).unwrap();
        for shade in [10u8, 120, 240] {
            encoder.write_image::<tiff::encoder::colortype::Gray8>(3, 2, &[shade; 6]).unwrap();
        }
        drop(encoder);
        for (page, shade) in [(1, 120), (2, 240)] {
            assert_eq!(decode(&path, true, page).unwrap().image.into_luma8().get_pixel(1, 1).0, [shade]);
        }
        assert!(decode(&path, true, 3).is_err());
        assert!(start_at_page(&mut b"II*\0\xff\xff\xff\xff".to_vec(), 1).is_err());
    }
}
