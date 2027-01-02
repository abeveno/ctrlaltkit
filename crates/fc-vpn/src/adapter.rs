//! Thiết bị mạng của VPN: cài trình điều khiển, tạo thiết bị riêng, đặt máy chủ tên miền.

use std::net::IpAddr;
use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, ensure};
use windows::Win32::NetworkManagement::IpHelper::{ConvertInterfaceAliasToLuid, ConvertInterfaceLuidToGuid, DNS_INTERFACE_SETTINGS, DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_IPV6, DNS_SETTING_NAMESERVER, SetInterfaceDnsSettings};
use windows::Win32::NetworkManagement::Ndis::NET_LUID_LH;
use windows::core::{GUID, HSTRING, PWSTR};

use crate::engines::{Engines, run, system_program};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Driver {
    /// Nhanh: mã hoá trong nhân Windows.
    Dco,
    /// Cho máy chủ cũ.
    Tap,
}

impl Driver {
    pub fn adapter(self) -> &'static str {
        match self {
            Driver::Dco => "Ctrl-Alt-Kit VPN",
            Driver::Tap => "Ctrl-Alt-Kit VPN (TAP)",
        }
    }

    /// Tên trong thiết lập của OpenVPN.
    pub fn name(self) -> &'static str {
        match self {
            Driver::Dco => "ovpn-dco",
            Driver::Tap => "tap-windows6",
        }
    }

    fn hardware(self) -> &'static str {
        match self {
            Driver::Dco => "ovpn-dco",
            Driver::Tap => r"root\tap0901",
        }
    }

    fn setup(self, engines: &Engines) -> &Path {
        match self {
            Driver::Dco => &engines.dco,
            Driver::Tap => &engines.tap,
        }
    }
}

/// Số của thiết bị mạng có tên này.
pub fn luid(name: &str) -> Option<u64> {
    let mut luid = NET_LUID_LH::default();
    unsafe { ConvertInterfaceAliasToLuid(&HSTRING::from(name), &mut luid).is_ok().then(|| luid.Value) }
}

/// Có sẵn thì dùng lại; chưa có thì cài trình điều khiển và tạo.
pub fn ensure(driver: Driver, engines: &Engines) -> Result<()> {
    if luid(driver.adapter()).is_some() {
        return Ok(());
    }
    let create = || run(Command::new(&engines.tapctl).args(["create", "--hwid", driver.hardware(), "--name", driver.adapter()]));
    // Trình điều khiển có thể đã nằm trong máy nhờ một ứng dụng VPN khác.
    if create().is_err() {
        run(Command::new(system_program("pnputil.exe")?).arg("/add-driver").arg(driver.setup(engines)).arg("/install"))?;
        create()?;
    }
    for _ in 0..50 {
        if luid(driver.adapter()).is_some() {
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    anyhow::bail!("the network adapter did not appear")
}

pub fn remove(tapctl: &Path) {
    for driver in [Driver::Dco, Driver::Tap] {
        if luid(driver.adapter()).is_some() {
            let _ = run(Command::new(tapctl).args(["delete", driver.adapter()]));
        }
    }
}

/// Đặt máy chủ tên miền; danh sách rỗng là trả về như cũ.
pub fn set_name_servers(adapter: &str, servers: &[IpAddr]) -> Result<()> {
    let luid = NET_LUID_LH { Value: luid(adapter).context("the network adapter is gone")? };
    let mut guid = GUID::zeroed();
    unsafe { ConvertInterfaceLuidToGuid(&luid, &mut guid).ok()? };
    for six in [false, true] {
        let list: Vec<String> = servers.iter().filter(|s| s.is_ipv6() == six).map(|s| s.to_string()).collect();
        if six && list.is_empty() && !servers.is_empty() {
            continue;
        }
        let mut text: Vec<u16> = list.join(",").encode_utf16().chain([0]).collect();
        let flags = DNS_SETTING_NAMESERVER | if six { DNS_SETTING_IPV6 } else { 0 };
        let settings = DNS_INTERFACE_SETTINGS { Version: DNS_INTERFACE_SETTINGS_VERSION1, Flags: flags as u64, NameServer: PWSTR(text.as_mut_ptr()), ..Default::default() };
        let result = unsafe { SetInterfaceDnsSettings(guid, &settings) };
        // Thiết bị tắt IPv6 thì không có gì để đặt.
        ensure!(result.is_ok() || six, "SetInterfaceDnsSettings: {}", result.0);
    }
    if let Ok(program) = system_program("ipconfig.exe") {
        let _ = run(Command::new(program).arg("/flushdns"));
    }
    Ok(())
}

