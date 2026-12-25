use serde::{Deserialize, Serialize};

use crate::{CoreError, Frame};

/// Stable identifier of a camera inside a backend.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeviceId(pub String);

impl DeviceId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for DeviceId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Human-readable information about a capture device.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: DeviceId,
    pub name: String,
    /// Capture backend, e.g. "V4L2", "AVFoundation", "MediaFoundation".
    pub backend: String,
    /// Optional OS detail (bus path, device path, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Pixel formats Camera Studio can decode into RGBA.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PixelFormat {
    Mjpeg,
    Yuyv,
    Nv12,
    Gray,
    RawRgb,
    RawBgr,
    Unknown(String),
}

impl PixelFormat {
    pub fn label(&self) -> &str {
        match self {
            PixelFormat::Mjpeg => "MJPEG",
            PixelFormat::Yuyv => "YUYV",
            PixelFormat::Nv12 => "NV12",
            PixelFormat::Gray => "GRAY",
            PixelFormat::RawRgb => "RGB24",
            PixelFormat::RawBgr => "BGR24",
            PixelFormat::Unknown(other) => other.as_str(),
        }
    }

    /// Lower is better when automatically choosing a format. MJPEG carries
    /// high resolutions over USB 2.0; YUYV/NV12 are fallbacks.
    pub fn preference_rank(&self) -> u8 {
        match self {
            PixelFormat::Mjpeg => 0,
            PixelFormat::Yuyv => 1,
            PixelFormat::Nv12 => 2,
            PixelFormat::RawRgb => 3,
            PixelFormat::RawBgr => 4,
            PixelFormat::Gray => 5,
            PixelFormat::Unknown(_) => 9,
        }
    }
}

impl std::fmt::Display for PixelFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// One selectable capture format.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct VideoFormat {
    pub pixel_format: PixelFormat,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

impl VideoFormat {
    pub fn new(pixel_format: PixelFormat, width: u32, height: u32, fps: u32) -> Self {
        Self {
            pixel_format,
            width,
            height,
            fps,
        }
    }

    pub fn resolution_label(&self) -> String {
        format!("{}×{}", self.width, self.height)
    }

    pub fn label(&self) -> String {
        format!(
            "{} · {} fps · {}",
            self.resolution_label(),
            self.fps,
            self.pixel_format
        )
    }

    pub fn pixels(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

impl std::fmt::Display for VideoFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.label())
    }
}

/// A camera control value understood by the application layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum ControlValue {
    Toggle(bool),
    Integer(i64),
}

/// One option of a `Choice` control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ControlOption {
    pub value: i64,
    pub label: String,
}

/// How the UI should present a control.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ControlKind {
    Toggle {
        value: bool,
    },
    Slider {
        value: i64,
        min: i64,
        max: i64,
        step: i64,
        default: i64,
        #[serde(default)]
        unit: String,
    },
    Choice {
        value: i64,
        options: Vec<ControlOption>,
        default: i64,
    },
}

impl ControlKind {
    pub fn value(&self) -> ControlValue {
        match self {
            ControlKind::Toggle { value } => ControlValue::Toggle(*value),
            ControlKind::Slider { value, .. } | ControlKind::Choice { value, .. } => {
                ControlValue::Integer(*value)
            }
        }
    }
}

/// Logical grouping used by the inspector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlGroup {
    Exposure,
    WhiteBalance,
    Image,
    Other,
}

impl ControlGroup {
    pub fn label(self) -> &'static str {
        match self {
            ControlGroup::Exposure => "曝光与对焦",
            ControlGroup::WhiteBalance => "白平衡",
            ControlGroup::Image => "图像",
            ControlGroup::Other => "其他",
        }
    }

    pub fn order(self) -> u8 {
        match self {
            ControlGroup::Exposure => 0,
            ControlGroup::WhiteBalance => 1,
            ControlGroup::Image => 2,
            ControlGroup::Other => 3,
        }
    }
}

/// A driver control described in an OS-agnostic way.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlDescriptor {
    /// Opaque, stable ID used when calling `CameraSession::set_control`.
    pub id: String,
    /// Localized label shown in the UI.
    pub label: String,
    /// Raw driver name, shown as tooltip for diagnostics.
    pub raw_name: String,
    pub group: ControlGroup,
    pub kind: ControlKind,
    /// Driver currently marks the control as inactive (e.g. manual value
    /// while automatic mode is on).
    pub inactive: bool,
    pub read_only: bool,
}

impl ControlDescriptor {
    pub fn value(&self) -> ControlValue {
        self.kind.value()
    }

    pub fn is_toggle(&self) -> bool {
        matches!(self.kind, ControlKind::Toggle { .. })
    }
}

/// Everything the camera can do, captured when it is opened or reconfigured.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CameraCapabilities {
    pub formats: Vec<VideoFormat>,
    pub controls: Vec<ControlDescriptor>,
}

/// Snapshot of an opened camera, sent from the capture worker to the app.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CameraInfo {
    pub device: DeviceInfo,
    pub format: VideoFormat,
    pub capabilities: CameraCapabilities,
}

/// Factory and discovery port for capture backends.
pub trait CameraBackend: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn list_devices(&self) -> Result<Vec<DeviceInfo>, CoreError>;
    fn open(
        &self,
        id: &DeviceId,
        prefer: Option<&VideoFormat>,
    ) -> Result<Box<dyn CameraSession>, CoreError>;
}

/// A single-owner capture session. All methods are blocking and must be called
/// from one thread (the capture worker). Backends are free to hold thread-bound
/// OS handles; the session never crosses threads after it is opened.
pub trait CameraSession {
    fn info(&self) -> CameraInfo;
    fn format(&self) -> VideoFormat;
    fn capabilities(&self) -> &CameraCapabilities;
    /// Reconfigures the session. Refreshes the control list because drivers
    /// reset or toggle control state when the stream restarts.
    fn set_format(&mut self, format: &VideoFormat) -> Result<Vec<ControlDescriptor>, CoreError>;
    fn controls(&self) -> &[ControlDescriptor];
    /// Applies a control and returns the refreshed control list.
    fn set_control(
        &mut self,
        id: &str,
        value: ControlValue,
    ) -> Result<Vec<ControlDescriptor>, CoreError>;
    /// Blocks until the next frame is available.
    fn next_frame(&mut self) -> Result<Frame, CoreError>;
}
