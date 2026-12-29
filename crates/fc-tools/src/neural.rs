//! Chạy mô hình ONNX bằng ONNX Runtime đã tải trong phần Thành phần.

use std::path::Path;
use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow, bail};
use fc_capture::tr;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::memory::Allocator;
use ort::session::SessionInputValue;
use ort::tensor::PrimitiveTensorElementType;
use ort::value::{DynValue, Tensor, TensorRef, ValueType};
use windows::Win32::Foundation::ERROR_MOD_NOT_FOUND;
use windows::Win32::System::LibraryLoader::{LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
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

/// Nạp ONNX Runtime một lần. `ort` tự dừng cả chương trình nếu không nạp được, nên thử trước để báo lỗi tử tế.
fn runtime() -> Result<()> {
    static RUNTIME: OnceLock<Result<(), String>> = OnceLock::new();
    let library = components::require(components::RUNTIME)?.join("onnxruntime.dll");
    let ready = RUNTIME.get_or_init(|| {
        load_library(&library).map_err(|e| format!("{e:#}"))?;
        ort::init_from(library.display()).with_telemetry(false).commit().map_err(|e| e.to_string())?;
        Ok(())
    });
    ready.clone().map_err(|e| anyhow!(e))
}

fn open(model: &Path, threads: usize) -> Result<Session> {
    runtime()?;
    let open = || Session::builder()?.with_optimization_level(GraphOptimizationLevel::Level3)?.with_intra_threads(threads)?.commit_from_file(model);
    open().map_err(plain).with_context(|| format!("{} {}", tr("Cannot open the model", "Không mở được mô hình"), model.display()))
}

/// Số nhân thật của máy; chạy cả nhân ảo thường không nhanh hơn.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from).div_ceil(2)
}

/// Mô hình có nhiều đầu vào, đầu ra mang tên và kiểu khác nhau.
pub struct Net {
    session: Session,
}

impl Net {
    pub fn open(model: &Path, threads: usize) -> Result<Net> {
        Ok(Net { session: open(model, threads)? })
    }

    /// Tên, kích thước và kiểu của các đầu vào.
    pub fn inputs(&self) -> impl Iterator<Item = (&str, Vec<i64>)> {
        self.session.inputs.iter().map(|i| match &i.input_type {
            ValueType::Tensor { shape, .. } => (i.name.as_str(), shape.iter().copied().collect()),
            _ => (i.name.as_str(), Vec::new()),
        })
    }

    /// Trả về các đầu ra theo thứ tự của mô hình.
    pub fn run(&mut self, inputs: Vec<(&str, SessionInputValue)>) -> Result<Vec<(String, DynValue)>> {
        let mut options = ort::session::RunOptions::new().map_err(plain)?;
        // Câu dài ngắn khác nhau làm vùng nhớ dành sẵn phình mãi khi đọc cả cuốn sách; trả lại sau mỗi lượt không làm chậm.
        options.add_config_entry("memory.enable_memory_arena_shrinkage", "cpu:0").map_err(plain)?;
        let outputs = self.session.run_with_options(inputs, &options).map_err(plain)?;
        Ok(outputs.into_iter().map(|(name, value)| (name.to_owned(), value)).collect())
    }
}

pub fn tensor<T: PrimitiveTensorElementType + std::fmt::Debug + Clone + 'static>(shape: &[i64], data: Vec<T>) -> Result<DynValue> {
    // Tạo dữ liệu cũng cần thư viện; thiếu bước này `ort` sẽ tự nạp bản cũ có sẵn trong Windows rồi dừng chương trình.
    runtime()?;
    // `from_array` không nhận chiều bằng 0, dùng cho bộ nhớ còn trống của mô hình tự hồi quy.
    let value = if data.is_empty() { Tensor::new(&Allocator::default(), shape.to_vec()) } else { Tensor::from_array((shape.to_vec(), data)) };
    Ok(value.map_err(plain)?.into_dyn())
}

pub fn numbers<T: PrimitiveTensorElementType>(value: &DynValue) -> Result<(Vec<i64>, &[T])> {
    let (shape, data) = value.try_extract_tensor::<T>().map_err(plain)?;
    Ok((shape.iter().copied().collect(), data))
}

impl Model {
    /// Mở mô hình của một thành phần đã tải.
    pub fn open(component: &str) -> Result<Model> {
        Ok(Model { session: open(&components::require(component)?.join("model.onnx"), cores())? })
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

/// Số byte RAM còn trống.
pub fn free_memory() -> u64 {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) => status.ullAvailPhys.min(status.ullAvailPageFile),
        Err(_) => u64::MAX,
    }
}
