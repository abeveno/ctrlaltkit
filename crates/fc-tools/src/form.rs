//! Các ô nhập của công cụ, để cửa sổ và dòng lệnh dùng chung.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use fc_capture::tr;

#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// Giá trị lưu lại và chữ hiện ra.
    Choice(Vec<(String, String)>),
    /// Chọn nhiều mục; lưu mỗi mục một dòng.
    Many(Vec<String>),
    Number { min: f64, max: f64, step: f64, unit: &'static str },
    /// Chữ gợi ý khi ô còn trống.
    Text(&'static str),
    Lines,
    Password,
    Switch,
    File(&'static [&'static str]),
    Folder,
    /// Ô chọn vị trí theo lưới 3x3, lưu số 0..=8.
    Grid,
    /// Vùng tô trên ảnh; xem `retouch::parse_mask`.
    Mask,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub input: Input,
    pub default: String,
    /// Chỉ hiện khi ô `.0` đang có một trong các giá trị `.1`.
    pub when: Option<(&'static str, &'static [&'static str])>,
    /// Không nhớ cho lần sau (mật khẩu, nội dung riêng của file).
    pub transient: bool,
}

impl Field {
    pub fn new(key: &'static str, label: &'static str, input: Input, default: impl ToString) -> Field {
        let transient = input == Input::Password;
        Field { key, label, input, default: default.to_string(), when: None, transient }
    }

    pub fn choice(key: &'static str, label: &'static str, options: &[(&str, &str)], default: &str) -> Field {
        Field::new(key, label, Input::Choice(options.iter().map(|(v, l)| (v.to_string(), l.to_string())).collect()), default)
    }

    pub fn number(key: &'static str, label: &'static str, range: (f64, f64, f64), unit: &'static str, default: f64) -> Field {
        Field::new(key, label, Input::Number { min: range.0, max: range.1, step: range.2, unit }, default)
    }

    pub fn switch(key: &'static str, label: &'static str, default: bool) -> Field {
        Field::new(key, label, Input::Switch, default)
    }

    pub fn when(mut self, key: &'static str, values: &'static [&'static str]) -> Field {
        self.when = Some((key, values));
        self
    }

    pub fn transient(mut self) -> Field {
        self.transient = true;
        self
    }

    pub fn is_visible(&self, values: &Values) -> bool {
        self.when.is_none_or(|(key, wanted)| wanted.contains(&values.text(key)))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Values(pub BTreeMap<String, String>);

impl Values {
    pub fn defaults(fields: &[Field]) -> Values {
        Values(fields.iter().map(|f| (f.key.to_owned(), f.default.clone())).collect())
    }

    /// Đặt giá trị người dùng đưa vào; báo lỗi nếu không hợp với ô.
    pub fn set(&mut self, fields: &[Field], key: &str, value: &str) -> Result<()> {
        let field = fields.iter().find(|f| f.key == key).with_context(|| {
            format!("{} \"{key}\" ({})", tr("Unknown option", "Không có tuỳ chọn"), fields.iter().map(|f| f.key).collect::<Vec<_>>().join(", "))
        })?;
        let valid = match &field.input {
            Input::Choice(options) => options.iter().any(|(v, _)| v == value),
            Input::Many(options) => value.lines().all(|v| options.iter().any(|o| o == v)),
            Input::Number { min, max, .. } => value.parse::<f64>().is_ok_and(|v| (*min..=*max).contains(&v)),
            Input::Switch => matches!(value, "true" | "false"),
            Input::Grid => value.parse::<usize>().is_ok_and(|v| v < 9),
            _ => true,
        };
        if !valid {
            let hint = match &field.input {
                Input::Choice(options) => options.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>().join(", "),
                Input::Many(options) => options.join(", "),
                Input::Number { min, max, .. } => format!("{min} - {max}"),
                Input::Switch => "true, false".into(),
                _ => "0 - 8".into(),
            };
            bail!("{key}: {} ({hint})", tr("invalid value", "giá trị không hợp lệ"));
        }
        self.0.insert(key.to_owned(), value.to_owned());
        Ok(())
    }

    pub fn text(&self, key: &str) -> &str {
        self.0.get(key).map_or("", String::as_str)
    }

    pub fn is(&self, key: &str, value: &str) -> bool {
        self.text(key) == value
    }

    pub fn number(&self, key: &str) -> f64 {
        self.text(key).trim().parse().unwrap_or(0.0)
    }

    pub fn on(&self, key: &str) -> bool {
        self.is(key, "true")
    }

    pub fn list(&self, key: &str) -> Vec<&str> {
        self.text(key).lines().filter(|l| !l.is_empty()).collect()
    }

    pub fn path(&self, key: &str) -> Option<PathBuf> {
        let text = self.text(key).trim().trim_matches('"');
        (!text.is_empty()).then(|| PathBuf::from(text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_checked() {
        let fields = [
            Field::choice("mode", "", &[("a", "A"), ("b", "B")], "a"),
            Field::number("size", "", (1.0, 10.0, 1.0), "", 5.0).when("mode", &["b"]),
        ];
        let mut values = Values::defaults(&fields);
        assert!(!fields[1].is_visible(&values));
        values.set(&fields, "mode", "b").unwrap();
        assert!(fields[1].is_visible(&values));
        assert!(values.set(&fields, "mode", "c").is_err());
        assert!(values.set(&fields, "size", "11").is_err());
        assert!(values.set(&fields, "nope", "1").is_err());
        assert_eq!(values.number("size"), 5.0);
    }
}
