//! `curl` có sẵn trong macOS và các bản Linux thường dùng.

use std::io::{BufRead, BufReader, Read};
use std::process::{Child, ChildStdout, Command, Stdio};

use anyhow::{Context, Result, bail};

/// Một yêu cầu đã có trả lời. `curl` bị dừng khi biến này mất.
pub struct Response {
    child: Child,
    output: BufReader<ChildStdout>,
    pub status: u32,
}

/// Gửi yêu cầu GET, lấy từ byte thứ `start`.
pub fn send(url: &str, start: u64) -> Result<Response> {
    let mut command = Command::new("/usr/bin/curl");
    // `-q` bỏ qua thiết lập riêng của người dùng; `--include` đặt phần đầu của câu trả lời trước nội dung.
    command.args(["-q", "--silent", "--show-error", "--location", "--include", "--suppress-connect-headers", "--proto", "=https,http", "--proto-redir", "=https,http"]);
    command.args(["--connect-timeout", "15", "--speed-limit", "1", "--speed-time", "20", "--user-agent", "CtrlAltKit"]);
    if start > 0 {
        command.args(["--range", &format!("{start}-")]);
    }
    let mut child = command.args(["--url", url]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("curl")?;
    let output = BufReader::new(child.stdout.take().context("no output pipe")?);
    let mut response = Response { child, output, status: 0 };
    loop {
        response.status = response.read_head()?;
        // Mỗi lần được chỉ sang địa chỉ khác, `curl` in thêm một phần đầu.
        if !(300..400).contains(&response.status) {
            return Ok(response);
        }
    }
}

impl Response {
    /// Đọc một phần đầu, tới hết dòng trống, và trả về mã trạng thái.
    fn read_head(&mut self) -> Result<u32> {
        let mut status = None;
        loop {
            let mut line = Vec::new();
            if self.output.read_until(b'\n', &mut line)? == 0 {
                return Err(self.failure());
            }
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            match status {
                None => status = Some(line.split(' ').nth(1).and_then(|s| s.parse().ok()).with_context(|| format!("unexpected answer: {line}"))?),
                Some(status) if line.is_empty() => return Ok(status),
                _ => {}
            }
        }
    }

    fn failure(&mut self) -> anyhow::Error {
        let mut text = String::new();
        if let Some(errors) = &mut self.child.stderr {
            let _ = errors.read_to_string(&mut text);
        }
        anyhow::anyhow!("{}", if text.trim().is_empty() { "the connection was closed" } else { text.trim() })
    }

    /// Đọc phần tiếp theo vào `buffer`; 0 là hết.
    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let count = self.output.read(buffer)?;
        if count == 0 && !self.child.wait()?.success() {
            bail!(self.failure());
        }
        Ok(count)
    }
}

impl Drop for Response {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
