//! ImageIO, bộ đọc ảnh có sẵn trong macOS.

use std::ffi::c_void;

use super::*;
use crate::mac::{self, Cf, graphics};

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImagePropertyOrientation: *const c_void;
    fn CGImageSourceCreateWithURL(url: *const c_void, options: *const c_void) -> *const c_void;
    fn CGImageSourceGetPrimaryImageIndex(source: *const c_void) -> usize;
    fn CGImageSourceCreateImageAtIndex(source: *const c_void, index: usize, options: *const c_void) -> *const c_void;
    fn CGImageSourceCopyPropertiesAtIndex(source: *const c_void, index: usize, options: *const c_void) -> *const c_void;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGImageGetWidth(image: *const c_void) -> usize;
    fn CGImageGetHeight(image: *const c_void) -> usize;
    fn CGImageGetColorSpace(image: *const c_void) -> *const c_void;
    fn CGColorSpaceGetModel(space: *const c_void) -> i32;
    fn CGColorSpaceCopyICCData(space: *const c_void) -> *const c_void;
    fn CGColorSpaceRetain(space: *const c_void) -> *const c_void;
    fn CGContextDrawImage(context: *const c_void, rect: graphics::Rect, image: *const c_void);
}

/// Khác Windows, ImageIO không xoay HEIC mà chỉ cho biết hướng, nên lúc nào cũng phải tự xoay.
pub fn decode(path: &Path, _apply_orientation: bool, page: usize) -> Result<Picture> {
    let url = mac::file_url(&std::path::absolute(path)?).context("invalid path")?;
    unsafe {
        let source = Cf::new(CGImageSourceCreateWithURL(url.as_ptr(), std::ptr::null())).context("cannot open the image")?;
        let index = if page > 0 { page } else { CGImageSourceGetPrimaryImageIndex(source.as_ptr()) };
        let image = Cf::new(CGImageSourceCreateImageAtIndex(source.as_ptr(), index, std::ptr::null())).context("macOS cannot read this image")?;
        let (width, height) = (CGImageGetWidth(image.as_ptr()), CGImageGetHeight(image.as_ptr()));
        let rect = graphics::Rect { x: 0.0, y: 0.0, width: width as f64, height: height as f64 };
        let draw = |space: &Cf| graphics::paint(width, height, space, |context| CGContextDrawImage(context, rect, image.as_ptr()));

        // Giữ không gian màu của ảnh để không mất màu; 1 là kCGColorSpaceModelRGB. Loại không vẽ được thì đổi sang sRGB.
        let own = Cf::new(CGColorSpaceRetain(CGImageGetColorSpace(image.as_ptr()))).filter(|s| CGColorSpaceGetModel(s.as_ptr()) == 1);
        let (mut pixels, icc) = match own.map(|space| (draw(&space), space)) {
            Some((Ok(pixels), space)) => (pixels, Cf::new(CGColorSpaceCopyICCData(space.as_ptr())).map(|d| mac::data(d.as_ptr())).filter(|d| !d.is_empty())),
            _ => (draw(&graphics::srgb()?)?, None),
        };
        for pixel in pixels.chunks_exact_mut(4) {
            let alpha = pixel[3] as u32;
            if alpha != 0 && alpha != 255 {
                pixel[..3].iter_mut().for_each(|c| *c = ((*c as u32 * 255 + alpha / 2) / alpha).min(255) as u8);
            }
        }

        let image = image::RgbaImage::from_raw(width as u32, height as u32, pixels).context("invalid image size")?;
        let mut image = DynamicImage::from(image);
        if !has_transparency(&image) {
            image = image.into_rgb8().into();
        }
        // Trong HEIC chỉ hộp "irot", "imir" mới có hiệu lực; thẻ hướng trong EXIF chỉ để tham khảo, nhưng ImageIO vẫn báo ra.
        let heic = matches!(fc_model::paths::extension_of(path).as_str(), "heic" | "heif");
        if heic && crate::heif::read_file(path).is_ok_and(|layout| layout.is_upright()) {
            return Ok(Picture { image, icc, exif: None, sampling: None });
        }
        let properties = Cf::new(CGImageSourceCopyPropertiesAtIndex(source.as_ptr(), index, std::ptr::null()));
        let orientation = properties.and_then(|p| mac::number(&p, kCGImagePropertyOrientation)).and_then(|n| Orientation::from_exif(n as u8));
        image.apply_orientation(orientation.unwrap_or(Orientation::NoTransforms));
        Ok(Picture { image, icc, exif: None, sampling: None })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `sips` có sẵn trong macOS và ghi HEIC như iPhone: điểm ảnh nằm ngang, kèm một thẻ hướng.
    #[test]
    fn apple_pictures_are_read_upright() {
        let folder = tempfile::tempdir().unwrap();
        let (png, heic) = (folder.path().join("a.png"), folder.path().join("ảnh.heic"));
        RgbImage::from_fn(320, 200, |x, _| if x < 160 { image::Rgb([230, 20, 20]) } else { image::Rgb([20, 20, 230]) }).save(&png).unwrap();
        let sips = |arguments: &[&str], from: &Path, to: &Path| {
            assert!(std::process::Command::new("/usr/bin/sips").args(arguments).arg(from).arg("--out").arg(to).output().unwrap().status.success());
        };
        sips(&["-s", "format", "heic"], &png, &heic);
        let image = decode(&heic, false, 0).unwrap().image.into_rgb8();
        assert_eq!(image.dimensions(), (320, 200));
        assert!(image.get_pixel(40, 100).0[0] > 200 && image.get_pixel(280, 100).0[2] > 200, "{:?}", image.get_pixel(40, 100));

        let turned = folder.path().join("b.heic");
        sips(&["-r", "90"], &heic, &turned);
        let image = decode(&turned, false, 0).unwrap().image.into_rgb8();
        assert_eq!(image.dimensions(), (200, 320));
        assert!(image.get_pixel(100, 40).0[0] > 200 && image.get_pixel(100, 280).0[2] > 200, "{:?}", image.get_pixel(100, 40));
    }

    #[test]
    fn transparency_is_kept() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.png");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([200, 100, 50, 128])).save(&path).unwrap();
        let image = decode(&path, false, 0).unwrap().image.into_rgba8();
        let pixel = image.get_pixel(4, 4).0;
        assert!(pixel.iter().zip([200u8, 100, 50, 128]).all(|(a, b)| a.abs_diff(b) <= 2), "{pixel:?}");
    }
}
