//! Mở sách và tài liệu, kể cả những loại phải nhờ Microsoft Office.

use std::path::Path;

use anyhow::Result;
use fc_book::{Book, BookError, Control};
use fc_model::paths::extension_of;

use crate::office::{self, OfficeApp};
use crate::platform::{TemporaryFile, temporary_file};
use crate::pdf;

/// Gọi trên luồng STA khi file có thể là tài liệu Office. `cover`: sách PDF chưa có bìa thì lấy trang đầu làm bìa.
pub fn read(input: &Path, cover: bool, control: &Control) -> Result<Book> {
    let extension = extension_of(input);
    let name = input.file_stem().unwrap_or_default().to_string_lossy();
    let mut book = match OfficeApp::for_extension(&extension).filter(|_| !fc_book::can_read(&extension)) {
        Some(app) => {
            let intermediate = TemporaryFile(temporary_file("office.pdf"));
            office::export_pdf(app, input, &intermediate.0)?;
            if (control.canceled)() {
                return Err(BookError::Canceled.into());
            }
            fc_book::read_named(&intermediate.0, &name, control)?
        }
        None => fc_book::read(input, control)?,
    };
    if cover && extension == "pdf" && book.cover.is_none() {
        // Sách PDF nào cũng có trang đầu; tài liệu vài trang thì không cần bìa. Không vẽ được thì thôi.
        let page = pdf::Document::open(input).and_then(|d| if d.page_count()? < 10 { Ok(None) } else { d.render(0, 0.5).map(Some) });
        if let Ok(Some(page)) = page {
            let mut data = std::io::Cursor::new(Vec::new());
            if page.image.write_to(&mut data, image::ImageFormat::Jpeg).is_ok() {
                book.cover = book.add_resource(data.into_inner());
            }
        }
    }
    Ok(book)
}
