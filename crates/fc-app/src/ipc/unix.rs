//! Socket trong thư mục riêng của người dùng.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use super::Item;

/// Thư mục tạm của macOS là của riêng từng người. Trên Linux `/tmp` là của chung, nên dùng thư mục riêng của phiên đăng nhập.
fn address(name: &str) -> PathBuf {
    let own = if cfg!(target_os = "macos") { None } else { std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|f| f.is_dir()) };
    let folder = own.unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            return std::env::temp_dir();
        }
        let folder = PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/ctrl-alt-kit");
        let _ = std::fs::create_dir_all(&folder);
        folder
    });
    folder.join(format!("ctrlaltkit-{name}.sock"))
}

/// Trả `false` nếu không có cửa sổ nào nhận.
pub fn send(name: &str, items: &[Item]) -> bool {
    let deliver = || -> std::io::Result<bool> {
        let mut stream = UnixStream::connect(address(name))?;
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        stream.write_all(&serde_json::to_vec(items)?)?;
        stream.shutdown(Shutdown::Write)?;
        let mut answer = [0];
        stream.read_exact(&mut answer)?;
        Ok(answer == [1])
    };
    deliver().unwrap_or(false)
}

/// Nhận danh sách file từ các lần mở sau. `wake` được gọi sau mỗi lần nhận.
pub fn listen(name: &'static str, wake: impl Fn() + Send + 'static) -> Receiver<Vec<Item>> {
    let (sender, receiver) = channel();
    std::thread::spawn(move || {
        let address = address(name);
        // Cửa sổ khác đang nhận thì để yên cho nó; socket sót lại của lần trước thì bỏ.
        if UnixStream::connect(&address).is_ok() {
            return;
        }
        let _ = std::fs::remove_file(&address);
        let Ok(listener) = UnixListener::bind(&address) else { return };
        for mut stream in listener.incoming().flatten() {
            let mut data = Vec::new();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
            let items = stream.read_to_end(&mut data).ok().and_then(|_| serde_json::from_slice::<Vec<Item>>(&data).ok());
            let accepted = items.is_some_and(|items| sender.send(items).is_ok());
            wake();
            let _ = stream.write_all(&[accepted as u8]);
        }
    });
    receiver
}
