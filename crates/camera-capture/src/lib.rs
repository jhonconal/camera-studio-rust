//! Capture adapter.
//!
//! `NokhwaBackend` is the only implementation of [`camera_core::CameraBackend`].
//! It uses nokhwa for streaming on Linux (V4L2), macOS (AVFoundation) and
//! Windows (Media Foundation). On Linux a native V4L2 control layer adds
//! complete control descriptors and filters out metadata device nodes.

mod labels;
mod nokhwa_backend;
mod prefer;

#[cfg(target_os = "linux")]
mod linux;

pub use nokhwa_backend::NokhwaBackend;
pub use prefer::select_preferred_format;
