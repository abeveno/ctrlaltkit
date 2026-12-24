use std::fmt;

/// Lỗi của một lượt chuyển đổi. Giao diện dịch các mã này sang ngôn ngữ người dùng.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JobError {
    Canceled,
    FfmpegNotFound,
    IncompatibleInput,
    InputNotFound,
    InvalidOutputPath(String),
    CannotCreateFolder(String),
    OfficeNotInstalled(&'static str),
    CdaNotSupported,
    OutputMissing,
    /// Đã tạo được file đích nhưng không xử lý được file gốc sau đó.
    PostAction(String),
    Other(String),
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JobError::Canceled => write!(f, "Canceled."),
            JobError::FfmpegNotFound => write!(f, "ffmpeg.exe was not found."),
            JobError::IncompatibleInput => {
                write!(f, "The input file type is not compatible with the output type.")
            }
            JobError::InputNotFound => write!(f, "The input file does not exist."),
            JobError::InvalidOutputPath(path) => write!(f, "Invalid output path: {path}"),
            JobError::CannotCreateFolder(path) => write!(f, "Cannot create output folder: {path}"),
            JobError::OfficeNotInstalled(app) => write!(f, "Microsoft {app} is required."),
            JobError::CdaNotSupported => write!(f, "Audio CD extraction is not supported."),
            JobError::OutputMissing => write!(f, "The output file was not created."),
            JobError::PostAction(message) => {
                write!(f, "Converted, but the input file could not be processed: {message}")
            }
            JobError::Other(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for JobError {}

impl From<anyhow::Error> for JobError {
    fn from(error: anyhow::Error) -> Self {
        match error.downcast::<JobError>() {
            Ok(job_error) => job_error,
            Err(other) => {
                // Nhiều thư viện đã lặp lại nguyên nhân gốc trong thông báo của mình.
                let mut message = String::new();
                for cause in other.chain().map(|c| c.to_string()) {
                    if !message.contains(&cause) {
                        if !message.is_empty() {
                            message.push_str(": ");
                        }
                        message.push_str(&cause);
                    }
                }
                JobError::Other(message)
            }
        }
    }
}

impl From<std::io::Error> for JobError {
    fn from(error: std::io::Error) -> Self {
        JobError::Other(error.to_string())
    }
}
