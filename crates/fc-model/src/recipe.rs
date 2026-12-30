//! Quy trình: vài công cụ nối nhau, chạy một lần cho cả loạt file.

use std::collections::BTreeMap;

use crate::lang::tr;
use crate::tools::{self, Selection, Tool};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    /// Mã công cụ.
    pub tool: String,
    /// Chỉ cần ghi lựa chọn khác mặc định.
    pub options: BTreeMap<String, String>,
}

impl Step {
    pub fn new(tool: &str, options: &[(&str, &str)]) -> Step {
        Step { tool: tool.to_owned(), options: options.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() }
    }

    pub fn tool(&self) -> Option<&'static Tool> {
        tools::find(&self.tool)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Recipe {
    /// Quy trình mẫu mang tên tiếng Anh cho tới khi người dùng đặt tên khác; xem `title`.
    pub name: String,
    pub steps: Vec<Step>,
}

impl Recipe {
    pub fn samples() -> Vec<Recipe> {
        let recipe = |name: &str, steps: &[(&str, &[(&str, &str)])]| Recipe { name: name.to_owned(), steps: steps.iter().map(|(tool, options)| Step::new(tool, options)).collect() };
        vec![
            recipe(
                "Product picture",
                &[
                    ("remove-background", &[("background", "white")]),
                    // Cắt vào giữa dễ mất một phần sản phẩm; thêm viền trắng thì liền với nền vừa thay.
                    ("crop-ratio", &[("ratio", "1:1"), ("mode", "white")]),
                    ("add-logo", &[]),
                    ("compress-image", &[("size", "200")]),
                ],
            ),
            recipe("Vertical video", &[("cut-silence", &[]), ("vertical", &[]), ("burn-subtitles", &[("source", "speech"), ("size", "large"), ("line", "30"), ("margin", "18")]), ("loudness", &[])]),
        ]
    }

    /// Tên hiện ra: quy trình mẫu theo ngôn ngữ của ứng dụng.
    pub fn title(&self) -> &str {
        match self.name.as_str() {
            "Product picture" => tr("Product picture", "Ảnh sản phẩm"),
            "Vertical video" => tr("Vertical video", "Video dọc"),
            name => name,
        }
    }

    /// Bước đầu tiên không nhận được thứ mà các bước trước đưa cho.
    pub fn broken_step(&self) -> Option<usize> {
        let mut flow: Option<Vec<&'static str>> = None;
        for (index, step) in self.steps.iter().enumerate() {
            let Some(tool) = step.tool() else { return Some(index) };
            match tool.passes(flow.as_deref()) {
                Some(next) => flow = Some(next),
                None => return Some(index),
            }
        }
        None
    }

    /// Các công cụ thêm được vào cuối.
    pub fn next_tools(&self) -> Vec<&'static Tool> {
        let mut flow: Option<Vec<&'static str>> = None;
        for step in &self.steps {
            match step.tool().and_then(|t| t.passes(flow.as_deref())) {
                Some(next) => flow = Some(next),
                None => return Vec::new(),
            }
        }
        tools::available().filter(|t| t.passes(flow.as_deref()).is_some()).collect()
    }

    pub fn works_with(&self, extension: &str) -> bool {
        let mut steps = self.steps.iter();
        let Some(first) = steps.next().and_then(Step::tool).filter(|t| t.accepts_extension(extension)) else { return false };
        let mut flow = first.results(extension);
        // Loại file cho ra kết quả mà bước sau không nhận thì không đưa vào được từ đầu.
        steps.all(|step| {
            let next = step.tool().and_then(|t| t.passes(Some(&flow)));
            flow = next.clone().unwrap_or_default();
            next.is_some()
        })
    }

    /// Các loại file đưa vào được.
    pub fn inputs(&self) -> Vec<&'static str> {
        let Some(first) = self.steps.first().and_then(Step::tool) else { return Vec::new() };
        first.extensions().filter(|e| self.works_with(e)).collect()
    }

    pub fn accepts(&self, selection: &Selection) -> bool {
        selection.files > 0 && selection.folders == 0 && selection.extensions.iter().all(|e| self.works_with(e))
    }
}

/// Tên gõ tay, không phân biệt hoa thường; quy trình mẫu gọi bằng tên nào cũng được.
pub fn find<'a>(recipes: &'a [Recipe], typed: &str) -> Option<&'a Recipe> {
    let wanted = typed.trim().to_lowercase();
    let exact = recipes.iter().find(|r| r.name == typed);
    exact.or_else(|| recipes.iter().find(|r| r.title().to_lowercase() == wanted || r.name.to_lowercase() == wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recipe(tools: &[&str]) -> Recipe {
        Recipe { name: "x".into(), steps: tools.iter().map(|t| Step::new(t, &[])).collect() }
    }

    #[test]
    fn samples_hold_together() {
        for sample in Recipe::samples() {
            assert_eq!(sample.broken_step(), None, "{}", sample.name);
            assert!(!sample.inputs().is_empty());
        }
        let samples = Recipe::samples();
        assert!(samples[0].works_with("heic") && samples[0].works_with("png") && !samples[0].works_with("mp4"));
        assert!(samples[1].works_with("mov") && !samples[1].works_with("mp3"));
        assert_eq!(find(&samples, "vertical VIDEO").unwrap().name, "Vertical video");
        assert!(find(&samples, "nope").is_none());
    }

    #[test]
    fn steps_follow_each_other() {
        // Tiếng tách ra rồi thì chỉ còn làm được việc của âm thanh.
        assert_eq!(recipe(&["extract-audio", "denoise", "loudness"]).broken_step(), None);
        assert_eq!(recipe(&["extract-audio", "vertical"]).broken_step(), Some(1));
        assert_eq!(recipe(&["crop-ratio", "loudness"]).broken_step(), Some(1));
        assert_eq!(recipe(&["crop-ratio", "nope"]).broken_step(), Some(1));
        // Kết quả là chữ hoặc nhiều file rời thì chỉ đứng cuối được.
        assert_eq!(recipe(&["cut-silence", "subtitles"]).broken_step(), None);
        assert_eq!(recipe(&["subtitles", "cut-silence"]).broken_step(), Some(1));
        // Việc hỏi riêng từng file hay cần nhiều file thì không đưa vào quy trình được.
        for tool in ["erase-object", "pdf-merge", "send-zalo", "compare", "duplicates"] {
            assert_eq!(recipe(&[tool]).broken_step(), Some(0), "{tool}");
        }
        let after = |tools: &[&str]| recipe(tools).next_tools().iter().map(|t| t.id).collect::<Vec<_>>();
        assert!(after(&[]).contains(&"crop-ratio") && after(&[]).contains(&"pdf-compress") && !after(&[]).contains(&"qr"));
        assert!(after(&["vertical"]).contains(&"burn-subtitles") && !after(&["vertical"]).contains(&"add-logo"));
        assert!(after(&["thumbnails"]).is_empty());
        // Ảnh nào sau bước đầu cũng thành JPG, PNG hoặc WebP nên gỡ được EXIF, còn ngay từ đầu thì không.
        assert!(recipe(&["crop-ratio", "strip-metadata"]).works_with("heic") && !recipe(&["strip-metadata"]).works_with("heic"));
        assert!(!recipe(&["cut-silence", "vertical"]).works_with("mp3"));
        assert!(!recipe(&[]).accepts(&Selection::of(&["a.png"])));
        assert!(!recipe(&["crop-ratio"]).accepts(&Selection::of(&["a.png", "b.mp4"])));
    }
}
