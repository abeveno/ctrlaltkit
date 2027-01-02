//! Nối một kế hoạch từ đầu tới cuối: dựng thiết bị mạng, chạy động cơ, đặt tên miền, chặn đường đi vòng.

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Result;
use fc_model::lang::tr;

use crate::adapter::{self, Driver};
use crate::engines::{self, WireGuardEngine, run, system_program};
use crate::firewall::{Guard, Rules};
use crate::openvpn::{self, News};
use crate::plan::{Answer, Engine, Phase, Plan, Status};
use crate::{manage, ovpn, wireguard};

const TUNNEL: &str = "CtrlAltKit";
const LOG: usize = 400;

pub type Shared = Arc<Mutex<Status>>;

pub fn with<T>(shared: &Shared, change: impl FnOnce(&mut Status) -> T) -> T {
    change(&mut shared.lock().unwrap_or_else(|e| e.into_inner()))
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn note(shared: &Shared, text: impl Into<String>) {
    with(shared, |s| {
        s.log.push(text.into());
        if s.log.len() > LOG {
            s.log.remove(0);
        }
    });
}

fn phase(shared: &Shared, phase: Phase) {
    with(shared, |s| s.phase = phase);
}

/// Chạy tới khi bị bảo dừng hoặc hỏng. Trả về tường chặn còn phải giữ khi đứt mà người dùng đã chọn chặn.
pub fn connect(plan: &Plan, downloads: &Path, shared: &Shared, stop: &AtomicBool, answers: &Receiver<Answer>, kept: &mut Option<Guard>) -> Result<()> {
    phase(shared, Phase::Connecting(tr("Getting ready...", "Đang chuẩn bị...").into()));
    match &plan.engine {
        Engine::OpenVpn { text, user, password, key_password } => {
            let profile = ovpn::strict(text)?;
            let engines = engines::openvpn(downloads)?;
            let driver = if profile.needs_tap() { Driver::Tap } else { Driver::Dco };
            adapter::ensure(driver, &engines)?;
            let name = driver.adapter();
            let everything = text.lines().any(|l| l.starts_with("redirect-gateway"));
            let folder = engines::private_folder()?;
            let job = openvpn::Job { program: &engines.openvpn, folder: &folder, text: &profile.text(), arguments: &["--dev-node", name, "--windows-driver", driver.name(), "--persist-remote-ip"], user, password, key_password };
            let mut pushed = Vec::new();
            let result = openvpn::run(&job, stop, answers, |news| {
                match news {
                    News::Phase(new) => phase(shared, new),
                    News::Log(text) => note(shared, text),
                    News::Bytes(received, sent) => with(shared, |s| (s.received, s.sent) = (received, sent)),
                    News::Pushed(options) => pushed = options,
                    News::Connected { local, server } => {
                        let servers = manage::name_servers(&pushed);
                        adapter::set_name_servers(name, &servers)?;
                        let has = |option: &str| pushed.iter().any(|p| p.starts_with(option));
                        let everything = everything || has("redirect-gateway");
                        let rules = Rules {
                            tunnel: adapter::luid(name).unwrap_or(0),
                            program: engines.openvpn.clone(),
                            server: openvpn::address(&server),
                            all: plan.protect && everything,
                            ipv6: everything && !has("ifconfig-ipv6"),
                            dns: everything && !servers.is_empty(),
                            local: plan.local,
                        };
                        // Dựng tường mới trước khi bỏ tường cũ, để không hở lúc nào.
                        *kept = Some(Guard::new(&rules)?);
                        with(shared, |s| {
                            if s.since == 0 {
                                s.since = now();
                            }
                            (s.phase, s.address, s.server, s.protected) = (Phase::On, local, server, rules.all);
                        });
                    }
                }
                Ok(())
            });
            let _ = adapter::set_name_servers(name, &[]);
            result
        }
        Engine::WireGuard { text } => {
            let mut profile = wireguard::read(text)?;
            let engine = engines::wireguard(downloads)?;
            let everything = profile.takes_everything();
            let strict = plan.protect && everything && profile.peers.len() == 1;
            // Chặn IPv6 đi thẳng ra ngoài khi máy chủ chỉ có IPv4.
            let four_only = everything && !profile.peers.iter().any(|p| p.allowed.iter().any(|a| a.contains(':')));
            if strict {
                profile.peers[0].allowed = vec!["0.0.0.0/0".into(), "::/0".into()];
            } else if four_only {
                with(shared, |s| s.log.push("IPv6: blocked outside the tunnel".into()));
            }
            let result = wire(&engine, &profile, strict, four_only && !strict, shared, stop, kept);
            remove_service(&engine.program);
            result
        }
    }
}

pub fn remove_service(program: &Path) {
    let _ = run(Command::new(program).args(["/uninstalltunnelservice", TUNNEL]));
}

fn wire(engine: &WireGuardEngine, profile: &wireguard::WireGuard, strict: bool, four_only: bool, shared: &Shared, stop: &AtomicBool, kept: &mut Option<Guard>) -> Result<()> {
    remove_service(&engine.program);
    let file = engines::private_folder()?.join(format!("{TUNNEL}.conf"));
    std::fs::write(&file, profile.text(strict))?;
    let started = run(Command::new(&engine.program).arg("/installtunnelservice").arg(&file));
    let clean = || _ = std::fs::remove_file(&file);
    if let Err(error) = started {
        clean();
        return Err(error);
    }
    // Chỉ chạy khi được bảo, không tự bật lại mỗi lần mở máy.
    let _ = run(Command::new(system_program("sc.exe")?).args(["config", &format!("WireGuardTunnel${TUNNEL}"), "start=", "demand"]));
    phase(shared, Phase::Connecting(tr("Waiting for the server...", "Đang chờ máy chủ...").into()));
    let begun = Instant::now();
    let result = loop {
        if stop.load(Ordering::Relaxed) {
            break Ok(());
        }
        std::thread::sleep(Duration::from_millis(500));
        let Ok(text) = run(Command::new(&engine.tool).args(["show", TUNNEL, "dump"])) else {
            if begun.elapsed() > Duration::from_secs(20) {
                break Err(anyhow::anyhow!("{}", tr("WireGuard did not start.", "WireGuard không chạy lên được.")));
            }
            continue;
        };
        let seen = read_dump(&text);
        let fresh = seen.handshake > 0 && now().saturating_sub(seen.handshake) < 200;
        with(shared, |s| (s.received, s.sent, s.server) = (seen.received, seen.sent, seen.server.clone()));
        let on = with(shared, |s| s.since > 0);
        if fresh && !on {
            if four_only {
                let rules = Rules { tunnel: adapter::luid(TUNNEL).unwrap_or(0), program: engine.program.clone(), server: None, all: false, ipv6: true, dns: false, local: true };
                match Guard::new(&rules) {
                    Ok(guard) => *kept = Some(guard),
                    Err(error) => break Err(error),
                }
            }
            with(shared, |s| (s.phase, s.since, s.address, s.protected) = (Phase::On, now(), profile.addresses.join(", "), strict));
        } else if on {
            phase(shared, if fresh { Phase::On } else { Phase::Connecting(tr("The connection dropped. Connecting again...", "Bị rớt. Đang nối lại...").into()) });
        } else if begun.elapsed() > Duration::from_secs(25) {
            break Err(anyhow::anyhow!("{}", tr("The server did not answer. Check that the public key is registered with the VPN provider.", "Máy chủ không trả lời. Hãy xem khoá công khai đã đăng ký với nhà cung cấp VPN chưa.")));
        }
    };
    clean();
    result
}

#[derive(Debug, Default, PartialEq)]
struct Dump {
    server: String,
    handshake: u64,
    received: u64,
    sent: u64,
}

/// `wg show <tên> dump`: dòng đầu là của máy này, mỗi dòng sau là một đầu bên kia.
fn read_dump(text: &str) -> Dump {
    let mut dump = Dump::default();
    for line in text.lines().skip(1) {
        let parts: Vec<&str> = line.split('\t').collect();
        let number = |i: usize| parts.get(i).and_then(|p| p.parse::<u64>().ok()).unwrap_or(0);
        if dump.server.is_empty() {
            dump.server = parts.get(2).filter(|e| **e != "(none)").copied().unwrap_or_default().to_owned();
        }
        dump.handshake = dump.handshake.max(number(4));
        dump.received += number(5);
        dump.sent += number(6);
    }
    dump
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wireguard_numbers_are_read() {
        let text = "priv\tpub\t51820\toff\nkey\t(none)\t45.1.2.3:51820\t0.0.0.0/0\t1700000000\t100\t200\t25\nkey2\t(none)\t(none)\t10.0.0.0/8\t0\t1\t2\toff\n";
        assert_eq!(read_dump(text), Dump { server: "45.1.2.3:51820".into(), handshake: 1_700_000_000, received: 101, sent: 202 });
        assert_eq!(read_dump(""), Dump::default());
    }
}
