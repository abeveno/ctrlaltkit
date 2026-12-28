//! Thử nhanh: `book <vào> <ra>` đổi một cuốn sách, `book <vào>` in cấu trúc.
use std::path::Path;

fn main() -> anyhow::Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let control = fc_book::Control { progress: &|_| {}, canceled: &|| false };
    let input = Path::new(&arguments[0]);
    let started = std::time::Instant::now();
    let book = fc_book::read(input, &control)?;
    println!("{} | {} | {} | {} chapters, {} pictures, {} styles, cover {:?}, comic {}, {} ms", book.meta.title, book.meta.authors.join(", "), book.meta.language, book.chapters.len(), book.resources.len(), book.styles.len(), book.cover, book.comic, started.elapsed().as_millis());
    if let Some(output) = arguments.get(1) {
        let output = Path::new(output);
        let format = match output.extension().unwrap_or_default().to_str().unwrap_or_default() {
            "epub" => fc_book::Format::Epub,
            "mobi" => fc_book::Format::Mobi,
            "azw3" => fc_book::Format::Azw3,
            "fb2" => fc_book::Format::Fb2,
            "docx" => fc_book::Format::Docx,
            "html" => fc_book::Format::Html,
            "pdf" => fc_book::Format::Pdf,
            _ => fc_book::Format::Txt,
        };
        fc_book::write(&book, output, format, &Default::default(), &control)?;
        println!("{} ms", started.elapsed().as_millis());
    } else {
        for entry in book.toc.iter().take(12) {
            println!("{}{} -> {}#{}", "  ".repeat(entry.level), entry.title, entry.chapter, entry.anchor.as_deref().unwrap_or("-"));
        }
        println!("toc {}", book.toc.len());
    }
    Ok(())
}
