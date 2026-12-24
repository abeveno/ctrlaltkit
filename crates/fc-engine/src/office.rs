//! Chuyển tài liệu Office sang PDF bằng chính Microsoft Office (COM, gọi muộn qua IDispatch).

use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use windows::Win32::Foundation::{RPC_E_CALL_REJECTED, RPC_E_SERVERCALL_RETRYLATER};
use windows::Win32::Globalization::LOCALE_USER_DEFAULT;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromProgID, CoCreateInstance, DISPATCH_FLAGS, DISPATCH_METHOD,
    DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO, IDispatch,
};
use windows::Win32::System::Ole::{DISPID_PROPERTYPUT, GetActiveObject};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{BSTR, GUID, HSTRING, Interface, PCWSTR};

use crate::error::JobError;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeApp {
    Word,
    Excel,
    PowerPoint,
}

impl OfficeApp {
    pub fn for_extension(extension: &str) -> Option<Self> {
        match extension {
            "doc" | "docx" | "odt" | "rtf" => Some(OfficeApp::Word),
            "xls" | "xlsx" | "ods" => Some(OfficeApp::Excel),
            "ppt" | "pptx" | "odp" => Some(OfficeApp::PowerPoint),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            OfficeApp::Word => "Word",
            OfficeApp::Excel => "Excel",
            OfficeApp::PowerPoint => "PowerPoint",
        }
    }
}

/// Toàn bộ chữ trong một tài liệu Word. Phải gọi trên luồng STA.
pub fn word_text(input: &Path) -> Result<String> {
    let input = std::path::absolute(input)?;
    let input = input.to_str().context("the path contains invalid characters")?;
    let application = Object::create(OfficeApp::Word)?;
    let _ = application.put("AutomationSecurity", 3.into());
    let _quit = Quit { application: &application, arguments: vec![0.into()] };
    application.put("Visible", false.into())?;
    application.put("DisplayAlerts", 0.into())?;
    let document = application.get("Documents")?.call("Open", vec![input.into(), false.into(), true.into(), false.into()])?.object()?;
    let text = document.get("Content").and_then(|content| Ok(BSTR::try_from(&content.invoke("Text", DISPATCH_PROPERTYGET, vec![])?.0)?.to_string()));
    let _ = document.call("Close", vec![0.into()]);
    // Word ngắt đoạn bằng \r, ngắt dòng bằng \x0b và đánh dấu ô bảng bằng \x07.
    Ok(text?.replace(['\r', '\u{b}', '\u{c}'], "\n").replace('\u{7}', "\t"))
}

/// Phải gọi trên luồng STA (`ComGuard::apartment`).
pub fn export_pdf(app: OfficeApp, input: &Path, output: &Path) -> Result<()> {
    let input = std::path::absolute(input)?;
    let input = input.to_str().context("the path contains invalid characters")?;
    let output = output.to_str().context("the path contains invalid characters")?;

    let application = Object::create(app)?;
    // 3 = msoAutomationSecurityForceDisable: không chạy macro trong tài liệu.
    let _ = application.put("AutomationSecurity", 3.into());

    match app {
        OfficeApp::Word => {
            let _quit = Quit { application: &application, arguments: vec![0.into()] };
            application.put("Visible", false.into())?;
            application.put("DisplayAlerts", 0.into())?;
            let documents = application.get("Documents")?;
            // Open(FileName, ConfirmConversions, ReadOnly, AddToRecentFiles)
            let document = documents
                .call("Open", vec![input.into(), false.into(), true.into(), false.into()])?
                .object()?;
            // 17 = wdExportFormatPDF
            let result = document.call("ExportAsFixedFormat", vec![output.into(), 17.into()]);
            let _ = document.call("Close", vec![0.into()]);
            result?;
        }
        OfficeApp::Excel => {
            let _quit = Quit { application: &application, arguments: vec![] };
            application.put("Visible", false.into())?;
            application.put("DisplayAlerts", false.into())?;
            let workbooks = application.get("Workbooks")?;
            // Open(Filename, UpdateLinks, ReadOnly)
            let workbook =
                workbooks.call("Open", vec![input.into(), 0.into(), true.into()])?.object()?;
            // 0 = xlTypePDF
            let result = workbook.call("ExportAsFixedFormat", vec![0.into(), output.into()]);
            let _ = workbook.call("Close", vec![false.into()]);
            result?;
        }
        OfficeApp::PowerPoint => {
            // PowerPoint chỉ có một tiến trình: không được đóng nếu người dùng đang mở bài khác.
            let presentations = application.get("Presentations")?;
            let already_open = presentations.get_i32("Count").unwrap_or(1) > 0;
            let _quit = (!already_open).then(|| Quit { application: &application, arguments: vec![] });
            // Open(FileName, ReadOnly = msoTrue, Untitled = msoFalse, WithWindow = msoFalse)
            let presentation = presentations
                .call("Open", vec![input.into(), (-1).into(), 0.into(), 0.into()])?
                .object()?;
            // 32 = ppSaveAsPDF
            let result = presentation.call("SaveAs", vec![output.into(), 32.into()]);
            let _ = presentation.call("Close", vec![]);
            result?;
        }
    }
    Ok(())
}

/// Chèn ảnh vào tài liệu đang mở (hoặc tài liệu mới) và để cửa sổ Office cho người dùng làm tiếp.
/// Phải gọi trên luồng STA.
pub fn insert_picture(app: OfficeApp, picture: &Path) -> Result<()> {
    let picture = picture.to_str().context("the path contains invalid characters")?;
    let application = match Object::running(app) {
        Some(application) => application,
        None => Object::create(app)?,
    };
    // msoTrue = -1, msoFalse = 0
    match app {
        OfficeApp::Word => {
            application.put("Visible", true.into())?;
            let documents = application.get("Documents")?;
            if documents.get_i32("Count")? == 0 {
                documents.call("Add", vec![])?;
            }
            // AddPicture(FileName, LinkToFile, SaveWithDocument)
            application.get("Selection")?.get("InlineShapes")?.call("AddPicture", vec![picture.into(), false.into(), true.into()])?;
        }
        OfficeApp::Excel => {
            application.put("Visible", true.into())?;
            let workbooks = application.get("Workbooks")?;
            if workbooks.get_i32("Count")? == 0 {
                workbooks.call("Add", vec![])?;
            }
            let cell = application.get("ActiveCell")?;
            let (left, top) = (cell.get_f64("Left")?, cell.get_f64("Top")?);
            // AddPicture(Filename, LinkToFile, SaveWithDocument, Left, Top, Width, Height); -1 là giữ cỡ gốc
            application.get("ActiveSheet")?.get("Shapes")?.call(
                "AddPicture",
                vec![picture.into(), 0.into(), (-1).into(), left.into(), top.into(), (-1).into(), (-1).into()],
            )?;
        }
        OfficeApp::PowerPoint => {
            application.put("Visible", (-1).into())?;
            let presentations = application.get("Presentations")?;
            if presentations.get_i32("Count")? == 0 {
                presentations.call("Add", vec![])?;
            }
            let presentation = application.get("ActivePresentation")?;
            let slides = presentation.get("Slides")?;
            let count = slides.get_i32("Count")?;
            // 12 = ppLayoutBlank
            let slide = slides.call("Add", vec![(count + 1).into(), 12.into()])?.object()?;
            let shape = slide
                .get("Shapes")?
                .call("AddPicture", vec![picture.into(), 0.into(), (-1).into(), 0.into(), 0.into()])?
                .object()?;
            // Thu ảnh vừa trang và đặt vào giữa.
            let setup = presentation.get("PageSetup")?;
            let (page_width, page_height) = (setup.get_f64("SlideWidth")?, setup.get_f64("SlideHeight")?);
            let (width, height) = (shape.get_f64("Width")?, shape.get_f64("Height")?);
            let scale = (page_width / width).min(page_height / height).min(1.0);
            shape.put("LockAspectRatio", (-1).into())?;
            shape.put("Width", (width * scale).into())?;
            shape.put("Left", ((page_width - width * scale) / 2.0).into())?;
            shape.put("Top", ((page_height - height * scale) / 2.0).into())?;
        }
    }
    Ok(())
}

/// Đóng Office kể cả khi có lỗi giữa chừng, để không sót tiến trình chạy ngầm.
struct Quit<'a> {
    application: &'a Object,
    arguments: Vec<VARIANT>,
}

impl Drop for Quit<'_> {
    fn drop(&mut self) {
        let _ = self.application.call("Quit", std::mem::take(&mut self.arguments));
    }
}

struct Object(IDispatch);

struct Value(VARIANT);

impl Value {
    fn object(self) -> Result<Object> {
        Ok(Object(IDispatch::try_from(&self.0)?))
    }
}

impl Object {
    fn create(app: OfficeApp) -> Result<Self> {
        let program = HSTRING::from(format!("{}.Application", app.name()));
        unsafe {
            let id = CLSIDFromProgID(&program).map_err(|_| JobError::OfficeNotInstalled(app.name()))?;
            let dispatch = CoCreateInstance(&id, None, CLSCTX_LOCAL_SERVER)
                .with_context(|| format!("cannot start Microsoft {}", app.name()))?;
            Ok(Object(dispatch))
        }
    }

    /// Bản Office người dùng đang mở.
    fn running(app: OfficeApp) -> Option<Self> {
        let program = HSTRING::from(format!("{}.Application", app.name()));
        unsafe {
            let id = CLSIDFromProgID(&program).ok()?;
            let mut object = None;
            GetActiveObject(&id, None, &mut object).ok()?;
            Some(Object(object?.cast().ok()?))
        }
    }

    fn get_f64(&self, name: &str) -> Result<f64> {
        Ok(f64::try_from(&self.invoke(name, DISPATCH_PROPERTYGET, vec![])?.0)?)
    }

    fn get(&self, name: &str) -> Result<Object> {
        self.invoke(name, DISPATCH_PROPERTYGET, vec![])?.object()
    }

    fn get_i32(&self, name: &str) -> Result<i32> {
        Ok(i32::try_from(&self.invoke(name, DISPATCH_PROPERTYGET, vec![])?.0)?)
    }

    fn put(&self, name: &str, value: VARIANT) -> Result<()> {
        self.invoke(name, DISPATCH_PROPERTYPUT, vec![value]).map(|_| ())
    }

    fn call(&self, name: &str, arguments: Vec<VARIANT>) -> Result<Value> {
        self.invoke(name, DISPATCH_METHOD, arguments)
    }

    fn invoke(&self, name: &str, flags: DISPATCH_FLAGS, mut arguments: Vec<VARIANT>) -> Result<Value> {
        // IDispatch nhận tham số theo thứ tự ngược.
        arguments.reverse();
        let wide_name = HSTRING::from(name);
        let mut id = 0;
        let mut put_id = DISPID_PROPERTYPUT;
        let is_put = flags == DISPATCH_PROPERTYPUT;

        for _ in 0..40 {
            let mut result = VARIANT::default();
            let mut exception = EXCEPINFO::default();
            let parameters = DISPPARAMS {
                rgvarg: arguments.as_mut_ptr(),
                cArgs: arguments.len() as u32,
                rgdispidNamedArgs: if is_put { &mut put_id } else { std::ptr::null_mut() },
                cNamedArgs: is_put as u32,
            };
            let outcome = unsafe {
                self.0
                    .GetIDsOfNames(&GUID::zeroed(), &PCWSTR(wide_name.as_ptr()), 1, LOCALE_USER_DEFAULT, &mut id)
                    .and_then(|_| {
                        self.0.Invoke(
                            id,
                            &GUID::zeroed(),
                            LOCALE_USER_DEFAULT,
                            flags,
                            &parameters,
                            Some(&mut result),
                            Some(&mut exception),
                            None,
                        )
                    })
            };
            // EXCEPINFO giữ các BSTR mà bên gọi phải giải phóng.
            let description = unsafe {
                std::mem::ManuallyDrop::drop(&mut exception.bstrSource);
                std::mem::ManuallyDrop::drop(&mut exception.bstrHelpFile);
                std::mem::ManuallyDrop::take(&mut exception.bstrDescription).to_string()
            };
            match outcome {
                Ok(()) => return Ok(Value(result)),
                // Office đang bận (vừa khởi động, đang mở hộp thoại): thử lại.
                Err(e) if e.code() == RPC_E_CALL_REJECTED || e.code() == RPC_E_SERVERCALL_RETRYLATER => {
                    std::thread::sleep(Duration::from_millis(250));
                }
                Err(_) if !description.trim().is_empty() => bail!("Office: {}", description.trim()),
                Err(error) => return Err(anyhow!(error).context(format!("Office: {name}"))),
            }
        }
        bail!("Microsoft Office is busy and not responding")
    }
}
