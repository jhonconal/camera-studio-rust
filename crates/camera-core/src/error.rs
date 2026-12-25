use thiserror::Error;

/// Errors crossing the domain boundary.
///
/// Messages are written for end users (the UI is Chinese), while the variants
/// stay structured so application code can react to specific failure classes.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum CoreError {
    #[error("未找到摄像头：{0}")]
    DeviceNotFound(String),
    #[error("没有访问摄像头的权限：{0}")]
    PermissionDenied(String),
    #[error("摄像头正被其他程序占用：{0}")]
    Busy(String),
    #[error("当前摄像头不支持该操作：{0}")]
    Unsupported(String),
    #[error("参数无效：{0}")]
    InvalidInput(String),
    #[error("摄像头操作失败：{0}")]
    Backend(String),
    #[error("读取画面失败：{0}")]
    Capture(String),
    #[error("文件或设备读写失败：{0}")]
    Io(String),
}

impl CoreError {
    /// A short, actionable hint shown under the main error message.
    pub fn hint(&self) -> Option<&'static str> {
        match self {
            CoreError::PermissionDenied(_) => Some(
                "Linux 请将用户加入 video 组；macOS 请在“系统设置 → 隐私与安全性 → 摄像头”中授权；Windows 请检查隐私设置。",
            ),
            CoreError::Busy(_) => Some("请关闭正在使用该摄像头的其他应用后重试。"),
            CoreError::DeviceNotFound(_) => Some("请确认摄像头已连接，然后点击“刷新”。"),
            _ => None,
        }
    }
}
