//! Application layer for Camera Studio.
//!
//! This crate owns the state machine, the capture/media worker threads, the
//! settings store and the command/event protocol. It has no UI or OS-specific
//! code, so the desktop application, the CLI and the integration tests all
//! drive the same [`AppController`].

pub mod capture_worker;
pub mod controller;
pub mod events;
pub mod media_worker;
pub mod settings;
pub mod toast;

pub use controller::{
    AppController, CameraFailure, CameraPhase, CameraView, RecordingPhase, ShutdownReport,
};
pub use events::{AppEvent, CaptureCommand, EventBus, MediaCommand, PreviewMailbox, Waker};
pub use settings::{default_output_dir, default_settings_path, SettingsLoadOutcome, SettingsStore};
pub use toast::{Toast, ToastKind};
