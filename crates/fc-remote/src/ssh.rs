//! Nối và đăng nhập SSH.

use std::borrow::Cow;
use std::future::Future;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use fc_model::lang::tr;
use russh::client::{self, AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{MethodKind, MethodSet, Preferred, cipher, kex, mac};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use crate::{Answer, Around, Forward, Protocol, Question, Secret, Server, trust};

const WAIT: Duration = Duration::from_secs(20);
/// Chừng này giây cho lời chào và bắt tay; thiết bị yếu tính khoá khá lâu.
const HANDSHAKE: u32 = if cfg!(test) { 8 } else { 45 };
/// Số lần được gõ lại mật khẩu; máy chủ thường ngắt sau vài lần sai.
const TRIES: usize = 3;

pub struct Client {
    host: String,
    port: u16,
    around: Around,
    greeting: Arc<Mutex<String>>,
    /// Đang chờ người dùng xem khoá của máy chủ.
    asking: Arc<AtomicBool>,
}

impl client::Handler for Client {
    type Error = anyhow::Error;

    async fn auth_banner(&mut self, banner: &str, _: &mut client::Session) -> Result<()> {
        self.greeting.lock().unwrap_or_else(|e| e.into_inner()).push_str(banner);
        Ok(())
    }

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else { return Ok(false) };
        let (host, port, around, key) = (self.host.clone(), self.port, self.around.clone(), key.clone());
        self.asking.store(true, Ordering::Relaxed);
        let checked = tokio::task::spawn_blocking(move || check(&host, port, &around, &key)).await;
        self.asking.store(false, Ordering::Relaxed);
        checked??;
        Ok(true)
    }
}

fn write(key: &PublicKey) -> Result<(String, String)> {
    let text = key.to_openssh()?;
    let mut parts = text.split_whitespace();
    Ok((parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned()))
}

/// Khoá đã biết của nơi này: của riêng ta trước, không có thì xem của OpenSSH (chỉ đọc).
fn known(host: &str, port: u16, around: &Around) -> Result<Vec<(String, String)>> {
    let ours = trust::known(&around.folder, host, port)?;
    if !ours.is_empty() {
        return Ok(ours);
    }
    let file = std::env::home_dir().map(|h| h.join(".ssh").join("known_hosts"));
    Ok(file.map_or_else(Vec::new, |f| known_to_openssh(&f, host, port)))
}

/// Thư viện bỏ cả file khi gặp một dòng nó không hiểu (loại khoá lạ, chữ hỏng). Mất các khoá đã biết thì một máy giả
/// sẽ chỉ bị coi là máy mới gặp, nên khi đó đọc lại, chỉ bỏ những dòng hỏng.
fn known_to_openssh(file: &Path, host: &str, port: u16) -> Vec<(String, String)> {
    use russh::keys::known_hosts::known_host_keys_path;
    let keys = known_host_keys_path(host, port, file).or_else(|_| -> Result<_> {
        let text = std::fs::read(file)?;
        let good = |line: &&[u8]| std::str::from_utf8(line).is_ok_and(|l| l.split(' ').nth(2).is_some_and(|k| russh::keys::parse_public_key_base64(k).is_ok()));
        let kept: Vec<&[u8]> = text.split_inclusive(|b| *b == b'\n').filter(good).collect();
        let copy = fc_engine::platform::temporary_file("hosts");
        let keys = std::fs::File::create_new(&copy).and_then(|mut f| std::io::Write::write_all(&mut f, &kept.concat())).map_err(Into::into).and_then(|()| Ok(known_host_keys_path(host, port, &copy)?));
        let _ = std::fs::remove_file(&copy);
        keys
    });
    keys.unwrap_or_default().iter().filter_map(|(_, key)| write(key).ok()).collect()
}

fn check(host: &str, port: u16, around: &Around, key: &PublicKey) -> Result<()> {
    let (kind, text) = write(key)?;
    let known = known(host, port, around)?;
    if known.iter().any(|(k, t)| *k == kind && *t == text) {
        return Ok(());
    }
    let (place, fingerprint) = (format!("{host}:{port}"), key.fingerprint(HashAlg::Sha256).to_string());
    let question = if known.is_empty() {
        Question::NewHost { host: place, kind: kind.clone(), fingerprint }
    } else {
        Question::ChangedHost { host: place, kind: kind.clone(), fingerprint }
    };
    trust::decide(around, question, host, port, &kind, &text)
}

fn preferred(server: &Server, known: &[(String, String)]) -> Preferred {
    let mut preferred = Preferred::DEFAULT;
    // Xin đúng loại khoá đã biết trước, để máy chủ có nhiều khoá không bị coi là đã đổi.
    let mut keys = preferred.key.to_vec();
    keys.sort_by_key(|k| !known.iter().any(|(kind, _)| *kind == k.to_string() || (kind == "ssh-rsa" && matches!(k, russh::keys::Algorithm::Rsa { .. }))));
    if server.old {
        preferred.kex = [&*preferred.kex, &[kex::DH_GEX_SHA1, kex::DH_G14_SHA1, kex::DH_G1_SHA1]].concat().into();
        preferred.cipher = [&*preferred.cipher, &[cipher::AES_256_CBC, cipher::AES_192_CBC, cipher::AES_128_CBC]].concat().into();
        preferred.mac = [&*preferred.mac, &[mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]].concat().into();
    } else {
        // Chữ ký SHA-1 đã bị phá, chỉ dùng khi người dùng bật "thiết bị cũ".
        keys.retain(|k| !matches!(k, russh::keys::Algorithm::Rsa { hash: None }));
    }
    preferred.key = keys.into();
    if server.compress {
        let mut ways = preferred.compression.to_vec();
        ways.rotate_left(1);
        preferred.compression = Cow::Owned(ways);
    }
    preferred
}

/// Một đường nối đã đăng nhập.
pub struct Linked {
    pub handle: client::Handle<Client>,
    /// Lời chào của máy chủ.
    pub greeting: String,
    /// Máy chủ trung gian phải còn sống thì đường này mới còn.
    _through: Option<Arc<Linked>>,
}

pub fn connect<'a>(server: &'a Server, around: &'a Around) -> Pin<Box<dyn Future<Output = Result<Linked>> + Send + 'a>> {
    Box::pin(connect_deep(server, around, 0))
}

fn connect_deep<'a>(server: &'a Server, around: &'a Around, depth: usize) -> Pin<Box<dyn Future<Output = Result<Linked>> + Send + 'a>> {
    Box::pin(async move {
        let (host, port) = (server.host.trim().to_owned(), server.port());
        let greeting = Arc::new(Mutex::new(String::new()));
        let asking = Arc::new(AtomicBool::new(false));
        let client = Client { host: host.clone(), port, around: around.clone(), greeting: greeting.clone(), asking: asking.clone() };
        let known = known(&host, port, around)?;
        let config = Arc::new({
            let mut config = client::Config::default();
            config.preferred = preferred(server, &known);
            config.keepalive_interval = (server.keep_alive > 0).then(|| Duration::from_secs(server.keep_alive.into()));
            config.keepalive_max = 3;
            config.nodelay = true;
            config
        });
        let refused = || format!("{} {host}:{port}", tr("Could not connect to", "Không nối được tới"));
        let through = match &server.through {
            None => None,
            Some(id) => {
                let hop = around.servers.iter().find(|s| s.id == *id && s.protocol == Protocol::Ssh);
                let hop = hop.with_context(|| tr("The server to go through is no longer saved.", "Máy chủ trung gian không còn trong danh sách."))?;
                if depth >= 4 {
                    bail!("{}", tr("The servers to go through form a loop.", "Các máy chủ trung gian nối vòng vào nhau."));
                }
                Some(Arc::new(connect_deep(hop, around, depth + 1).await?))
            }
        };
        let mut handle = match &through {
            None => {
                let stream = tokio::time::timeout(WAIT, TcpStream::connect((host.as_str(), port))).await;
                let stream = stream.map_err(|_| late()).and_then(|s| Ok(s?)).with_context(refused)?;
                let _ = stream.set_nodelay(true);
                in_time(&asking, client::connect_stream(config, stream, client)).await
            }
            Some(hop) => {
                let channel = in_time(&asking, async { Ok(hop.handle.channel_open_direct_tcpip(host.clone(), port.into(), "127.0.0.1", 0).await?) }).await.with_context(refused)?;
                in_time(&asking, client::connect_stream(config, channel.into_stream(), client)).await
            }
        }
        .with_context(refused)?;
        sign_in(&mut handle, server, around).await?;
        let greeting = greeting.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Ok(Linked { handle, greeting, _through: through })
    })
}

fn late() -> anyhow::Error {
    anyhow::anyhow!("{}", tr("the server did not answer in time", "máy chủ không trả lời kịp"))
}

/// Cổng mở mà không ai nói gì thì không chờ mãi; lúc người dùng đang xem khoá thì không tính giờ.
async fn in_time<T>(asking: &AtomicBool, work: impl Future<Output = Result<T>>) -> Result<T> {
    let mut work = std::pin::pin!(work);
    let mut left = HANDSHAKE;
    loop {
        tokio::select! {
            done = &mut work => return done,
            () = tokio::time::sleep(Duration::from_secs(1)) => {
                left -= u32::from(!asking.load(Ordering::Relaxed));
                if left == 0 {
                    return Err(late());
                }
            }
        }
    }
}

async fn ask(around: &Around, question: Question) -> Result<Answer> {
    let asker = around.asker.clone();
    Ok(tokio::task::spawn_blocking(move || asker.ask(question)).await?)
}

fn stopped() -> anyhow::Error {
    anyhow::anyhow!("{}", tr("Signing in was canceled.", "Đã thôi đăng nhập."))
}

/// Một câu hỏi chỉ cần một lời đáp.
async fn ask_one(around: &Around, question: Question) -> Result<(String, bool)> {
    match ask(around, question).await? {
        Answer::Text(mut answers, keep) if !answers.is_empty() => Ok((answers.remove(0), keep)),
        _ => Err(stopped()),
    }
}

enum Step {
    In,
    /// Chưa vào được; những cách máy chủ còn cho thử, và cách vừa rồi có đúng không.
    More(MethodSet, bool),
}

impl From<AuthResult> for Step {
    fn from(result: AuthResult) -> Step {
        match result {
            AuthResult::Success => Step::In,
            AuthResult::Failure { remaining_methods, partial_success } => Step::More(remaining_methods, partial_success),
        }
    }
}

struct SignIn<'a> {
    handle: &'a mut client::Handle<Client>,
    server: &'a Server,
    around: &'a Around,
    user: String,
    methods: MethodSet,
}

async fn sign_in(handle: &mut client::Handle<Client>, server: &Server, around: &Around) -> Result<()> {
    let user = if server.user.is_empty() {
        let question = Question::Prompts { title: server.address(), text: String::new(), prompts: vec![(tr("User name", "Tên đăng nhập").into(), true)] };
        ask_one(around, question).await?.0
    } else {
        server.user.clone()
    };
    let methods = match Step::from(handle.authenticate_none(user.clone()).await?) {
        Step::In => return Ok(()),
        Step::More(methods, _) => methods,
    };
    let mut work = SignIn { handle, server, around, user, methods };
    // Máy chủ có thể đòi hai lớp: khoá đúng rồi vẫn phải qua thêm một cách nữa.
    for _ in 0..3 {
        match work.round().await? {
            Some(true) => return Ok(()),
            Some(false) => {}
            None => break,
        }
    }
    bail!("{}", tr("The server did not accept the sign-in.", "Máy chủ không chấp nhận đăng nhập."))
}

impl SignIn<'_> {
    fn allows(&self, kind: MethodKind) -> bool {
        self.methods.contains(&kind)
    }

    /// `Some(true)`: đã vào. `Some(false)`: qua được một lớp. `None`: hết cách.
    async fn round(&mut self) -> Result<Option<bool>> {
        if self.allows(MethodKind::PublicKey) {
            if let Some(done) = self.with_key().await? {
                return Ok(Some(done));
            }
            if self.server.agent {
                if let Some(done) = self.with_agent().await {
                    return Ok(Some(done));
                }
            }
        }
        if self.allows(MethodKind::KeyboardInteractive) && !self.allows(MethodKind::Password) {
            return self.with_questions().await;
        }
        if self.allows(MethodKind::Password) {
            return self.with_password().await;
        }
        if self.handle.is_closed() {
            bail!("{}", tr("The server closed the connection.", "Máy chủ đã ngắt kết nối."));
        }
        Ok(None)
    }

    /// Ghi nhận kết quả của một lần thử.
    fn note(&mut self, step: Step) -> Option<bool> {
        match step {
            Step::In => Some(true),
            Step::More(methods, partial) => {
                if !methods.is_empty() {
                    self.methods = methods;
                }
                partial.then_some(false)
            }
        }
    }

    async fn rsa_hash(&self) -> Option<HashAlg> {
        match self.handle.best_supported_rsa_hash().await {
            Ok(Some(hash)) => hash,
            // Máy chủ không nói: đoán SHA-2, trừ thiết bị cũ.
            _ => (!self.server.old).then_some(HashAlg::Sha256),
        }
    }

    async fn with_key(&mut self) -> Result<Option<bool>> {
        let Some(path) = self.server.key.clone() else { return Ok(None) };
        let (key, learned) = self.load(&path).await?;
        let hash = if key.algorithm().is_rsa() { self.rsa_hash().await } else { None };
        let step = self.handle.authenticate_publickey(self.user.clone(), PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await?;
        let result = self.note(step.into());
        if let (Some(_), Some(passphrase)) = (result, learned) {
            self.around.asker.learned(&self.server.id, Secret::Passphrase(passphrase));
        }
        Ok(result)
    }

    /// Đọc file khoá (OpenSSH, PEM, hay .ppk của PuTTY), hỏi cụm mật khẩu nếu cần.
    async fn load(&self, path: &PathBuf) -> Result<(PrivateKey, Option<String>)> {
        let text = std::fs::read_to_string(path).with_context(|| path.display().to_string())?;
        let read = |passphrase: Option<String>| {
            let text = text.clone();
            // Mở khoá có mật khẩu cố ý chậm, không để nó chặn luồng mạng.
            async move { tokio::task::spawn_blocking(move || russh::keys::decode_secret_key(&text, passphrase.as_deref())).await }
        };
        let first = match read(None).await? {
            Ok(key) if !key.is_encrypted() => return Ok((key, None)),
            Ok(_) => None,
            Err(error) => Some(error),
        };
        let sealed = text.contains("ENCRYPTED") || text.contains("bcrypt") || text.lines().any(|l| l.starts_with("Encryption:") && !l.ends_with("none")) || text.contains("OPENSSH PRIVATE KEY");
        if let Some(error) = first.filter(|_| !sealed) {
            return Err(error).with_context(|| format!("{} {}", tr("This key file cannot be read:", "Không đọc được file khoá:"), path.display()));
        }
        if !self.server.passphrase.is_empty() {
            if let Ok(key) = read(Some(self.server.passphrase.clone())).await? {
                return Ok((key, None));
            }
        }
        for attempt in 0..TRIES {
            let (passphrase, keep) = ask_one(self.around, Question::Passphrase { file: path.clone(), again: attempt > 0 }).await?;
            if let Ok(key) = read(Some(passphrase.clone())).await? {
                return Ok((key, keep.then_some(passphrase)));
            }
        }
        bail!("{}", tr("Wrong passphrase for the key.", "Sai cụm mật khẩu của khoá."))
    }

    /// Thử các khoá trong Pageant và ssh-agent. Không có chương trình nào đang chạy thì thôi, không phải lỗi.
    async fn with_agent(&mut self) -> Option<bool> {
        #[cfg(windows)]
        {
            if let Ok(agent) = AgentClient::connect_pageant().await {
                if let Some(done) = self.try_agent(agent.dynamic()).await {
                    return Some(done);
                }
            }
            if let Ok(Ok(agent)) = tokio::time::timeout(Duration::from_secs(2), AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent")).await {
                return self.try_agent(agent.dynamic()).await;
            }
        }
        #[cfg(unix)]
        if let Ok(agent) = AgentClient::connect_env().await {
            return self.try_agent(agent.dynamic()).await;
        }
        None
    }

    async fn try_agent(&mut self, mut agent: AgentClient<Box<dyn AgentStream + Send + Unpin>>) -> Option<bool> {
        let identities = agent.request_identities().await.ok()?;
        // Mỗi khoá là một lần thử, mà máy chủ thường chỉ cho năm sáu lần.
        for identity in identities.into_iter().take(5) {
            let AgentIdentity::PublicKey { key, .. } = identity else { continue };
            let hash = if key.algorithm().is_rsa() { self.rsa_hash().await } else { None };
            let step = self.handle.authenticate_publickey_with(self.user.clone(), key, hash, &mut agent).await.ok()?;
            if let Some(done) = self.note(step.into()) {
                return Some(done);
            }
        }
        None
    }

    async fn with_password(&mut self) -> Result<Option<bool>> {
        if !self.server.password.is_empty() {
            let step = self.handle.authenticate_password(self.user.clone(), self.server.password.clone()).await?;
            if let Some(done) = self.note(step.into()) {
                return Ok(Some(done));
            }
        }
        for attempt in 0..TRIES {
            if self.handle.is_closed() {
                break;
            }
            let (who, place) = (format!("{}@{}", self.user, self.server.host), self.server.place(&self.user));
            let again = attempt > 0 || !self.server.password.is_empty();
            let (password, keep) = ask_one(self.around, Question::Password { who, place, again }).await?;
            let step = self.handle.authenticate_password(self.user.clone(), password.clone()).await?;
            if let Some(done) = self.note(step.into()) {
                if keep {
                    self.around.asker.learned(&self.server.id, Secret::Password(password));
                }
                return Ok(Some(done));
            }
        }
        Ok(None)
    }

    /// Máy chủ tự hỏi: mật khẩu, mã xác thực hai lớp…
    async fn with_questions(&mut self) -> Result<Option<bool>> {
        let mut saved = (!self.server.password.is_empty()).then(|| self.server.password.clone());
        for _ in 0..TRIES {
            let mut reply = self.handle.authenticate_keyboard_interactive_start(self.user.clone(), None).await?;
            loop {
                match reply {
                    KeyboardInteractiveAuthResponse::Success => return Ok(Some(true)),
                    KeyboardInteractiveAuthResponse::Failure { remaining_methods, partial_success } => {
                        if let Some(done) = self.note(Step::More(remaining_methods, partial_success)) {
                            return Ok(Some(done));
                        }
                        break;
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                        let is_password = prompts.len() == 1 && !prompts[0].echo && prompts[0].prompt.to_lowercase().contains("password");
                        let answers = if prompts.is_empty() {
                            Vec::new()
                        } else if let Some(password) = saved.take().filter(|_| is_password) {
                            vec![password]
                        } else {
                            let title = if name.trim().is_empty() { self.server.address() } else { name };
                            let prompts: Vec<(String, bool)> = prompts.into_iter().map(|p| (p.prompt, p.echo)).collect();
                            let count = prompts.len();
                            match ask(self.around, Question::Prompts { title, text: instructions, prompts }).await? {
                                Answer::Text(mut answers, _) => {
                                    answers.resize(count, String::new());
                                    answers
                                }
                                _ => return Err(stopped()),
                            }
                        };
                        reply = self.handle.authenticate_keyboard_interactive_respond(answers).await?;
                    }
                }
            }
        }
        Ok(None)
    }
}

/// Mở các cổng chuyển tiếp; chỉ nghe trên chính máy này. Bỏ tay cầm là đóng hết.
pub struct Tunnels(Vec<tokio::task::JoinHandle<()>>);

impl Drop for Tunnels {
    fn drop(&mut self) {
        self.0.iter().for_each(|t| t.abort());
    }
}

pub async fn open_tunnels(linked: &Arc<Linked>, forwards: &[Forward]) -> (Tunnels, Vec<String>) {
    let (mut tunnels, mut errors) = (Vec::new(), Vec::new());
    for forward in forwards {
        let listener = match TcpListener::bind((Ipv4Addr::LOCALHOST, forward.port)).await {
            Ok(listener) => listener,
            Err(error) => {
                errors.push(format!("{} {}: {error}", tr("Could not open port", "Không mở được cổng"), forward.port));
                continue;
            }
        };
        let (linked, forward) = (linked.clone(), forward.clone());
        tunnels.push(tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (linked, forward) = (linked.clone(), forward.clone());
                tokio::spawn(async move {
                    let _ = carry(stream, &linked, &forward).await;
                });
            }
        }));
    }
    (Tunnels(tunnels), errors)
}

async fn carry(mut stream: TcpStream, linked: &Linked, forward: &Forward) -> Result<()> {
    let proxy = forward.host.is_empty();
    let (host, port) = if proxy { tokio::time::timeout(WAIT, socks(&mut stream)).await?? } else { (forward.host.clone(), forward.to) };
    let channel = linked.handle.channel_open_direct_tcpip(host, port.into(), "127.0.0.1", 0).await;
    if proxy {
        // 0: được, 5: bị từ chối.
        stream.write_all(&[5, if channel.is_ok() { 0 } else { 5 }, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    }
    tokio::io::copy_bidirectional(&mut stream, &mut channel?.into_stream()).await?;
    Ok(())
}

/// Phần bắt tay của SOCKS5: chỉ lệnh nối, không mật khẩu (cổng chỉ nghe trên máy này).
async fn socks(stream: &mut TcpStream) -> Result<(String, u16)> {
    let mut head = [0; 2];
    stream.read_exact(&mut head).await?;
    if head[0] != 5 {
        bail!("SOCKS");
    }
    let mut ways = vec![0; head[1].into()];
    stream.read_exact(&mut ways).await?;
    stream.write_all(&[5, 0]).await?;
    let mut request = [0; 4];
    stream.read_exact(&mut request).await?;
    if request[1] != 1 {
        stream.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        bail!("SOCKS");
    }
    let host = match request[3] {
        1 => {
            let mut ip = [0; 4];
            stream.read_exact(&mut ip).await?;
            Ipv4Addr::from(ip).to_string()
        }
        4 => {
            let mut ip = [0; 16];
            stream.read_exact(&mut ip).await?;
            std::net::Ipv6Addr::from(ip).to_string()
        }
        3 => {
            let mut name = vec![0; stream.read_u8().await?.into()];
            stream.read_exact(&mut name).await?;
            String::from_utf8(name)?
        }
        _ => bail!("SOCKS"),
    };
    Ok((host, stream.read_u16().await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_bad_line_does_not_hide_the_known_keys() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("known_hosts");
        let key = PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap().public_key().clone();
        let (kind, text) = write(&key).unwrap();
        let good = format!("may.vn {kind} {text}\n");
        for bad in [&b"may.vn sk-la AAAAkhong\n"[..], b"khac.vn ssh-rsa \xff\xfe\n"] {
            std::fs::write(&file, [bad, good.as_bytes(), b"# het"].concat()).unwrap();
            assert_eq!(known_to_openssh(&file, "may.vn", 22), [(kind.clone(), text.clone())]);
        }
        assert!(known_to_openssh(&file, "la.vn", 22).is_empty());
        assert!(known_to_openssh(&folder.path().join("none"), "may.vn", 22).is_empty());
    }
}
