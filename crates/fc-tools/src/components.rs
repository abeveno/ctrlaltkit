//! Các thành phần tải thêm: mô hình AI và chương trình chạy chúng. Không có gì được tải nếu người dùng không bấm tải.
//!
//! Mỗi thành phần nằm trong một thư mục riêng cạnh file thiết lập, nên xoá là hết sạch.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use fc_capture::tr;
use sha2::{Digest, Sha256};
use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::HSTRING;

use crate::Control;
use crate::download::download;
use crate::output::readable_size;

pub struct Component {
    pub id: &'static str,
    english: &'static str,
    vietnamese: &'static str,
    use_english: &'static str,
    use_vietnamese: &'static str,
    /// Trang của tác giả.
    pub page: &'static str,
    pub licence: &'static str,
    /// Bộ chạy dùng chung: tự tải theo thành phần đầu tiên cần tới, tự xoá theo thành phần cuối cùng.
    pub shared: bool,
    needs: &'static [&'static str],
    files: &'static [Download],
}

pub struct Download {
    url: &'static str,
    size: u64,
    sha256: &'static str,
    /// Tên lưu lại; để trống nếu là file ZIP cần giải nén.
    name: &'static str,
    /// Những file lấy ra từ ZIP: phần đầu và phần cuối của tên.
    unpack: &'static [(&'static str, &'static str)],
}

pub const RUNTIME: &str = "onnxruntime";

pub static COMPONENTS: &[Component] = &[
    Component {
        id: "background",
        english: "Background removal",
        vietnamese: "Tách nền ảnh",
        use_english: "Cuts people and objects out of pictures.",
        use_vietnamese: "Tách người và đồ vật khỏi nền ảnh.",
        page: "https://huggingface.co/onnx-community/BiRefNet_lite-ONNX",
        licence: "MIT",
        shared: false,
        needs: &[RUNTIME],
        files: &[Download {
            url: "https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/de15b22ba131738a16dff04aab8bdf8dc32e3ac1/onnx/model.onnx",
            size: 224_005_088,
            sha256: "5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333",
            name: "model.onnx",
            unpack: &[],
        }],
    },
    Component {
        id: "upscale",
        english: "Picture upscaling",
        vietnamese: "Phóng nét ảnh",
        use_english: "Enlarges small or blurry pictures 2 to 4 times.",
        use_vietnamese: "Phóng to ảnh nhỏ hoặc mờ lên 2 đến 4 lần.",
        page: "https://huggingface.co/TheGuy444/Real-ESRGAN-ONNX",
        licence: "BSD-3-Clause",
        shared: false,
        needs: &[RUNTIME],
        files: &[
            Download {
                url: "https://huggingface.co/TheGuy444/Real-ESRGAN-ONNX/resolve/4c80f3da1a8a85f0757a9e7f79e08d0307220eb5/onnx/model.onnx",
                size: 42_443,
                sha256: "2d1810f8b75c6a899487decf933697241eafbe6327d7b723674ba6df73a08fda",
                name: "model.onnx",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/TheGuy444/Real-ESRGAN-ONNX/resolve/4c80f3da1a8a85f0757a9e7f79e08d0307220eb5/onnx/model.data",
                size: 4_836_096,
                sha256: "512d0ec9940c2e9d85d27f2952f12a0b77b7841dc22df4ce9f3ea458bc98f37f",
                name: "model.data",
                unpack: &[],
            },
        ],
    },
    Component {
        id: "erase",
        english: "Object eraser",
        vietnamese: "Xoá vật thể trong ảnh",
        use_english: "Fills in the place of things you paint over.",
        use_vietnamese: "Xoá thứ bạn tô lên và vẽ bù phần nền phía sau.",
        page: "https://huggingface.co/Carve/LaMa-ONNX",
        licence: "Apache-2.0",
        shared: false,
        needs: &[RUNTIME],
        files: &[Download {
            url: "https://huggingface.co/Carve/LaMa-ONNX/resolve/c3c0c9e468934d62e79c329e35d82dd09ff8c444/lama_fp32.onnx",
            size: 208_044_816,
            sha256: "1faef5301d78db7dda502fe59966957ec4b79dd64e16f03ed96913c7a4eb68d6",
            name: "model.onnx",
            unpack: &[],
        }],
    },
    Component {
        id: "speech",
        english: "Speech to text",
        vietnamese: "Nghe và chép lời",
        use_english: "Makes subtitles and transcripts, Vietnamese included.",
        use_vietnamese: "Tạo phụ đề SRT và chép lời, nghe được tiếng Việt.",
        page: "https://github.com/ggml-org/whisper.cpp",
        licence: "MIT",
        shared: false,
        needs: &[],
        files: &[
            Download {
                url: "https://github.com/ggml-org/whisper.cpp/releases/download/b5907/whisper-bin-x64.zip",
                size: 9_168_428,
                sha256: "ecca07b277d943e9b9f4712856a144b857271a6b333104e511e1988e80db582b",
                name: "",
                unpack: &[("", "whisper-cli.exe"), ("", "whisper.dll"), ("", "ggml.dll"), ("", "ggml-base.dll"), ("", "ggml-cpu.dll"), ("Release/ggml-cpu-", ".dll")],
            },
            Download {
                url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-large-v3-turbo-q5_0.bin",
                size: 574_041_195,
                sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
                name: "model.bin",
                unpack: &[],
            },
            Download {
                url: "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b/ggml-silero-v5.1.2.bin",
                size: 885_098,
                sha256: "29940d98d42b91fbd05ce489f3ecf7c72f0a42f027e4875919a28fb4c04ea2cf",
                name: "voice.bin",
                unpack: &[],
            },
        ],
    },
    Component {
        id: "vocals",
        english: "Vocal separation",
        vietnamese: "Tách lời và nhạc",
        use_english: "Splits a song into the singing and the music.",
        use_vietnamese: "Tách bài hát thành giọng hát và nhạc nền (karaoke).",
        page: "https://github.com/TRvlvr/model_repo",
        // Tác giả không ghi giấy phép cho mô hình này.
        licence: "",
        shared: false,
        needs: &[RUNTIME],
        files: &[Download {
            url: "https://github.com/TRvlvr/model_repo/releases/download/all_public_uvr_models/UVR-MDX-NET-Voc_FT.onnx",
            size: 66_762_490,
            sha256: "534b2070fcc7df514b13ef660dc8cbb328679c2374d04354a5c42bb14ecce111",
            name: "model.onnx",
            unpack: &[],
        }],
    },
    Component {
        id: "reading",
        english: "Vietnamese text recognition",
        vietnamese: "Đọc chữ tiếng Việt (OCR)",
        use_english: "Reads Vietnamese text in pictures, scans and screenshots.",
        use_vietnamese: "Lấy chữ tiếng Việt có dấu từ ảnh, bản scan và ảnh chụp màn hình.",
        page: "https://github.com/tesseract-ocr/tesseract",
        licence: "Apache-2.0",
        shared: false,
        needs: &[],
        files: &[
            Download {
                url: "https://api.nuget.org/v3-flatcontainer/tesseract/5.2.0/tesseract.5.2.0.nupkg",
                size: 5_697_774,
                sha256: "202d82fc7c7d8384df7da57206d5e1f456ccdabd648c46e67cdfaa3a911d4795",
                name: "",
                unpack: &[("x64/", "tesseract50.dll"), ("x64/", "leptonica-1.82.0.dll")],
            },
            Download {
                url: "https://raw.githubusercontent.com/tesseract-ocr/tessdata_best/e12c65a915945e4c28e237a9b52bc4a8f39a0cec/vie.traineddata",
                size: 12_435_550,
                sha256: "b6b49293d95d0b6dbd8780174627e82c75be957b6f4ed9862155540d6b00bb45",
                name: "vie.traineddata",
                unpack: &[],
            },
        ],
    },
    Component {
        id: RUNTIME,
        english: "ONNX Runtime",
        vietnamese: "ONNX Runtime",
        use_english: "Runs the models above.",
        use_vietnamese: "Bộ chạy cho các mô hình ở trên.",
        page: "https://github.com/microsoft/onnxruntime",
        licence: "MIT",
        shared: true,
        needs: &[],
        files: &[Download {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/onnxruntime-win-x64-1.32.0.zip",
            size: 96_945_131,
            sha256: "aaa1d04fcf86bd31e84b90bc0cbde80e632bd0720dcc5d8ba05c4fe45c09d127",
            name: "",
            unpack: &[("onnxruntime-win-x64-1.32.0/lib/", "onnxruntime.dll"), ("onnxruntime-win-x64-1.32.0/", "LICENSE")],
        }],
    },
];

/// Ghi trong thư mục khi đã tải đủ; nội dung là phiên bản.
const MARKER: &str = "installed.txt";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    Missing,
    /// Bản cũ, phải tải lại mới dùng được.
    Outdated,
    Ready,
}

pub fn find(id: &str) -> Option<&'static Component> {
    COMPONENTS.iter().find(|c| c.id == id)
}

/// Thành phần mà một công cụ không thể thiếu.
pub fn needed_by(tool: &str) -> Option<&'static Component> {
    find(match tool {
        "remove-background" => "background",
        "upscale" => "upscale",
        "erase-object" => "erase",
        "subtitles" | "transcribe" => "speech",
        "vocals" => "vocals",
        _ => return None,
    })
}

/// Như trên, nhưng tuỳ theo cách làm đã chọn.
pub fn needed_for(tool: &str, values: &crate::Values) -> Option<&'static Component> {
    if tool == "ocr" && values.is("language", crate::reading::VIETNAMESE) { find("reading") } else { needed_by(tool) }
}

/// Thư mục chứa mọi thành phần.
pub fn folder() -> Result<PathBuf> {
    Ok(fc_model::settings::user_settings_path().context("LOCALAPPDATA is not defined")?.with_file_name("Components"))
}

/// Thư mục của một thành phần đã tải.
pub fn require(id: &str) -> Result<PathBuf> {
    let component = find(id).context("unknown component")?;
    let store = Store { root: folder()?, all: COMPONENTS };
    if store.missing(component).is_empty() {
        return Ok(store.root.join(id));
    }
    bail!(tr("Download \"{}\" in Settings > Components first.", "Hãy tải \"{}\" trong Cài đặt > Thành phần trước.").replace("{}", component.name()))
}

pub fn state(component: &Component) -> State {
    folder().map_or(State::Missing, |root| Store { root, all: COMPONENTS }.state(component))
}

/// Số byte phải tải để dùng được thành phần này, kể cả bộ chạy đi kèm.
pub fn missing_size(component: &Component) -> u64 {
    folder().map_or(0, |root| Store { root, all: COMPONENTS }.missing(component).iter().map(|c| c.download_size()).sum())
}

/// Chỗ đang chiếm trên ổ đĩa.
pub fn disk_size(component: &Component) -> u64 {
    folder().map_or(0, |root| folder_size(&root.join(component.id)))
}

pub fn total_disk_size() -> u64 {
    folder().map_or(0, |root| folder_size(&root))
}

/// Phần tải dở còn giữ lại để tải tiếp.
pub fn leftover_size() -> u64 {
    folder().map_or(0, |root| folder_size(&root.join(".download")))
}

pub fn remove_leftovers() {
    if let Ok(root) = folder() {
        let store = Store { root, all: COMPONENTS };
        // Có khoá nghĩa là không cửa sổ nào đang tải.
        if let Ok(_lock) = store.lock() {
            let _ = fs::remove_dir_all(store.root.join(".download"));
        }
    }
}

pub fn install(component: &Component, control: &Control) -> Result<()> {
    Store { root: folder()?, all: COMPONENTS }.install(component, control)
}

pub fn remove(component: &Component) -> Result<()> {
    Store { root: folder()?, all: COMPONENTS }.remove(component)
}

impl Component {
    pub fn name(&self) -> &'static str {
        tr(self.english, self.vietnamese)
    }

    pub fn purpose(&self) -> &'static str {
        tr(self.use_english, self.use_vietnamese)
    }

    pub fn download_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    /// Đổi khi bất kỳ file nào đổi.
    fn version(&self) -> String {
        self.files.iter().map(|f| &f.sha256[..12]).collect::<Vec<_>>().join("-")
    }
}

fn folder_size(folder: &Path) -> u64 {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|e| if e.file_type().is_ok_and(|t| t.is_dir()) { folder_size(&e.path()) } else { e.metadata().map_or(0, |m| m.len()) }).sum()
}

struct Store<'a> {
    root: PathBuf,
    all: &'a [Component],
}

impl<'a> Store<'a> {
    fn state(&self, component: &Component) -> State {
        match fs::read_to_string(self.root.join(component.id).join(MARKER)) {
            Ok(version) if version.trim() == component.version() => State::Ready,
            Ok(_) => State::Outdated,
            Err(_) => State::Missing,
        }
    }

    /// Những thứ còn phải tải: chính nó và bộ chạy nó cần.
    fn missing<'b>(&self, component: &'b Component) -> Vec<&'b Component>
    where
        'a: 'b,
    {
        let needed = self.all.iter().filter(|c| component.needs.contains(&c.id));
        needed.chain([component]).filter(|c| self.state(c) != State::Ready).collect()
    }

    /// Chỉ một cửa sổ được tải hoặc xoá trong một lúc. File tự mở khoá khi chương trình tắt.
    fn lock(&self) -> Result<File> {
        fs::create_dir_all(&self.root).with_context(|| format!("{} {}", tr("Cannot write to", "Không ghi được vào"), self.root.display()))?;
        let file = OpenOptions::new().write(true).create(true).truncate(false).share_mode(0).open(self.root.join(".lock"));
        let file = file.map_err(|_| anyhow!(tr("Another window is downloading or removing components.", "Một cửa sổ khác đang tải hoặc xoá thành phần.")))?;
        // Dọn những gì còn sót khi lần trước bị tắt ngang; phần tải dở thì giữ để tải tiếp.
        for entry in fs::read_dir(&self.root)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".old-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(file)
    }

    fn install(&self, component: &Component, control: &Control) -> Result<()> {
        let _lock = self.lock()?;
        let missing = self.missing(component);
        let total: u64 = missing.iter().map(|c| c.download_size()).sum();
        let parts = self.root.join(".download");
        fs::create_dir_all(&parts)?;
        let mut free = 0u64;
        // File ZIP và nội dung của nó cùng có mặt một lúc.
        let wanted = (total + total / 2).saturating_sub(folder_size(&parts));
        if unsafe { GetDiskFreeSpaceExW(&HSTRING::from(self.root.as_path()), Some(&mut free), None, None) }.is_ok() && wanted > free {
            bail!("{} ({} / {})", tr("Not enough free space.", "Ổ đĩa không đủ chỗ."), readable_size(wanted), readable_size(free));
        }
        let done = AtomicU64::new(0);
        let result = missing.iter().try_for_each(|c| self.install_one(c, &parts, control, &done, total.max(1)));
        // Huỷ thì không để lại gì; rớt mạng thì giữ phần đã tải cho lần sau.
        if result.is_ok() || control.is_canceled() {
            let _ = fs::remove_dir_all(&parts);
        }
        if control.is_canceled() {
            self.remove_unused();
        }
        result
    }

    fn install_one(&self, component: &Component, parts: &Path, control: &Control, done: &AtomicU64, total: u64) -> Result<()> {
        let staging = parts.join(component.id);
        let _ = fs::remove_dir_all(&staging);
        fs::create_dir_all(&staging)?;
        for file in component.files {
            let part = parts.join(format!("{}.part", &file.sha256[..16]));
            let result = download(file.url, &part, file.size, control, |count| {
                let count = done.fetch_add(count, Ordering::Relaxed) + count;
                control.set_progress(count as f64 / total as f64);
            });
            result?;
            if !is_intact(&part, file.sha256, control)? {
                fs::remove_file(&part)?;
                bail!("{}: {}", tr("The downloaded file is damaged; try again", "File tải về bị hỏng, hãy thử lại"), file.url);
            }
            if file.unpack.is_empty() {
                fs::rename(&part, staging.join(file.name))?;
            } else {
                unpack(&part, file.unpack, &staging)?;
                fs::remove_file(&part)?;
            }
        }
        fs::write(staging.join(MARKER), component.version())?;
        let place = self.root.join(component.id);
        self.discard(&place)?;
        // Chương trình diệt virus có thể còn giữ file vừa ghi.
        let mut tries = 0;
        while let Err(error) = fs::rename(&staging, &place) {
            tries += 1;
            if tries > 50 {
                return Err(error).with_context(|| format!("{} {}", tr("Cannot write", "Không ghi được"), place.display()));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Ok(())
    }

    fn remove(&self, component: &Component) -> Result<()> {
        let _lock = self.lock()?;
        self.discard(&self.root.join(component.id))?;
        self.remove_unused();
        Ok(())
    }

    /// Bỏ bộ chạy không còn ai cần. Đang được dùng thì thôi, lần sau bỏ.
    fn remove_unused(&self) {
        for shared in self.all.iter().filter(|c| c.shared) {
            if !self.all.iter().any(|c| c.needs.contains(&shared.id) && self.state(c) != State::Missing) {
                let _ = self.discard(&self.root.join(shared.id));
            }
        }
    }

    /// Đổi tên trước rồi mới xoá: đang được dùng thì báo ngay và không mất gì, thay vì xoá được một nửa.
    fn discard(&self, folder: &Path) -> Result<()> {
        if !folder.exists() {
            return Ok(());
        }
        let name = folder.file_name().unwrap_or_default().to_string_lossy();
        let old = self.root.join(format!(".old-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&old);
        fs::rename(folder, &old).map_err(|_| anyhow!(tr("It is in use. Close the Ctrl-Alt-Kit windows that are using it, then try again.", "Thành phần đang được dùng. Hãy đóng cửa sổ Ctrl-Alt-Kit đang dùng nó rồi thử lại.")))?;
        fs::remove_dir_all(&old).with_context(|| format!("{} {}", tr("Cannot delete", "Không xoá được"), old.display()))
    }
}

fn is_intact(path: &Path, sha256: &str, control: &Control) -> Result<bool> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        control.check()?;
        let count = io::Read::read(&mut file, &mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>() == sha256)
}

/// Chỉ lấy những file cần, đặt phẳng trong thư mục.
fn unpack(archive: &Path, wanted: &[(&str, &str)], folder: &Path) -> Result<()> {
    let mut archive = zip::ZipArchive::new(File::open(archive)?)?;
    let mut count = 0;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = entry.name().replace('\\', "/");
        let base = name.rsplit('/').next().unwrap_or_default().to_owned();
        let is_wanted = wanted.iter().any(|(start, end)| name.starts_with(start) && if start.is_empty() || !end.starts_with('.') { base == *end } else { base.ends_with(end) });
        if entry.is_dir() || !is_wanted {
            continue;
        }
        io::copy(&mut entry, &mut File::create(folder.join(crate::output::clean_name(&base)))?)?;
        count += 1;
    }
    if count == 0 {
        bail!("nothing to unpack");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    fn leak(text: String) -> &'static str {
        Box::leak(text.into_boxed_str())
    }

    fn sha(bytes: &[u8]) -> &'static str {
        leak(Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Máy chủ thử: cứ gửi `chunk` byte là ngắt kết nối, để buộc phải tải tiếp.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, chunk: usize) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                counter.fetch_add(1, Ordering::SeqCst);
                let (mut path, mut start) = (String::new(), None);
                for line in BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty()) {
                    if let Some(rest) = line.strip_prefix("GET ") {
                        path = rest.split(' ').next().unwrap().to_owned();
                    } else if let Some(range) = line.to_lowercase().strip_prefix("range: bytes=") {
                        start = range.trim_end_matches('-').parse::<usize>().ok();
                    }
                }
                let Some((_, body)) = files.iter().find(|(p, _)| *p == path) else {
                    let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    continue;
                };
                let rest = &body[start.unwrap_or(0)..];
                let status = if start.is_some() { "206 Partial Content" } else { "200 OK" };
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len()).as_bytes());
                let _ = stream.write_all(&rest[..chunk.min(rest.len())]);
            }
        });
        (address, requests)
    }

    fn component(id: &'static str, shared: bool, needs: &'static [&'static str], files: Vec<Download>) -> Component {
        Component { id, english: id, vietnamese: id, use_english: "", use_vietnamese: "", page: "", licence: "", shared, needs, files: Box::leak(files.into_boxed_slice()) }
    }

    #[test]
    fn download_use_remove() {
        let model: Vec<u8> = (0..700_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 20) as u8).collect();
        let mut archive = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        for name in ["pack/lib/run.dll", "pack/lib/other.dll", "pack/readme.txt"] {
            archive.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
            archive.write_all(name.as_bytes()).unwrap();
        }
        let archive = archive.finish().unwrap().into_inner();
        let (address, requests) = serve(vec![("/model", model.clone()), ("/engine.zip", archive.clone())], 300_000);
        let url = |path: &str| leak(format!("{address}{path}"));
        let engine = Download { url: url("/engine.zip"), size: archive.len() as u64, sha256: sha(&archive), name: "", unpack: &[("pack/lib/", "run.dll")] };
        let file = |url, sha256| Download { url, size: model.len() as u64, sha256, name: "model.bin", unpack: &[] };
        let all = [
            component("engine", true, &[], vec![engine]),
            component("a", false, &["engine"], vec![file(url("/model"), sha(&model))]),
            component("b", false, &["engine"], vec![file(url("/model"), sha(&model))]),
            component("damaged", false, &[], vec![file(url("/model"), sha(b"x"))]),
            component("gone", false, &[], vec![file(url("/nothing"), sha(b"y"))]),
        ];
        let folder = tempfile::tempdir().unwrap();
        let store = Store { root: folder.path().join("Thành phần"), all: &all };
        let control = Control::default();

        assert_eq!(store.missing(&all[1]).len(), 2);
        store.install(&all[1], &control).unwrap();
        assert!(requests.load(Ordering::SeqCst) >= 4, "phải tải tiếp nhiều lần");
        assert_eq!(control.progress(), 1.0);
        assert_eq!(fs::read(store.root.join("a/model.bin")).unwrap(), model);
        assert_eq!(fs::read(store.root.join("engine/run.dll")).unwrap(), b"pack/lib/run.dll");
        assert!(!store.root.join("engine/other.dll").exists() && !store.root.join(".download").exists());
        assert_eq!((store.state(&all[1]), store.state(&all[2])), (State::Ready, State::Missing));
        assert_eq!(store.missing(&all[2]).len(), 1);
        store.install(&all[2], &control).unwrap();

        // File đang mở thì không xoá được và không mất gì.
        let open = OpenOptions::new().read(true).share_mode(1).open(store.root.join("a/model.bin")).unwrap();
        assert!(store.remove(&all[1]).is_err());
        assert_eq!(store.state(&all[1]), State::Ready);
        drop(open);
        store.remove(&all[1]).unwrap();
        assert_eq!((store.state(&all[1]), store.state(&all[0])), (State::Missing, State::Ready));
        store.remove(&all[2]).unwrap();
        assert_eq!(store.state(&all[0]), State::Missing);

        assert!(store.install(&all[3], &control).is_err());
        assert_eq!(store.state(&all[3]), State::Missing);
        let error = format!("{:#}", store.install(&all[4], &control).unwrap_err());
        assert!(error.contains("404"), "{error}");
        let lock = store.lock().unwrap();
        assert!(store.install(&all[1], &control).is_err());
        drop(lock);
        control.cancel();
        assert!(store.install(&all[1], &control).is_err());
        let left: Vec<_> = fs::read_dir(&store.root).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, [".lock"]);
    }

    #[test]
    fn the_list_is_consistent() {
        for component in COMPONENTS {
            assert!(component.needs.iter().all(|n| find(n).is_some_and(|c| c.shared)), "{}", component.id);
            assert!(!component.files.is_empty() && component.page.starts_with("https://"));
            for file in component.files {
                assert!(file.url.starts_with("https://") && file.sha256.len() == 64 && file.size > 0, "{}", component.id);
                assert_ne!(file.name.is_empty(), file.unpack.is_empty(), "{}", component.id);
            }
        }
    }
}
