//! VPN: đọc cấu hình OpenVPN và WireGuard, danh sách máy chủ Surfshark, và phần chạy bằng quyền quản trị.

pub mod manage;
pub mod ovpn;
pub mod plan;
pub mod profiles;
pub mod surfshark;
pub mod wireguard;

#[cfg(windows)]
mod adapter;
#[cfg(windows)]
mod engines;
#[cfg(windows)]
mod firewall;
#[cfg(windows)]
mod helper;
#[cfg(windows)]
mod openvpn;
#[cfg(windows)]
mod pipe;
#[cfg(windows)]
mod tunnel;

#[cfg(windows)]
pub use helper::{is_installed, remove, serve};
#[cfg(windows)]
pub use pipe::{Link, user_sid};
