//! Commands, events and the small concurrency primitives shared by the UI and
//! the worker threads.
//!
//! All types here are deliberately free of egui and of OS APIs so the whole
//! application layer can run headless (CLI, tests).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use camera_core::{
    CameraInfo, ControlDescriptor, ControlValue, CoreError, DeviceId, DeviceInfo, Frame,
    OutputSpec, RecordingStats, RecordingSummary, VideoFormat, WatermarkSpec,
};
use camera_media::MediaError;
use crossbeam_channel::Sender;

/// Commands handled by the capture worker (the thread owning the camera).
#[derive(Debug, Clone)]
pub enum CaptureCommand {
    RefreshDevices,
    Open { id: DeviceId },
    Close,
    SetFormat { format: VideoFormat },
    SetControl { id: String, value: ControlValue },
    Shutdown,
}

/// Commands handled by the media worker (watermark, snapshots, recorder).
#[derive(Debug, Clone)]
pub enum MediaCommand {
    /// Applies the watermark and the name used for `{camera}`.
    SetWatermark {
        spec: WatermarkSpec,
        camera_name: String,
    },
    StartRecording {
        camera_name: String,
        format: VideoFormat,
        output: OutputSpec,
    },
    StopRecording,
    Snapshot {
        camera_name: String,
        output: OutputSpec,
    },
    /// Drops the latest composited frame (camera closed or switched), so a
    /// snapshot can never return a frame from a previous session.
    ClearFrame,
    Shutdown,
}

/// Events emitted by the workers and consumed by [`crate::AppController`].
#[derive(Debug)]
pub enum AppEvent {
    DevicesLoaded(Vec<DeviceInfo>),
    DeviceListFailed(String),
    CameraOpened(CameraInfo),
    CameraOpenFailed {
        device: DeviceId,
        error: CoreError,
    },
    CameraClosed,
    CameraInterrupted(CoreError),
    FormatChanged {
        format: VideoFormat,
        controls: Vec<ControlDescriptor>,
    },
    /// The switch failed and the previous format is active again.
    FormatChangeFailed {
        requested: VideoFormat,
        /// The format actually active after restoring the previous one.
        format: VideoFormat,
        error: CoreError,
        controls: Vec<ControlDescriptor>,
    },
    ControlsUpdated(Vec<ControlDescriptor>),
    ControlFailed {
        id: String,
        error: CoreError,
    },
    RecordingStarted {
        path: PathBuf,
        temp_path: PathBuf,
    },
    RecordingStartFailed(String),
    RecordingProgress(RecordingStats),
    RecordingFinished(Result<RecordingSummary, MediaError>),
    SnapshotSaved {
        path: PathBuf,
    },
    SnapshotFailed(String),
    WatermarkApplyFailed(String),
    MediaError(String),
}

/// Callback used to wake the consumer (the UI installs `ctx.request_repaint`).
pub type Waker = Box<dyn Fn() + Send + Sync + 'static>;

struct EventBusInner {
    tx: Sender<AppEvent>,
    waker: Mutex<Option<Waker>>,
}

/// Fan-in point for worker events plus an optional "please repaint" callback.
///
/// The UI installs `ctx.request_repaint()` as the waker; the CLI installs
/// nothing and simply polls.
#[derive(Clone)]
pub struct EventBus {
    inner: Arc<EventBusInner>,
}

impl EventBus {
    pub fn new(tx: Sender<AppEvent>) -> Self {
        Self {
            inner: Arc::new(EventBusInner {
                tx,
                waker: Mutex::new(None),
            }),
        }
    }

    pub fn emit(&self, event: AppEvent) {
        let _ = self.inner.tx.send(event);
        self.wake();
    }

    pub fn set_waker(&self, waker: Option<Waker>) {
        let mut guard = lock(&self.inner.waker);
        *guard = waker;
    }

    /// Asks the consumer to repaint without emitting an event.
    pub fn wake(&self) {
        let guard = lock(&self.inner.waker);
        if let Some(waker) = guard.as_ref() {
            waker();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Single-slot mailbox holding the newest composited preview frame.
///
/// The media worker overwrites the slot without blocking; the UI takes the
/// newest frame once per repaint. A slow consumer never applies backpressure
/// to capture or encoding.
#[derive(Clone, Default)]
pub struct PreviewMailbox {
    slot: Arc<Mutex<Option<Arc<Frame>>>>,
}

impl PreviewMailbox {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn publish(&self, frame: Arc<Frame>) {
        *lock(&self.slot) = Some(frame);
    }

    /// Takes the newest frame, leaving the slot empty.
    pub fn take(&self) -> Option<Arc<Frame>> {
        lock(&self.slot).take()
    }

    /// Peeks at the newest frame without consuming it.
    pub fn latest(&self) -> Option<Arc<Frame>> {
        lock(&self.slot).clone()
    }

    pub fn clear(&self) {
        *lock(&self.slot) = None;
    }
}
