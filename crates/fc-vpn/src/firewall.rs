//! Chặn những đường đi vòng qua VPN, bằng tường lửa có sẵn của Windows (WFP).
//!
//! Các luật nằm trong một phiên "dynamic": chương trình tắt, kể cả tắt ngang, thì Windows tự bỏ hết luật.

use std::net::IpAddr;
use std::path::Path;

use anyhow::{Result, ensure};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::NetworkManagement::WindowsFilteringPlatform::*;
use windows::core::{GUID, HSTRING, PWSTR, w};

#[derive(Clone, Debug, PartialEq)]
pub struct Rules {
    /// Thiết bị mạng của VPN.
    pub tunnel: u64,
    /// Chương trình và máy chủ VPN: vẫn phải ra ngoài được.
    pub program: std::path::PathBuf,
    pub servers: Vec<IpAddr>,
    /// Chặn mọi thứ ngoài VPN.
    pub all: bool,
    /// Máy chủ không có IPv6 nên phải chặn IPv6, kẻo nó đi thẳng ra ngoài.
    pub ipv6: bool,
    /// Chỉ hỏi tên miền qua VPN.
    pub dns: bool,
    /// Cho đi trong mạng nhà.
    pub local: bool,
    /// Đang nối lại trong lúc chặn: phải hỏi được tên của máy chủ, ngoài ra vẫn chặn hết.
    pub names: bool,
}

pub struct Guard(HANDLE);

// SAFETY: phiên của tường lửa dùng được từ mọi luồng.
unsafe impl Send for Guard {}

impl Drop for Guard {
    fn drop(&mut self) {
        unsafe { FwpmEngineClose0(self.0) };
    }
}

const UDP: u8 = 17;
const TCP: u8 = 6;
const ICMP6: u8 = 58;

/// Điều kiện của một luật, viết bằng kiểu thường để dựng và thử được.
#[derive(Clone, Debug, PartialEq)]
enum When {
    Loopback,
    Interface(u64),
    Program,
    Protocol(u8),
    RemotePort(u16),
    /// Loại gói ICMP nằm ở chỗ của cổng phía mình.
    IcmpType(u16),
    Remote(IpAddr, u8),
}

#[derive(Debug, PartialEq)]
struct Rule {
    six: bool,
    weight: u8,
    pass: bool,
    when: Vec<When>,
}

const HOME: [(&str, u8); 6] = [("10.0.0.0", 8), ("172.16.0.0", 12), ("192.168.0.0", 16), ("169.254.0.0", 16), ("224.0.0.0", 4), ("255.255.255.255", 32)];
const HOME6: [(&str, u8); 3] = [("fe80::", 10), ("fc00::", 7), ("ff00::", 8)];

fn rules(wanted: &Rules) -> Vec<Rule> {
    let mut list = Vec::new();
    for six in [false, true] {
        let mut add = |weight, pass, when: Vec<When>| list.push(Rule { six, weight, pass, when });
        let blocked = wanted.all || six && wanted.ipv6;
        if !blocked && !wanted.dns {
            continue;
        }
        add(15, true, vec![When::Loopback]);
        // 0: chưa có thiết bị nào, lúc đang nối lại.
        if wanted.tunnel != 0 {
            add(14, true, vec![When::Interface(wanted.tunnel)]);
        }
        add(13, true, vec![When::Program]);
        for server in wanted.servers.iter().filter(|s| s.is_ipv6() == six) {
            add(13, true, vec![When::Remote(*server, if six { 128 } else { 32 })]);
        }
        if wanted.dns || wanted.all {
            for protocol in [UDP, TCP] {
                add(12, wanted.names, vec![When::Protocol(protocol), When::RemotePort(53)]);
            }
        }
        if !blocked {
            continue;
        }
        // Xin địa chỉ mạng, và tìm nhau trong mạng IPv6.
        add(11, true, vec![When::Protocol(UDP), When::RemotePort(if six { 547 } else { 67 })]);
        if six {
            for kind in 133..=137 {
                add(11, true, vec![When::Protocol(ICMP6), When::IcmpType(kind)]);
            }
        }
        if wanted.local || !wanted.all {
            let places = if six { &HOME6[..] } else { &HOME[..] };
            for (address, length) in places {
                if let Ok(address) = address.parse() {
                    add(11, true, vec![When::Remote(address, *length)]);
                }
            }
        }
        add(0, false, Vec::new());
    }
    list
}

fn check(code: u32, what: &str) -> Result<()> {
    ensure!(code == 0, "{what}: 0x{code:08x}");
    Ok(())
}

impl Guard {
    /// Không chặn gì cả, để thử phần giữ và bỏ tường.
    #[cfg(test)]
    pub fn fake() -> Guard {
        Guard(HANDLE::default())
    }

    pub fn new(wanted: &Rules) -> Result<Guard> {
        let mut name: Vec<u16> = "Ctrl-Alt-Kit VPN\0".encode_utf16().collect();
        let display = FWPM_DISPLAY_DATA0 { name: PWSTR(name.as_mut_ptr()), description: PWSTR::null() };
        let layer = GUID::new()?;
        unsafe {
            let session = FWPM_SESSION0 { displayData: display, flags: FWPM_SESSION_FLAG_DYNAMIC, ..Default::default() };
            let mut engine = HANDLE::default();
            // 10 = RPC_C_AUTHN_WINNT
            check(FwpmEngineOpen0(w!(""), 10, None, Some(&session), &mut engine), "FwpmEngineOpen0")?;
            let guard = Guard(engine);
            check(FwpmTransactionBegin0(engine, 0), "FwpmTransactionBegin0")?;
            let sublayer = FWPM_SUBLAYER0 { subLayerKey: layer, displayData: display, weight: u16::MAX, ..Default::default() };
            check(FwpmSubLayerAdd0(engine, &sublayer, None), "FwpmSubLayerAdd0")?;
            let program = AppId::of(&wanted.program)?;
            for rule in rules(wanted) {
                add(engine, layer, display, &rule, &program)?;
            }
            check(FwpmTransactionCommit0(engine), "FwpmTransactionCommit0")?;
            Ok(guard)
        }
    }
}

struct AppId(*mut FWP_BYTE_BLOB);

impl AppId {
    fn of(program: &Path) -> Result<AppId> {
        let mut blob = std::ptr::null_mut();
        check(unsafe { FwpmGetAppIdFromFileName0(&HSTRING::from(program), &mut blob) }, "FwpmGetAppIdFromFileName0")?;
        Ok(AppId(blob))
    }
}

impl Drop for AppId {
    fn drop(&mut self) {
        unsafe { FwpmFreeMemory0((&raw mut self.0).cast()) };
    }
}

unsafe fn add(engine: HANDLE, layer: GUID, display: FWPM_DISPLAY_DATA0, rule: &Rule, program: &AppId) -> Result<()> {
    // Các giá trị mà điều kiện trỏ tới; phải sống tới hết lời gọi và không được dời chỗ.
    let (mut wide, mut four, mut six) = (Box::new(0u64), Box::new(FWP_V4_ADDR_AND_MASK::default()), Box::new(FWP_V6_ADDR_AND_MASK::default()));
    let mut conditions = Vec::new();
    for when in &rule.when {
        let (field, matching, kind, value) = match when {
            When::Loopback => (FWPM_CONDITION_FLAGS, FWP_MATCH_FLAGS_ALL_SET, FWP_UINT32, FWP_CONDITION_VALUE0_0 { uint32: FWP_CONDITION_FLAG_IS_LOOPBACK }),
            When::Interface(luid) => {
                *wide = *luid;
                (FWPM_CONDITION_IP_LOCAL_INTERFACE, FWP_MATCH_EQUAL, FWP_UINT64, FWP_CONDITION_VALUE0_0 { uint64: &mut *wide })
            }
            When::Program => (FWPM_CONDITION_ALE_APP_ID, FWP_MATCH_EQUAL, FWP_BYTE_BLOB_TYPE, FWP_CONDITION_VALUE0_0 { byteBlob: program.0 }),
            When::Protocol(protocol) => (FWPM_CONDITION_IP_PROTOCOL, FWP_MATCH_EQUAL, FWP_UINT8, FWP_CONDITION_VALUE0_0 { uint8: *protocol }),
            When::RemotePort(port) => (FWPM_CONDITION_IP_REMOTE_PORT, FWP_MATCH_EQUAL, FWP_UINT16, FWP_CONDITION_VALUE0_0 { uint16: *port }),
            When::IcmpType(kind) => (FWPM_CONDITION_IP_LOCAL_PORT, FWP_MATCH_EQUAL, FWP_UINT16, FWP_CONDITION_VALUE0_0 { uint16: *kind }),
            When::Remote(IpAddr::V4(address), length) => {
                *four = FWP_V4_ADDR_AND_MASK { addr: u32::from(*address), mask: u32::MAX.checked_shl(32 - *length as u32).unwrap_or(0) };
                (FWPM_CONDITION_IP_REMOTE_ADDRESS, FWP_MATCH_EQUAL, FWP_V4_ADDR_MASK, FWP_CONDITION_VALUE0_0 { v4AddrMask: &mut *four })
            }
            When::Remote(IpAddr::V6(address), length) => {
                *six = FWP_V6_ADDR_AND_MASK { addr: address.octets(), prefixLength: *length };
                (FWPM_CONDITION_IP_REMOTE_ADDRESS, FWP_MATCH_EQUAL, FWP_V6_ADDR_MASK, FWP_CONDITION_VALUE0_0 { v6AddrMask: &mut *six })
            }
        };
        conditions.push(FWPM_FILTER_CONDITION0 { fieldKey: field, matchType: matching, conditionValue: FWP_CONDITION_VALUE0 { r#type: kind, Anonymous: value } });
    }
    let places = if rule.six { [FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V6] } else { [FWPM_LAYER_ALE_AUTH_CONNECT_V4, FWPM_LAYER_ALE_AUTH_RECV_ACCEPT_V4] };
    for place in places {
        let filter = FWPM_FILTER0 {
            displayData: display,
            // Chương trình khác không được cho qua thứ đã chặn ở đây.
            flags: if rule.pass { FWPM_FILTER_FLAGS(0) } else { FWPM_FILTER_FLAG_CLEAR_ACTION_RIGHT },
            layerKey: place,
            subLayerKey: layer,
            weight: FWP_VALUE0 { r#type: FWP_UINT8, Anonymous: FWP_VALUE0_0 { uint8: rule.weight } },
            numFilterConditions: conditions.len() as u32,
            filterCondition: if conditions.is_empty() { std::ptr::null_mut() } else { conditions.as_mut_ptr() },
            action: FWPM_ACTION0 { r#type: if rule.pass { FWP_ACTION_PERMIT } else { FWP_ACTION_BLOCK }, ..Default::default() },
            ..Default::default()
        };
        check(unsafe { FwpmFilterAdd0(engine, &filter, None, None) }, &format!("FwpmFilterAdd0 {rule:?}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wanted() -> Rules {
        Rules { tunnel: 7, program: "C:\\a.exe".into(), servers: vec!["45.1.2.3".parse().unwrap(), "2001:db8::7".parse().unwrap()], all: false, ipv6: false, dns: false, local: true, names: false }
    }

    /// Luật nào thắng với một gói tin, tính như Windows: nặng nhất trước, không luật nào thì cho qua.
    fn passes(rules: &[Rule], six: bool, interface: u64, protocol: u8, port: u16, remote: &str) -> bool {
        let remote: IpAddr = remote.parse().unwrap();
        let inside = |base: &IpAddr, length: u8| match (base, &remote) {
            (IpAddr::V4(a), IpAddr::V4(b)) => length == 0 || u32::from(*a) >> (32 - length as u32) == u32::from(*b) >> (32 - length as u32),
            (IpAddr::V6(a), IpAddr::V6(b)) => u128::from(*a) >> (128 - length as u32) == u128::from(*b) >> (128 - length as u32),
            _ => false,
        };
        let fits = |when: &When| match when {
            When::Loopback => remote.is_loopback(),
            When::Interface(i) => *i == interface,
            When::Program => false,
            When::Protocol(p) => *p == protocol,
            When::RemotePort(p) | When::IcmpType(p) => *p == port,
            When::Remote(base, length) => inside(base, *length),
        };
        // Windows coi nhiều điều kiện cùng loại là "hoặc"; ở đây mỗi luật chỉ dùng mỗi loại một lần.
        rules.iter().filter(|r| r.six == six && r.when.iter().all(&fits)).max_by_key(|r| (r.weight, !r.pass)).is_none_or(|r| r.pass)
    }

    #[test]
    fn nothing_is_blocked_without_a_reason() {
        assert!(rules(&wanted()).is_empty());
    }

    #[test]
    fn names_are_only_asked_through_the_tunnel() {
        let rules = rules(&Rules { dns: true, ipv6: true, ..wanted() });
        assert!(!passes(&rules, false, 1, UDP, 53, "192.168.1.1") && !passes(&rules, false, 1, TCP, 53, "8.8.8.8"));
        assert!(passes(&rules, false, 7, UDP, 53, "8.8.8.8") && passes(&rules, false, 1, TCP, 443, "8.8.8.8"));
        // Máy chủ không có IPv6: chỉ còn mạng nhà.
        assert!(!passes(&rules, true, 1, TCP, 443, "2606::1") && passes(&rules, true, 1, TCP, 443, "fe80::1") && passes(&rules, true, 1, UDP, 1, "::1"));
    }

    #[test]
    fn only_names_get_out_while_connecting_again() {
        let rules = rules(&Rules { all: true, names: true, local: false, tunnel: 0, servers: Vec::new(), ..wanted() });
        for six in [false, true] {
            let far = if six { "2606::1" } else { "8.8.8.8" };
            assert!(passes(&rules, six, 1, UDP, 53, far) && !passes(&rules, six, 1, TCP, 443, far));
        }
    }

    #[test]
    fn everything_outside_the_tunnel_is_blocked() {
        for local in [true, false] {
            let rules = rules(&Rules { all: true, local, ..wanted() });
            assert!(!passes(&rules, false, 1, TCP, 443, "8.8.8.8") && !passes(&rules, true, 1, TCP, 443, "2606::1"));
            assert!(passes(&rules, false, 7, TCP, 443, "8.8.8.8") && passes(&rules, false, 1, UDP, 1194, "45.1.2.3") && passes(&rules, true, 1, UDP, 1194, "2001:db8::7"));
            assert!(passes(&rules, false, 1, UDP, 67, "255.255.255.255") && passes(&rules, false, 1, TCP, 1, "127.0.0.1"));
            assert!(passes(&rules, true, 1, ICMP6, 135, "2606::1") && !passes(&rules, true, 1, ICMP6, 128, "2606::1"));
            assert_eq!(passes(&rules, false, 1, TCP, 445, "192.168.1.9"), local);
            assert!(!passes(&rules, false, 1, UDP, 53, "192.168.1.1"));
        }
    }
}
