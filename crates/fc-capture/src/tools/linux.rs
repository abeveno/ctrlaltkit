//! Trên Linux chỉ có phần chụp qua cổng của hệ thống; ở đây giữ những gì phần khác của ứng dụng dùng tới.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use fc_model::programs;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedValue, Value};

pub use crate::color::{COLOR_FORMATS, format_color};
use crate::tr;

/// Thông báo ngắn của hệ thống.
pub fn toast(text: &str, milliseconds: u64) {
    let show = || -> zbus::Result<()> {
        let hints: HashMap<&str, Value> = HashMap::new();
        // Nội dung thông báo được hiểu là HTML đơn giản.
        let text = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
        let body = ("Ctrl-Alt-Kit", 0u32, "ctrl-alt-kit", "Ctrl-Alt-Kit", text, Vec::<&str>::new(), hints, milliseconds as i32);
        Connection::session()?.call_method(Some("org.freedesktop.Notifications"), "/org/freedesktop/Notifications", Some("org.freedesktop.Notifications"), "Notify", &body)?;
        Ok(())
    };
    let _ = show();
}

/// Wayland không cho ứng dụng tự đọc màn hình. Nhờ hộp chụp của KDE hay GNOME, người dùng chọn vùng ở đó.
/// Trả về `None` nếu người dùng thôi.
pub fn capture() -> Result<Option<PathBuf>> {
    const PORTAL: &str = "org.freedesktop.portal.Desktop";
    let failed = || tr("The system could not take a screenshot.", "Hệ thống không chụp được màn hình.");
    let connection = Connection::session().context(failed())?;
    let token = format!("ctrlaltkit{}", std::process::id());
    let own = connection.unique_name().context("no name on the bus")?.trim_start_matches(':').replace('.', "_");
    // Phải nghe câu trả lời trước khi hỏi, kẻo lỡ mất.
    let request = Proxy::new(&connection, PORTAL, format!("/org/freedesktop/portal/desktop/request/{own}/{token}"), "org.freedesktop.portal.Request")?;
    let mut answers = request.receive_signal("Response")?;
    let options = HashMap::from([("handle_token", Value::from(token.as_str())), ("interactive", Value::from(true))]);
    connection.call_method(Some(PORTAL), "/org/freedesktop/portal/desktop", Some("org.freedesktop.portal.Screenshot"), "Screenshot", &("", options)).context(failed())?;
    let answer = answers.next().context(failed())?;
    let (code, mut results): (u32, HashMap<String, OwnedValue>) = answer.body().deserialize()?;
    match code {
        0 => {}
        1 => return Ok(None),
        _ => bail!(failed()),
    }
    let uri = String::try_from(results.remove("uri").context(failed())?)?;
    Ok(Some(programs::path_of_uri(&uri).context(failed())?))
}
