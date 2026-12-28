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
    /// Chuyển sang âm thanh mà file không có tiếng.
    NoSound,
    /// File gốc đang bị chương trình khác giữ.
    InputInUse,
    DiskFull,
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
            JobError::NoSound => write!(f, "There is no sound in this file."),
            JobError::InputInUse => write!(f, "The input file is being used by another program."),
            JobError::DiskFull => write!(f, "The disk is full."),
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
            // 39 và 112 là hai mã lỗi "hết chỗ" của Windows; ffmpeg thì chỉ nói bằng chữ.
            Err(other) if other.chain().any(|c| c.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.raw_os_error(), Some(39 | 112))) || c.to_string().contains("No space left on device")) => {
                JobError::DiskFull
            }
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
        anyhow::Error::from(error).into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_recognized() {
        assert_eq!(JobError::from(std::io::Error::from_raw_os_error(112)), JobError::DiskFull);
        assert_eq!(JobError::from(anyhow::anyhow!("ffmpeg: Error writing trailer: No space left on device")), JobError::DiskFull);
        assert!(matches!(JobError::from(anyhow::anyhow!("a").context("b")), JobError::Other(text) if text == "b: a"));
    }
}
