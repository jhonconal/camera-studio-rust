use std::path::PathBuf;

use thiserror::Error;

/// Errors raised by the media pipeline.
#[derive(Debug, Error)]
pub enum MediaError {
    #[error("水印配置无效：{0}")]
    InvalidWatermark(String),
    #[error("无法读取水印图片 {}：{message}", .path.display())]
    Logo { path: PathBuf, message: String },
    #[error("图像编码或解码失败：{0}")]
    Image(String),
    #[error("文件操作失败（{}）：{message}", .path.display())]
    Io { path: PathBuf, message: String },
    #[error("FFmpeg 不可用：{0}")]
    FfmpegUnavailable(String),
    #[error("FFmpeg 启动失败：{0}")]
    FfmpegStart(String),
    #[error("FFmpeg 录制失败：{0}")]
    FfmpegFailed(String),
    #[error("录音写入线程异常：{0}")]
    RecorderThread(String),
}

impl MediaError {
    pub fn io(path: impl Into<PathBuf>, err: impl std::fmt::Display) -> Self {
        MediaError::Io {
            path: path.into(),
            message: err.to_string(),
        }
    }
}

/// True for errors that are caused by bad user configuration rather than the
/// environment, so the UI can keep the previous valid value.
pub fn is_user_config_error(err: &MediaError) -> bool {
    matches!(
        err,
        MediaError::InvalidWatermark(_) | MediaError::Logo { .. }
    )
}
