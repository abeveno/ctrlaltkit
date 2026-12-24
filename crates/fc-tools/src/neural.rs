//! Chạy mô hình ONNX bằng ONNX Runtime đã tải trong phần Thành phần.

use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow, bail};
use fc_capture::tr;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::{TensorRef, ValueType};
use windows::Win32::Foundation::ERROR_MOD_NOT_FOUND;
use windows::Win32::System::LibraryLoader::{LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::core::HSTRING;

use crate::components;

/// Nạp một DLL cùng các DLL nằm cạnh nó. DLL được giữ tới khi chương trình tắt.
pub fn load_library(path: &Path) -> Result<windows::Win32::Foundation::HMODULE> {
    unsafe { LoadLibraryExW(&HSTRING::from(path), None, LOAD_WITH_ALTERED_SEARCH_PATH) }.map_err(|error| {
        if error.code() == ERROR_MOD_NOT_FOUND.to_hresult() {
            anyhow!("{} https://aka.ms/vs/17/release/vc_redist.x64.exe", tr("This computer needs Microsoft Visual C++ Redistributable (free, from Microsoft):", "Máy cần cài Microsoft Visual C++ Redistributable (miễn phí, của Microsoft):"))
        } else {
            anyhow!("{}: {error}", path.display())
        }
    })
}

pub struct Model {
    session: Session,
}

fn plain(error: ort::Error) -> anyhow::Error {
    anyhow!("ONNX Runtime: {error}")
}

impl Model {
    /// Mở mô hình của một thành phần đã tải.
    pub fn open(component: &str) -> Result<Model> {
        static RUNTIME: OnceLock<Result<(), String>> = OnceLock::new();
        let model = components::require(component)?.join("model.onnx");
        let library = components::require(components::RUNTIME)?.join("onnxruntime.dll");
        // `ort` tự dừng cả chương trình nếu không nạp được, nên thử trước để báo lỗi tử tế.
        let ready = RUNTIME.get_or_init(|| {
            load_library(&library).map_err(|e| format!("{e:#}"))?;
            ort::init_from(library.display()).with_telemetry(false).commit().map_err(|e| e.to_string())?;
            Ok(())
        });
        ready.clone().map_err(|e| anyhow!(e))?;
        let threads = std::thread::available_parallelism().map_or(4, usize::from).div_ceil(2);
        let open = || Session::builder()?.with_optimization_level(GraphOptimizationLevel::Level3)?.with_intra_threads(threads)?.commit_from_file(&model);
        Ok(Model { session: open().map_err(plain).with_context(|| format!("{} {}", tr("Cannot open the model", "Không mở được mô hình"), model.display()))? })
    }

    /// Kích thước cố định của một đầu vào; chiều thay đổi được là -1.
    pub fn input_shape(&self, index: usize) -> Vec<i64> {
        match self.session.inputs.get(index).map(|i| &i.input_type) {
            Some(ValueType::Tensor { shape, .. }) => shape.iter().copied().collect(),
            _ => Vec::new(),
        }
    }

    /// Chạy với các đầu vào theo đúng thứ tự của mô hình, trả về đầu ra cuối cùng.
    pub fn run(&mut self, inputs: &[(&[i64], &[f32])]) -> Result<(Vec<i64>, Vec<f32>)> {
        if inputs.len() != self.session.inputs.len() {
            bail!("the model takes {} inputs", self.session.inputs.len());
        }
        let names: Vec<String> = self.session.inputs.iter().map(|i| i.name.clone()).collect();
        let mut values = Vec::new();
        for (name, (shape, data)) in names.into_iter().zip(inputs) {
            let tensor = TensorRef::from_array_view((shape.to_vec(), *data)).map_err(plain)?;
            values.push((std::borrow::Cow::from(name), ort::session::SessionInputValue::from(tensor)));
        }
        let outputs = self.session.run(values).map_err(plain)?;
        let last = outputs.len().checked_sub(1).context("the model returned nothing")?;
        let (shape, data) = outputs[last].try_extract_tensor::<f32>().map_err(plain)?;
        Ok((shape.iter().copied().collect(), data.to_vec()))
    }
}
