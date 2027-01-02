//! Những gì cửa sổ và phần chạy bằng quyền quản trị nói với nhau. Mỗi câu là một dòng JSON.

use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Engine {
    OpenVpn {
        text: String,
        user: String,
        password: String,
        /// Mật khẩu mở khoá riêng trong cấu hình.
        key_password: String,
    },
    WireGuard { text: String },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    /// Mã của cấu hình, để cửa sổ mở sau biết đang nối cái nào.
    pub id: String,
    pub name: String,
    pub engine: Engine,
    /// Chặn mọi đường ra ngoài VPN, kể cả lúc VPN đứt.
    pub protect: bool,
    /// Khi chặn vẫn cho đi trong mạng nhà: máy in, ổ mạng.
    pub local: bool,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Connect(Box<Plan>),
    Answer(Answer),
    Disconnect,
    Status,
    /// Ngắt rồi tắt hẳn phần quản trị, để thay hoặc gỡ được ứng dụng.
    Leave,
}

/// Điều máy chủ hỏi thêm lúc đang nối.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Question {
    Login { again: bool },
    KeyPassword { again: bool },
    /// Mã dùng một lần; `shown`: gõ tới đâu hiện tới đó.
    Code { text: String, shown: bool },
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum Answer {
    Login { user: String, password: String },
    KeyPassword(String),
    Code(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Phase {
    #[default]
    Off,
    /// Kèm việc đang làm.
    Connecting(String),
    Asking(Question),
    On,
    Failed(String),
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    pub phase: Phase,
    pub id: String,
    pub name: String,
    /// Lúc nối được, tính bằng giây từ 1970.
    pub since: u64,
    /// Địa chỉ trong mạng VPN và địa chỉ máy chủ.
    pub address: String,
    pub server: String,
    pub received: u64,
    pub sent: u64,
    pub protected: bool,
    /// Nhật ký gần đây.
    pub log: Vec<String>,
}

impl Status {
    pub fn is_busy(&self) -> bool {
        matches!(self.phase, Phase::Connecting(_) | Phase::Asking(_) | Phase::On)
    }
}
