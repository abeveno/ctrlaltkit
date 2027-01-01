//! Mở thử từng file và in ra thứ nhận được: `cargo run -p fc-view --example open -- <ffmpeg> <thư mục lưu ảnh hoặc -> <file...>`.

use std::path::{Path, PathBuf};

use fc_view::{Content, Options};

fn main() {
    let arguments: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let options = Options { ffmpeg: Some(&arguments[0]), canceled: &|| false };
    for path in &arguments[2..] {
        let start = std::time::Instant::now();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let save = |image: &image::RgbaImage| {
            if arguments[1] != Path::new("-") {
                image.save(arguments[1].join(format!("{name}.png"))).unwrap();
            }
            format!("{}x{}", image.width(), image.height())
        };
        let shown = match fc_view::open(path, &options) {
            Err(error) => format!("ERROR {error:#}"),
            Ok(opened) => {
                let note = opened.note.map(|n| format!(" [{n}]")).unwrap_or_default();
                let text = match opened.content {
                    Content::Picture(p) => format!("picture {} × {} frames{}", save(&p.frames[0].image), p.frames.len(), if p.exif.is_some() { " +exif" } else { "" }),
                    Content::Pages(mut p) => match fc_view::render(&mut *p, 0, 1.0) {
                        Ok(image) => format!("pages {} × {} {:?}", save(&image), p.count(), p.name(0)),
                        Err(error) => format!("ERROR page {error:#}"),
                    },
                    Content::Media => "media".into(),
                    Content::Text(t) => format!("text {} {} chars", t.encoding, t.text.len()),
                    Content::Table(t) => format!("table {} sheets, {} rows", t.len(), t[0].rows.len()),
                    Content::Book(b) => format!("book {} chapters", b.chapters.len()),
                    Content::Archive(l) => format!("archive {} items locked {}", l.items.len(), l.locked),
                    Content::Folder => "folder".into(),
                    Content::Bytes => "bytes".into(),
                };
                text + &note
            }
        };
        println!("{name:28} {:5} ms  {shown}", start.elapsed().as_millis());
    }
}
