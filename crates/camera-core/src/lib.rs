//! Camera Studio domain layer.
//!
//! This crate is deliberately free of operating-system, GUI and encoding
//! dependencies. Everything here can be reused by a GUI, a CLI, a future TUI
//! or a server-side automation runner.

pub mod config;
pub mod error;
pub mod frame;
pub mod media;
pub mod port;
pub mod recording;
pub mod watermark;

pub use config::Settings;
pub use error::CoreError;
pub use frame::Frame;
pub use media::{
    ContainerFormat, FfmpegInfo, OutputSpec, QualityPreset, SnapshotFormat, VideoCodec,
};
pub use port::{
    CameraBackend, CameraCapabilities, CameraInfo, CameraSession, ControlDescriptor, ControlGroup,
    ControlKind, ControlOption, ControlValue, DeviceId, DeviceInfo, PixelFormat, VideoFormat,
};
pub use recording::{RecordingSpec, RecordingStats, RecordingSummary};
pub use watermark::{expand_watermark_text, text_is_dynamic, Anchor, WatermarkSpec};
