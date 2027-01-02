//! Cổng điều khiển của OpenVPN: hiểu từng dòng nó báo, và viết câu trả lời.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

use crate::plan::{Answer, Question};

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    State { name: String, detail: String, local: String, remote: String },
    Bytes { received: u64, sent: u64 },
    Ask(Wanted),
    /// Sai tên, sai mật khẩu.
    Refused { key: bool },
    Hold,
    Log(String),
    /// Các thiết lập máy chủ gửi xuống.
    Pushed(Vec<String>),
    Fatal(String),
    Other,
}

/// Thứ OpenVPN đang cần, kèm cách viết câu trả lời.
#[derive(Clone, Debug, PartialEq)]
pub enum Wanted {
    Login { code: Option<Question> },
    /// Máy chủ hỏi thêm mã sau khi đã nhận mật khẩu.
    Challenge { user: String, state: String, question: Question },
    KeyPassword,
}

fn decode(text: &str) -> String {
    STANDARD.decode(text).ok().map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default()
}

pub fn parse(line: &str) -> Event {
    let Some((kind, rest)) = line.strip_prefix('>').and_then(|l| l.split_once(':')) else { return Event::Other };
    match kind {
        "HOLD" => Event::Hold,
        "FATAL" => Event::Fatal(rest.to_owned()),
        "BYTECOUNT" => {
            let mut numbers = rest.split(',').map(|n| n.trim().parse().unwrap_or(0));
            Event::Bytes { received: numbers.next().unwrap_or(0), sent: numbers.next().unwrap_or(0) }
        }
        "STATE" => {
            let parts: Vec<&str> = rest.split(',').collect();
            let part = |i: usize| parts.get(i).copied().unwrap_or_default().to_owned();
            Event::State { name: part(1), detail: part(2), local: if part(3).is_empty() { part(8) } else { part(3) }, remote: part(4) }
        }
        "LOG" => {
            // Giờ, mức, rồi tới chữ.
            let text = rest.splitn(3, ',').nth(2).unwrap_or_default();
            match text.split_once("PUSH: Received control message: 'PUSH_REPLY,") {
                Some((_, options)) => Event::Pushed(options.trim_end_matches('\'').split(',').map(str::to_owned).collect()),
                None => Event::Log(text.to_owned()),
            }
        }
        "PASSWORD" => password(rest),
        _ => Event::Other,
    }
}

fn password(rest: &str) -> Event {
    if let Some(failed) = rest.strip_prefix("Verification Failed: ") {
        // "CRV1:cờ:trạng thái:tên:câu hỏi" nằm sau tên loại mật khẩu.
        let challenge = failed.split_once("['CRV1:").and_then(|(_, c)| c.strip_suffix("']"));
        if let Some(parts) = challenge.map(|c| c.splitn(4, ':').collect::<Vec<_>>()).filter(|p| p.len() == 4) {
            let shown = parts[0].split(',').any(|f| f == "E");
            return Event::Ask(Wanted::Challenge { user: decode(parts[2]), state: parts[1].to_owned(), question: Question::Code { text: parts[3].to_owned(), shown } });
        }
        return Event::Refused { key: failed.contains("Private Key") };
    }
    if rest.contains("'Private Key'") {
        return Event::Ask(Wanted::KeyPassword);
    }
    if rest.contains("Need 'Auth'") {
        let code = rest.split_once(" SC:").and_then(|(_, c)| c.split_once(',')).map(|(flag, text)| Question::Code { text: text.to_owned(), shown: flag.parse::<u32>().unwrap_or(0) & 1 == 1 });
        return Event::Ask(Wanted::Login { code });
    }
    Event::Other
}

/// Chữ trong nháy kép của một lệnh. Xuống dòng sẽ thành lệnh khác nên không được có.
fn quoted(text: &str) -> String {
    let text: String = text.chars().filter(|c| !matches!(c, '\r' | '\n' | '\0')).collect();
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Các dòng lệnh trả lời `wanted`.
pub fn reply(wanted: &Wanted, user: &str, password: &str, answer: &Answer) -> Vec<String> {
    let login = |user: &str, password: &str| vec![format!("username \"Auth\" {}", quoted(user)), format!("password \"Auth\" {}", quoted(password))];
    match (wanted, answer) {
        (Wanted::KeyPassword, Answer::KeyPassword(text)) => vec![format!("password \"Private Key\" {}", quoted(text))],
        (Wanted::Challenge { user, state, .. }, Answer::Code(code)) => login(user, &format!("CRV1::{state}::{code}")),
        (Wanted::Login { code: Some(_) }, Answer::Code(code)) => login(user, &format!("SCRV1:{}:{}", STANDARD.encode(password), STANDARD.encode(code))),
        (Wanted::Login { code: None }, Answer::Login { user, password }) => login(user, password),
        _ => Vec::new(),
    }
}

/// Máy chủ tên miền trong các thiết lập gửi xuống, cả kiểu cũ và kiểu mới.
pub fn name_servers(pushed: &[String]) -> Vec<std::net::IpAddr> {
    let mut found = Vec::new();
    for option in pushed {
        let words: Vec<&str> = option.split_whitespace().collect();
        let addresses: &[&str] = match words.as_slice() {
            ["dhcp-option", "DNS" | "DNS6", rest @ ..] => rest,
            ["dns", "server", _, "address", rest @ ..] => rest,
            _ => &[],
        };
        for address in addresses {
            let bare = address.trim_start_matches('[').split(']').next().unwrap_or_default();
            let address = bare.parse().ok().or_else(|| bare.split(':').next()?.parse().ok());
            found.extend(address.filter(|a| !found.contains(a)));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_understood() {
        assert_eq!(parse(">STATE:1700000000,CONNECTED,SUCCESS,10.8.8.3,45.1.2.3,1194,,"), Event::State { name: "CONNECTED".into(), detail: "SUCCESS".into(), local: "10.8.8.3".into(), remote: "45.1.2.3".into() });
        assert_eq!(parse(">STATE:1700000000,RECONNECTING,ping-restart,,,,,"), Event::State { name: "RECONNECTING".into(), detail: "ping-restart".into(), local: String::new(), remote: String::new() });
        assert_eq!(parse(">BYTECOUNT:12,34"), Event::Bytes { received: 12, sent: 34 });
        assert_eq!(parse(">LOG:1,I,a, b"), Event::Log("a, b".into()));
        assert_eq!(parse(">HOLD:Waiting for hold release:0"), Event::Hold);
        assert_eq!(parse("SUCCESS: x"), Event::Other);
        assert_eq!(parse(">PASSWORD:Verification Failed: 'Auth'"), Event::Refused { key: false });
        assert_eq!(parse(">PASSWORD:Need 'Private Key' password"), Event::Ask(Wanted::KeyPassword));
    }

    #[test]
    fn name_servers_are_found() {
        let Event::Pushed(pushed) = parse(">LOG:1,,PUSH: Received control message: 'PUSH_REPLY,dhcp-option DNS 162.252.172.57,dhcp-option DNS 149.154.159.92,dns server 1 address 1.1.1.1:53 [2606::1]:53,route-gateway 10.8.8.1'") else { panic!() };
        let found: Vec<String> = name_servers(&pushed).iter().map(|a| a.to_string()).collect();
        assert_eq!(found, ["162.252.172.57", "149.154.159.92", "1.1.1.1", "2606::1"]);
    }

    #[test]
    fn questions_and_answers() {
        let plain = Wanted::Login { code: None };
        assert_eq!(parse(">PASSWORD:Need 'Auth' username/password"), Event::Ask(plain.clone()));
        let answer = Answer::Login { user: "a\"b".into(), password: "x\\y\nkill".into() };
        assert_eq!(reply(&plain, "", "", &answer), ["username \"Auth\" \"a\\\"b\"", "password \"Auth\" \"x\\\\ykill\""]);

        let Event::Ask(code) = parse(">PASSWORD:Need 'Auth' username/password SC:1,Nhập mã, 6 số") else { panic!() };
        assert_eq!(code, Wanted::Login { code: Some(Question::Code { text: "Nhập mã, 6 số".into(), shown: true }) });
        assert_eq!(reply(&code, "u", "pw", &Answer::Code("123".into()))[1], "password \"Auth\" \"SCRV1:cHc=:MTIz\"");

        let Event::Ask(more) = parse(">PASSWORD:Verification Failed: 'Auth' ['CRV1:R,E:Om01u7Fh4LrGBS7uh0SWmzwabUiGiW6l:Y3Ix:Please enter token PIN']") else { panic!() };
        assert_eq!(reply(&more, "", "", &Answer::Code("8675309".into())), ["username \"Auth\" \"cr1\"", "password \"Auth\" \"CRV1::Om01u7Fh4LrGBS7uh0SWmzwabUiGiW6l::8675309\""]);
        assert!(reply(&more, "", "", &Answer::KeyPassword("x".into())).is_empty());
    }
}
