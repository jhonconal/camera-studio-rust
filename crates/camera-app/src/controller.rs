//! Application controller: the single entry point used by both the desktop UI
//! and the command-line interface.
//!
//! The controller owns no threads directly; it spawns one capture worker and
//! one media worker, sends commands to them, consumes their events and exposes
//! a synchronous, testable state machine with the recording lock rules.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use camera_core::{
    CameraBackend, CameraInfo, ControlDescriptor, ControlKind, ControlValue, CoreError, DeviceId,
    DeviceInfo, FfmpegInfo, Frame, OutputSpec, RecordingStats, RecordingSummary, Settings,
    VideoFormat, WatermarkSpec,
};
use camera_media::load_logo_image;
use crossbeam_channel::{bounded, unbounded, Receiver, Sender, TryRecvError};

use crate::capture_worker::spawn_capture_worker;
use crate::events::{AppEvent, CaptureCommand, EventBus, MediaCommand, PreviewMailbox, Waker};
use crate::media_worker::spawn_media_worker;
use crate::settings::{default_output_dir, SettingsLoadOutcome, SettingsStore};
use crate::toast::{Toast, ToastKind};

/// Settings changes are written this long after the last modification.
pub const SETTINGS_DEBOUNCE: Duration = Duration::from_millis(500);
/// Upper bound of events handled per `poll` call (keeps the UI responsive
/// even under an event storm).
const MAX_EVENTS_PER_POLL: usize = 1024;
const MAX_TOASTS: usize = 5;
const DROPPED_FRAMES_TOAST_DURATION: Duration = Duration::from_secs(8);

/// Snapshot of an opened camera as seen by the application.
#[derive(Debug, Clone)]
pub struct CameraView {
    pub info: CameraInfo,
    pub format: VideoFormat,
    pub controls: Vec<ControlDescriptor>,
}

/// Camera state machine.
#[derive(Debug, Clone)]
pub enum CameraPhase {
    Closed,
    Opening {
        device: DeviceInfo,
    },
    Streaming(CameraView),
    /// A format change is in flight; the previous view is kept so a failed
    /// switch can fall back to it.
    SwitchingFormat(CameraView),
}

impl CameraPhase {
    pub fn view(&self) -> Option<&CameraView> {
        match self {
            CameraPhase::Streaming(view) | CameraPhase::SwitchingFormat(view) => Some(view),
            _ => None,
        }
    }

    pub fn is_streaming(&self) -> bool {
        matches!(self, CameraPhase::Streaming(_))
    }

    pub fn is_switching_format(&self) -> bool {
        matches!(self, CameraPhase::SwitchingFormat(_))
    }

    pub fn is_opening(&self) -> bool {
        matches!(self, CameraPhase::Opening { .. })
    }

    pub fn device(&self) -> Option<&DeviceInfo> {
        match self {
            CameraPhase::Closed => None,
            CameraPhase::Opening { device } => Some(device),
            CameraPhase::Streaming(view) | CameraPhase::SwitchingFormat(view) => {
                Some(&view.info.device)
            }
        }
    }
}

/// Recording state machine.
#[derive(Debug, Clone)]
pub enum RecordingPhase {
    Idle,
    Starting {
        camera_name: String,
        format: VideoFormat,
    },
    Recording {
        started_at: Instant,
        path: PathBuf,
        stats: RecordingStats,
    },
    /// Stop requested (or camera lost); waiting for `RecordingFinished`.
    /// `path` is `None` if the start was still in flight when shutdown began.
    Stopping {
        path: Option<PathBuf>,
        stats: RecordingStats,
    },
}

impl RecordingPhase {
    pub fn is_idle(&self) -> bool {
        matches!(self, RecordingPhase::Idle)
    }

    /// Any non-idle recording state, including `Starting` and `Stopping`.
    pub fn is_busy(&self) -> bool {
        !self.is_idle()
    }

    pub fn stats(&self) -> Option<&RecordingStats> {
        match self {
            RecordingPhase::Recording { stats, .. } | RecordingPhase::Stopping { stats, .. } => {
                Some(stats)
            }
            _ => None,
        }
    }

    pub fn path(&self) -> Option<&Path> {
        match self {
            RecordingPhase::Recording { path, .. } => Some(path.as_path()),
            RecordingPhase::Stopping { path, .. } => path.as_deref(),
            _ => None,
        }
    }

    pub fn started_at(&self) -> Option<Instant> {
        match self {
            RecordingPhase::Recording { started_at, .. } => Some(*started_at),
            _ => None,
        }
    }
}

/// Last camera failure, kept so the UI can show an error state with a retry
/// button even though the camera itself is already closed.
#[derive(Debug, Clone)]
pub struct CameraFailure {
    pub device_id: DeviceId,
    pub device_name: Option<String>,
    pub error: CoreError,
}

/// Outcome of [`AppController::shutdown_blocking`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownReport {
    /// All workers stopped and any recording finished before the timeout.
    pub clean: bool,
    pub recording_finished: bool,
    pub timed_out: bool,
}

/// The application service used by the GUI and the CLI.
pub struct AppController {
    bus: EventBus,
    events_rx: Receiver<AppEvent>,
    capture_tx: Sender<CaptureCommand>,
    media_tx: Sender<MediaCommand>,
    preview: PreviewMailbox,
    capture_join: Option<JoinHandle<()>>,
    media_join: Option<JoinHandle<()>>,
    capture_frames: Arc<AtomicU64>,
    capture_dropped: Arc<AtomicU64>,

    backend_name: String,
    /// `None` for in-memory controllers (CLI): settings are never persisted.
    store: Option<SettingsStore>,
    settings: Settings,
    settings_dirty: bool,
    last_settings_change: Option<Instant>,

    devices: Vec<DeviceInfo>,
    devices_loading: bool,
    devices_loaded_once: bool,
    selected_device: Option<DeviceId>,

    camera: CameraPhase,
    /// A `Close` command is in flight; transitional operations are rejected
    /// until `CameraClosed` arrives.
    closing: bool,
    camera_error: Option<CameraFailure>,
    recording: RecordingPhase,
    ffmpeg: Option<FfmpegInfo>,

    shutting_down: bool,
    shutdown_ready: bool,
    shutdown_complete: bool,

    toasts: Vec<Toast>,
    next_toast_id: u64,
    last_snapshot: Option<PathBuf>,
    last_recording_summary: Option<RecordingSummary>,
}

impl AppController {
    /// Production constructor: standard config path, probed FFmpeg, and the
    /// supplied capture backend.
    pub fn new(backend: Arc<dyn CameraBackend>) -> Self {
        let store = SettingsStore::new(crate::settings::default_settings_path());
        let ffmpeg = camera_media::probe_ffmpeg();
        Self::with_dependencies(backend, store, ffmpeg)
    }

    /// Starts the controller with an explicit settings store. FFmpeg is
    /// probed once here (tests that need a deterministic FFmpeg state should
    /// use [`with_dependencies`](Self::with_dependencies)).
    pub fn with_settings_path(backend: Arc<dyn CameraBackend>, settings_path: PathBuf) -> Self {
        let store = SettingsStore::new(settings_path);
        let ffmpeg = camera_media::probe_ffmpeg();
        Self::with_dependencies(backend, store, ffmpeg)
    }

    /// Full dependency injection used by tests and embedding applications.
    pub fn with_dependencies(
        backend: Arc<dyn CameraBackend>,
        store: SettingsStore,
        ffmpeg: Option<FfmpegInfo>,
    ) -> Self {
        let mut startup_toasts: Vec<(ToastKind, String)> = Vec::new();
        let settings = load_initial_settings(&store, &mut startup_toasts);
        Self::assemble(backend, Some(store), settings, startup_toasts, ffmpeg)
    }

    /// Constructor for the CLI and embedding callers: uses the supplied
    /// settings as-is and never reads or writes the configuration file.
    /// Startup warnings (e.g. an unreadable logo) are still reported as toasts.
    pub fn with_memory_settings(
        backend: Arc<dyn CameraBackend>,
        settings: Settings,
        ffmpeg: Option<FfmpegInfo>,
    ) -> Self {
        let mut startup_toasts: Vec<(ToastKind, String)> = Vec::new();
        let settings = sanitize_initial_settings(settings, &mut startup_toasts, false);
        Self::assemble(backend, None, settings, startup_toasts, ffmpeg)
    }

    fn assemble(
        backend: Arc<dyn CameraBackend>,
        store: Option<SettingsStore>,
        settings: Settings,
        startup_toasts: Vec<(ToastKind, String)>,
        ffmpeg: Option<FfmpegInfo>,
    ) -> Self {
        let backend_name = backend.backend_name().to_string();
        let (events_tx, events_rx) = unbounded::<AppEvent>();
        let bus = EventBus::new(events_tx);
        let (capture_tx, capture_rx) = unbounded::<CaptureCommand>();
        let (media_tx, media_rx) = unbounded::<MediaCommand>();
        let (frame_tx, frame_rx) = bounded::<Arc<Frame>>(2);
        let preview = PreviewMailbox::new();
        let capture_frames = Arc::new(AtomicU64::new(0));
        let capture_dropped = Arc::new(AtomicU64::new(0));

        let capture_join = spawn_capture_worker(
            backend,
            capture_rx,
            frame_tx,
            bus.clone(),
            Arc::clone(&capture_frames),
            Arc::clone(&capture_dropped),
        );
        let media_join = spawn_media_worker(
            media_rx,
            frame_rx,
            bus.clone(),
            preview.clone(),
            ffmpeg.clone(),
            settings.watermark.clone(),
        );

        let selected_device = settings.last_device_id.as_ref().map(DeviceId::new);

        let mut controller = Self {
            bus,
            events_rx,
            capture_tx,
            media_tx,
            preview,
            capture_join: Some(capture_join),
            media_join: Some(media_join),
            capture_frames,
            capture_dropped,
            backend_name,
            store,
            settings,
            settings_dirty: false,
            last_settings_change: None,
            devices: Vec::new(),
            devices_loading: false,
            devices_loaded_once: false,
            selected_device,
            camera: CameraPhase::Closed,
            closing: false,
            camera_error: None,
            recording: RecordingPhase::Idle,
            ffmpeg,
            shutting_down: false,
            shutdown_ready: false,
            shutdown_complete: false,
            toasts: Vec::new(),
            next_toast_id: 0,
            last_snapshot: None,
            last_recording_summary: None,
        };
        for (kind, message) in startup_toasts {
            controller.push_toast(kind, message, kind.default_duration());
        }
        controller
    }

    // ------------------------------------------------------------------
    // Read-only accessors
    // ------------------------------------------------------------------

    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn devices(&self) -> &[DeviceInfo] {
        &self.devices
    }

    pub fn devices_loading(&self) -> bool {
        self.devices_loading
    }

    pub fn devices_loaded_once(&self) -> bool {
        self.devices_loaded_once
    }

    pub fn selected_device(&self) -> Option<&DeviceId> {
        self.selected_device.as_ref()
    }

    pub fn selected_device_info(&self) -> Option<&DeviceInfo> {
        let id = self.selected_device.as_ref()?;
        self.devices.iter().find(|d| &d.id == id)
    }

    pub fn camera_phase(&self) -> &CameraPhase {
        &self.camera
    }

    pub fn camera_view(&self) -> Option<&CameraView> {
        self.camera.view()
    }

    pub fn is_closing_camera(&self) -> bool {
        self.closing
    }

    pub fn camera_error(&self) -> Option<&CameraFailure> {
        self.camera_error.as_ref()
    }

    pub fn recording_phase(&self) -> &RecordingPhase {
        &self.recording
    }

    pub fn ffmpeg(&self) -> Option<&FfmpegInfo> {
        self.ffmpeg.as_ref()
    }

    pub fn toasts(&self) -> &[Toast] {
        &self.toasts
    }

    pub fn last_snapshot(&self) -> Option<&Path> {
        self.last_snapshot.as_deref()
    }

    pub fn last_recording_summary(&self) -> Option<&RecordingSummary> {
        self.last_recording_summary.as_ref()
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutting_down
    }

    /// True while a shutdown requested by `begin_shutdown` still needs a
    /// recording to finish.
    pub fn shutdown_pending(&self) -> bool {
        self.shutting_down && !self.shutdown_ready && self.recording.is_busy()
    }

    /// True once `begin_shutdown` has nothing left to wait for.
    pub fn shutdown_ready(&self) -> bool {
        self.shutdown_ready
    }

    /// Total frames delivered by the capture worker (for diagnostics).
    pub fn capture_frames(&self) -> u64 {
        self.capture_frames.load(Ordering::Relaxed)
    }

    /// Frames dropped because the capture→media queue was full.
    pub fn capture_dropped(&self) -> u64 {
        self.capture_dropped.load(Ordering::Relaxed)
    }

    pub fn preview_slot(&self) -> &PreviewMailbox {
        &self.preview
    }

    /// Installs (or clears) the wake callback invoked whenever an event or a
    /// new preview frame is available. The GUI passes `ctx.request_repaint()`.
    pub fn set_waker(&self, waker: Option<Waker>) {
        self.bus.set_waker(waker);
    }

    // ------------------------------------------------------------------
    // Commands
    // ------------------------------------------------------------------

    /// Asks the capture worker to re-enumerate cameras.
    pub fn refresh_devices(&mut self) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法刷新设备列表".into());
        }
        if self.recording.is_busy() {
            return Err("录制进行中，无法刷新设备列表".into());
        }
        self.reject_if_transitioning()?;
        self.capture_tx
            .send(CaptureCommand::RefreshDevices)
            .map_err(|_| "采集线程已停止".to_string())?;
        self.devices_loading = true;
        Ok(())
    }

    /// Updates the selected camera. While streaming (and not recording) a
    /// different device is opened immediately.
    pub fn select_device(&mut self, id: &DeviceId) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法切换设备".into());
        }
        let Some(info) = self.devices.iter().find(|d| &d.id == id).cloned() else {
            return Err(format!("未知设备：{id}"));
        };
        if self.selected_device.as_ref() == Some(id) && !matches!(self.camera, CameraPhase::Closed)
        {
            return Ok(());
        }
        if self.recording.is_busy() {
            return Err("录制进行中，无法切换设备，请先停止录制".into());
        }
        self.reject_if_transitioning()?;
        match &self.camera {
            CameraPhase::Closed => {
                self.set_selected(Some(id.clone()));
                Ok(())
            }
            CameraPhase::Streaming(_) => self.open_device_inner(info.id.clone(), info),
            CameraPhase::Opening { .. } | CameraPhase::SwitchingFormat(_) => unreachable!(),
        }
    }

    /// Opens a camera by ID. While streaming this switches to the new device.
    pub fn open_device(&mut self, id: &DeviceId) -> Result<(), String> {
        let info = self
            .devices
            .iter()
            .find(|d| &d.id == id)
            .cloned()
            .unwrap_or_else(|| DeviceInfo {
                id: id.clone(),
                name: id.to_string(),
                backend: self.backend_name.clone(),
                detail: None,
            });
        self.open_device_inner(id.clone(), info)
    }

    fn open_device_inner(&mut self, id: DeviceId, info: DeviceInfo) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法打开摄像头".into());
        }
        if self.recording.is_busy() {
            return Err("录制进行中，无法切换摄像头，请先停止录制".into());
        }
        self.reject_if_transitioning()?;

        self.capture_tx
            .send(CaptureCommand::Open { id: id.clone() })
            .map_err(|_| "采集线程已停止".to_string())?;
        self.set_selected(Some(id));
        self.preview.clear();
        let _ = self.media_tx.send(MediaCommand::ClearFrame);
        self.camera_error = None;
        self.closing = false;
        self.camera = CameraPhase::Opening { device: info };
        Ok(())
    }

    /// Closes the current camera. Rejected while recording.
    pub fn close_camera(&mut self) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法关闭摄像头".into());
        }
        if self.recording.is_busy() {
            return Err("录制进行中，无法关闭摄像头，请先停止录制".into());
        }
        match &self.camera {
            CameraPhase::Closed => return Ok(()),
            CameraPhase::Opening { .. } => return Err("正在打开摄像头，请稍候".into()),
            CameraPhase::SwitchingFormat(_) => return Err("正在切换格式，请稍候".into()),
            CameraPhase::Streaming(_) => {}
        }
        if self.closing {
            return Ok(());
        }
        self.capture_tx
            .send(CaptureCommand::Close)
            .map_err(|_| "采集线程已停止".to_string())?;
        self.closing = true;
        Ok(())
    }

    /// Requests a format switch. Only allowed while streaming and idle.
    pub fn set_format(&mut self, format: &VideoFormat) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法切换格式".into());
        }
        if self.recording.is_busy() {
            return Err("录制进行中，不可切换格式，请先停止录制".into());
        }
        if self.closing {
            return Err("正在关闭摄像头，请稍候".into());
        }
        let view = match &self.camera {
            CameraPhase::Streaming(view) => view.clone(),
            CameraPhase::SwitchingFormat(_) => return Err("正在切换格式，请稍候".into()),
            CameraPhase::Opening { .. } => return Err("正在打开摄像头，请稍候".into()),
            CameraPhase::Closed => return Err("摄像头尚未打开".into()),
        };
        if !view.info.capabilities.formats.contains(format) {
            return Err(format!("当前摄像头不支持格式：{}", format.label()));
        }
        if view.format == *format {
            return Ok(());
        }
        self.capture_tx
            .send(CaptureCommand::SetFormat {
                format: format.clone(),
            })
            .map_err(|_| "采集线程已停止".to_string())?;
        self.camera = CameraPhase::SwitchingFormat(view);
        Ok(())
    }

    /// Applies a camera control. Allowed while recording (controls are not
    /// locked); the state is not updated optimistically.
    pub fn set_control(&mut self, id: &str, value: ControlValue) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法调整摄像头控制".into());
        }
        if self.closing {
            return Err("正在关闭摄像头，请稍候".into());
        }
        let view = match &self.camera {
            CameraPhase::Streaming(view) => view,
            CameraPhase::SwitchingFormat(_) => return Err("正在切换格式，请稍候".into()),
            CameraPhase::Opening { .. } => return Err("正在打开摄像头，请稍候".into()),
            CameraPhase::Closed => return Err("摄像头尚未打开".into()),
        };
        let Some(descriptor) = view.controls.iter().find(|c| c.id == id) else {
            return Err(format!("未知的控制项：{id}"));
        };
        if descriptor.read_only {
            return Err(format!("“{}”是只读控制项，无法修改", descriptor.label));
        }
        let value_valid = match (&descriptor.kind, &value) {
            (ControlKind::Toggle { .. }, ControlValue::Toggle(_)) => true,
            (ControlKind::Toggle { .. }, ControlValue::Integer(number)) => {
                *number == 0 || *number == 1
            }
            (ControlKind::Slider { min, max, .. }, ControlValue::Integer(number)) => {
                number >= min && number <= max
            }
            (ControlKind::Choice { options, .. }, ControlValue::Integer(number)) => {
                options.iter().any(|option| option.value == *number)
            }
            _ => false,
        };
        if !value_valid {
            return Err(format!("“{}”的控制值无效", descriptor.label));
        }
        if descriptor.inactive {
            return Err(format!("“{}”在当前自动模式下不可用", descriptor.label));
        }
        self.capture_tx
            .send(CaptureCommand::SetControl {
                id: id.to_string(),
                value,
            })
            .map_err(|_| "采集线程已停止".to_string())
    }

    /// Requests a snapshot of the latest composited frame. Allowed while
    /// recording, except while a recording is still starting.
    pub fn snapshot(&mut self) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法抓拍".into());
        }
        if self.closing {
            return Err("正在关闭摄像头，请稍候".into());
        }
        let view = match &self.camera {
            CameraPhase::Streaming(view) => view,
            CameraPhase::SwitchingFormat(_) => return Err("正在切换格式，请稍候再抓拍".into()),
            CameraPhase::Opening { .. } => return Err("正在打开摄像头，请稍候再抓拍".into()),
            CameraPhase::Closed => return Err("摄像头尚未打开，无法抓拍".into()),
        };
        if matches!(self.recording, RecordingPhase::Starting { .. }) {
            return Err("录制正在启动，请稍候再抓拍".into());
        }
        self.media_tx
            .send(MediaCommand::Snapshot {
                camera_name: view.info.device.name.clone(),
                output: self.settings.output.clone(),
            })
            .map_err(|_| "媒体线程已停止".to_string())
    }

    /// Starts a recording with the current format and output settings.
    pub fn start_recording(&mut self) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法开始录制".into());
        }
        if self.closing {
            return Err("正在关闭摄像头，请稍候".into());
        }
        match &self.recording {
            RecordingPhase::Idle => {}
            RecordingPhase::Starting { .. } => return Err("录制正在启动，请稍候".into()),
            RecordingPhase::Recording { .. } => return Err("已经在录制中".into()),
            RecordingPhase::Stopping { .. } => return Err("正在保存上一段录制，请稍候".into()),
        }
        let view = match &self.camera {
            CameraPhase::Streaming(view) => view,
            CameraPhase::SwitchingFormat(_) => return Err("正在切换格式，请稍候".into()),
            CameraPhase::Opening { .. } => return Err("正在打开摄像头，请稍候".into()),
            CameraPhase::Closed => return Err("请先打开摄像头并等待预览画面".into()),
        };
        let Some(ffmpeg) = self.ffmpeg.as_ref() else {
            return Err(
                "未找到 FFmpeg，无法录制：请安装 FFmpeg 或设置 CAMERA_STUDIO_FFMPEG".into(),
            );
        };
        let codec = self.settings.output.video_codec;
        if !ffmpeg.supports(codec) {
            return Err(format!(
                "当前 FFmpeg 不支持 {} 编码，请更换编码器或安装支持该编码器的 FFmpeg",
                codec.label()
            ));
        }
        if view.format.width == 0 || view.format.height == 0 || view.format.fps == 0 {
            return Err("当前画面格式无效，无法录制".into());
        }
        let camera_name = view.info.device.name.clone();
        let format = view.format.clone();
        self.media_tx
            .send(MediaCommand::StartRecording {
                camera_name: camera_name.clone(),
                format: format.clone(),
                output: self.settings.output.clone(),
            })
            .map_err(|_| "媒体线程已停止".to_string())?;
        self.recording = RecordingPhase::Starting {
            camera_name,
            format,
        };
        Ok(())
    }

    /// Stops the active recording; the controller enters `Stopping` until the
    /// media worker reports `RecordingFinished`.
    pub fn stop_recording(&mut self) -> Result<(), String> {
        let phase = match &self.recording {
            RecordingPhase::Idle => return Err("当前没有正在进行的录制".into()),
            RecordingPhase::Starting { .. } => return Err("录制正在启动，请稍候".into()),
            RecordingPhase::Stopping { .. } => return Err("正在保存录制，请稍候".into()),
            RecordingPhase::Recording { path, stats, .. } => RecordingPhase::Stopping {
                path: Some(path.clone()),
                stats: stats.clone(),
            },
        };
        if self.media_tx.send(MediaCommand::StopRecording).is_err() {
            self.recording = RecordingPhase::Idle;
            return Err("媒体线程已停止，无法停止录制".into());
        }
        self.recording = phase;
        Ok(())
    }

    /// Updates the watermark. Rejected while recording. On validation failure
    /// the previous watermark stays active.
    pub fn update_watermark(&mut self, spec: WatermarkSpec) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法修改水印".into());
        }
        if self.recording.is_busy() {
            return Err("录制进行中：水印设置已锁定，请先停止录制".into());
        }
        let normalized = spec.normalized();
        camera_media::validate_watermark_spec(&normalized).map_err(|err| err.to_string())?;
        let camera_name = self.current_camera_name();
        self.media_tx
            .send(MediaCommand::SetWatermark {
                spec: normalized.clone(),
                camera_name,
            })
            .map_err(|_| "媒体线程已停止".to_string())?;
        if self.settings.watermark != normalized {
            self.settings.watermark = normalized;
            self.mark_settings_dirty();
        }
        Ok(())
    }

    /// Updates output preferences. Rejected while recording.
    pub fn update_output(&mut self, output: OutputSpec) -> Result<(), String> {
        if self.shutting_down {
            return Err("正在退出，无法修改输出设置".into());
        }
        if self.recording.is_busy() {
            return Err("录制进行中：输出设置已锁定，请先停止录制".into());
        }
        if output.output_dir.as_os_str().is_empty() {
            return Err("输出目录不能为空".into());
        }
        if output.file_name_template.trim().is_empty() {
            return Err("文件名模板不能为空".into());
        }
        let normalized = output.normalized();
        if self.settings.output != normalized {
            if let Err(err) = std::fs::create_dir_all(&normalized.output_dir) {
                tracing::debug!(%err, dir = %normalized.output_dir.display(), "无法预先创建输出目录");
            }
            self.settings.output = normalized;
            self.mark_settings_dirty();
        }
        Ok(())
    }

    // ------------------------------------------------------------------
    // Events, polling and settings persistence
    // ------------------------------------------------------------------

    /// Takes the newest composited preview frame, if a new one arrived since
    /// the last call.
    pub fn take_preview(&mut self) -> Option<Arc<Frame>> {
        self.preview.take()
    }

    /// Consumes pending events, expires toasts and flushes debounced settings.
    /// Returns true when observable state changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for _ in 0..MAX_EVENTS_PER_POLL {
            match self.events_rx.try_recv() {
                Ok(event) => {
                    self.handle_event(event);
                    changed = true;
                }
                Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => break,
            }
        }

        let now = Instant::now();
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.expires_at > now);
        if self.toasts.len() != before {
            changed = true;
        }

        if self.settings_dirty {
            let due = match self.last_settings_change {
                Some(last) => self.shutting_down || now.duration_since(last) >= SETTINGS_DEBOUNCE,
                None => true,
            };
            if due {
                self.flush_settings(true);
                changed = true;
            }
        }
        changed
    }

    /// Removes one toast (manual close in the UI).
    pub fn dismiss_toast(&mut self, id: u64) -> bool {
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.id != id);
        self.toasts.len() != before
    }

    /// Writes pending settings immediately. Errors are reported as a toast.
    pub fn save_settings_now(&mut self) -> bool {
        self.flush_settings(true)
    }

    fn mark_settings_dirty(&mut self) {
        self.settings_dirty = true;
        self.last_settings_change = Some(Instant::now());
    }

    /// Returns true when a save was attempted.
    fn flush_settings(&mut self, toast_on_error: bool) -> bool {
        if !self.settings_dirty {
            return false;
        }
        self.settings_dirty = false;
        self.last_settings_change = None;
        let Some(store) = &self.store else {
            // In-memory controller: nothing to write.
            return false;
        };
        match store.save(&self.settings) {
            Ok(()) => true,
            Err(err) => {
                tracing::warn!(%err, "保存设置失败");
                if toast_on_error {
                    let duration = ToastKind::Error.default_duration();
                    self.push_toast(ToastKind::Error, format!("保存设置失败：{err}"), duration);
                }
                true
            }
        }
    }

    fn push_toast(&mut self, kind: ToastKind, message: impl Into<String>, duration: Duration) {
        if self.toasts.len() >= MAX_TOASTS {
            let overflow = self.toasts.len() + 1 - MAX_TOASTS;
            self.toasts.drain(0..overflow);
        }
        self.next_toast_id = self.next_toast_id.wrapping_add(1);
        let now = Instant::now();
        self.toasts.push(Toast {
            id: self.next_toast_id,
            kind,
            message: message.into(),
            created_at: now,
            expires_at: now + duration,
            duration,
        });
    }

    fn toast(&mut self, kind: ToastKind, message: impl Into<String>) {
        let duration = kind.default_duration();
        self.push_toast(kind, message, duration);
    }

    fn set_selected(&mut self, id: Option<DeviceId>) {
        self.selected_device = id;
        let new_last = self
            .selected_device
            .as_ref()
            .map(|device| device.as_str().to_string());
        if self.settings.last_device_id != new_last {
            self.settings.last_device_id = new_last;
            self.mark_settings_dirty();
        }
    }

    fn reject_if_transitioning(&self) -> Result<(), String> {
        if self.closing {
            return Err("正在关闭摄像头，请稍候".into());
        }
        match &self.camera {
            CameraPhase::Opening { .. } => Err("正在打开摄像头，请稍候".into()),
            CameraPhase::SwitchingFormat(_) => Err("正在切换格式，请稍候".into()),
            _ => Ok(()),
        }
    }

    fn current_camera_name(&self) -> String {
        match &self.camera {
            CameraPhase::Streaming(view) | CameraPhase::SwitchingFormat(view) => {
                view.info.device.name.clone()
            }
            CameraPhase::Opening { device } => device.name.clone(),
            CameraPhase::Closed => String::new(),
        }
    }

    fn handle_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::DevicesLoaded(devices) => {
                self.devices_loading = false;
                self.devices_loaded_once = true;
                self.devices = devices;
                let selected_still_present = self
                    .selected_device
                    .as_ref()
                    .is_some_and(|id| self.devices.iter().any(|d| &d.id == id));
                if !selected_still_present {
                    let replacement = self.devices.first().map(|d| d.id.clone());
                    self.set_selected(replacement);
                }
            }
            AppEvent::DeviceListFailed(message) => {
                self.devices_loading = false;
                self.devices_loaded_once = true;
                if !self.shutting_down {
                    self.toast(ToastKind::Error, format!("无法获取摄像头列表：{message}"));
                }
            }
            AppEvent::CameraOpened(info) => {
                self.closing = false;
                self.camera_error = None;
                let view = CameraView {
                    format: info.format.clone(),
                    controls: info.capabilities.controls.clone(),
                    info: info.clone(),
                };
                self.camera = CameraPhase::Streaming(view);
                self.set_selected(Some(info.device.id.clone()));
                let camera_name = info.device.name.clone();
                let _ = self.media_tx.send(MediaCommand::SetWatermark {
                    spec: self.settings.watermark.clone(),
                    camera_name,
                });
            }
            AppEvent::CameraOpenFailed { device, error } => {
                self.closing = false;
                self.camera = CameraPhase::Closed;
                self.preview.clear();
                let _ = self.media_tx.send(MediaCommand::ClearFrame);
                let device_name = self
                    .devices
                    .iter()
                    .find(|d| d.id == device)
                    .map(|d| d.name.clone());
                self.camera_error = Some(CameraFailure {
                    device_id: device,
                    device_name,
                    error: error.clone(),
                });
                if !self.shutting_down {
                    self.toast(ToastKind::Error, format!("无法打开摄像头：{error}"));
                }
            }
            AppEvent::CameraClosed => {
                self.closing = false;
                self.camera = CameraPhase::Closed;
                self.camera_error = None;
                self.preview.clear();
                let _ = self.media_tx.send(MediaCommand::ClearFrame);
            }
            AppEvent::CameraInterrupted(error) => self.on_camera_interrupted(error),
            AppEvent::FormatChanged { format, controls } => {
                if let Some(mut view) = self.camera.view().cloned() {
                    view.format = format.clone();
                    view.info.format = format;
                    view.controls = controls.clone();
                    view.info.capabilities.controls = controls;
                    self.camera = CameraPhase::Streaming(view);
                }
            }
            AppEvent::FormatChangeFailed {
                requested,
                format,
                error,
                controls,
            } => {
                if let Some(mut view) = self.camera.view().cloned() {
                    view.format = format.clone();
                    view.info.format = format;
                    view.controls = controls.clone();
                    view.info.capabilities.controls = controls;
                    self.camera = CameraPhase::Streaming(view);
                }
                if !self.shutting_down {
                    self.toast(
                        ToastKind::Error,
                        format!("无法切换到 {}：{error}，已恢复原格式", requested.label()),
                    );
                }
            }
            AppEvent::ControlsUpdated(controls) => match &self.camera {
                CameraPhase::Streaming(view) => {
                    let mut view = view.clone();
                    view.info.capabilities.controls = controls.clone();
                    view.controls = controls;
                    self.camera = CameraPhase::Streaming(view);
                }
                CameraPhase::SwitchingFormat(view) => {
                    let mut view = view.clone();
                    view.info.capabilities.controls = controls.clone();
                    view.controls = controls;
                    self.camera = CameraPhase::SwitchingFormat(view);
                }
                _ => {}
            },
            AppEvent::ControlFailed { id, error } => {
                let label = self
                    .camera
                    .view()
                    .and_then(|view| view.controls.iter().find(|c| c.id == id))
                    .map(|c| c.label.clone())
                    .unwrap_or(id);
                if !self.shutting_down {
                    self.toast(ToastKind::Error, format!("无法设置“{label}”：{error}"));
                }
            }
            AppEvent::RecordingStarted { path, temp_path } => {
                tracing::debug!(
                    path = %path.display(),
                    temp = %temp_path.display(),
                    "录制已启动"
                );
                match &self.recording {
                    RecordingPhase::Starting { .. } => {
                        self.recording = RecordingPhase::Recording {
                            started_at: Instant::now(),
                            path: path.clone(),
                            stats: RecordingStats::default(),
                        };
                        if !self.shutting_down {
                            self.toast(
                                ToastKind::Success,
                                format!("开始录制：{}", file_name(&path)),
                            );
                        }
                    }
                    RecordingPhase::Stopping { stats, .. } => {
                        // Shutdown was requested while the recorder was still
                        // starting; the stop command is already queued behind
                        // the start command.
                        let stats = stats.clone();
                        self.recording = RecordingPhase::Stopping {
                            path: Some(path.clone()),
                            stats,
                        };
                    }
                    _ => {}
                }
            }
            AppEvent::RecordingStartFailed(message) => {
                let was_busy = self.recording.is_busy();
                self.recording = RecordingPhase::Idle;
                if self.shutting_down {
                    self.shutdown_ready = true;
                } else if was_busy {
                    self.toast(ToastKind::Error, format!("无法开始录制：{message}"));
                } else {
                    self.toast(ToastKind::Error, format!("录制启动失败：{message}"));
                }
            }
            AppEvent::RecordingProgress(stats) => match &mut self.recording {
                RecordingPhase::Recording { stats: current, .. }
                | RecordingPhase::Stopping { stats: current, .. } => *current = stats,
                _ => {}
            },
            AppEvent::RecordingFinished(result) => {
                let was_busy = self.recording.is_busy();
                self.recording = RecordingPhase::Idle;
                if self.shutting_down {
                    self.shutdown_ready = true;
                }
                if was_busy || self.shutting_down {
                    match result {
                        Ok(summary) => {
                            let warning = summary.warning.clone();
                            let path = summary.final_path.clone();
                            self.last_recording_summary = Some(summary);
                            self.toast(
                                ToastKind::Success,
                                format!("录制已保存：{}", file_name(&path)),
                            );
                            if let Some(warning) = warning {
                                self.push_toast(
                                    ToastKind::Warning,
                                    warning,
                                    DROPPED_FRAMES_TOAST_DURATION,
                                );
                            }
                        }
                        Err(error) => {
                            self.toast(ToastKind::Error, format!("录制失败：{error}"));
                        }
                    }
                }
            }
            AppEvent::SnapshotSaved { path } => {
                self.last_snapshot = Some(path.clone());
                if !self.shutting_down {
                    self.toast(
                        ToastKind::Success,
                        format!("已保存抓拍：{}", file_name(&path)),
                    );
                }
            }
            AppEvent::SnapshotFailed(message) => {
                if !self.shutting_down {
                    self.toast(ToastKind::Error, format!("抓拍失败：{message}"));
                }
            }
            AppEvent::WatermarkApplyFailed(message) => {
                if !self.shutting_down {
                    self.toast(ToastKind::Error, format!("水印更新失败：{message}"));
                }
            }
            AppEvent::MediaError(message) => {
                if !self.shutting_down {
                    self.toast(ToastKind::Error, message);
                }
            }
        }
    }

    fn on_camera_interrupted(&mut self, error: CoreError) {
        let device = self.camera.device().cloned();
        self.closing = false;
        self.camera = CameraPhase::Closed;
        self.preview.clear();
        let _ = self.media_tx.send(MediaCommand::ClearFrame);

        let device_id = device
            .as_ref()
            .map(|d| d.id.clone())
            .or_else(|| self.selected_device.clone())
            .unwrap_or_else(|| DeviceId::new(""));
        self.camera_error = Some(CameraFailure {
            device_id,
            device_name: device.map(|d| d.name),
            error: error.clone(),
        });
        if !self.shutting_down {
            self.toast(ToastKind::Error, format!("摄像头已断开：{error}"));
        }

        // A recording in flight must be finalized with the frames already
        // captured. The stop command is ordered after any StartRecording the
        // media worker has not processed yet.
        let stop_phase = match &self.recording {
            RecordingPhase::Starting { .. } => Some(RecordingPhase::Stopping {
                path: None,
                stats: RecordingStats::default(),
            }),
            RecordingPhase::Recording { path, stats, .. } => Some(RecordingPhase::Stopping {
                path: Some(path.clone()),
                stats: stats.clone(),
            }),
            _ => None,
        };
        if let Some(phase) = stop_phase {
            if self.media_tx.send(MediaCommand::StopRecording).is_err() {
                self.recording = RecordingPhase::Idle;
            } else {
                self.recording = phase;
            }
        }
    }

    // ------------------------------------------------------------------
    // Shutdown
    // ------------------------------------------------------------------

    /// Begins an orderly shutdown. If a recording is in flight the controller
    /// sends `StopRecording` and returns `false`; the caller keeps the UI open
    /// (showing the shutdown overlay) until [`shutdown_ready`](Self::shutdown_ready)
    /// becomes true. Returns `true` when there is nothing to wait for.
    pub fn begin_shutdown(&mut self) -> bool {
        self.shutdown_ready = false;
        self.shutting_down = true;

        let stop_phase = match &self.recording {
            RecordingPhase::Idle => {
                self.flush_settings(false);
                self.shutdown_ready = true;
                return true;
            }
            RecordingPhase::Stopping { .. } => return false,
            RecordingPhase::Starting { .. } => RecordingPhase::Stopping {
                path: None,
                stats: RecordingStats::default(),
            },
            RecordingPhase::Recording { path, stats, .. } => RecordingPhase::Stopping {
                path: Some(path.clone()),
                stats: stats.clone(),
            },
        };

        if self.media_tx.send(MediaCommand::StopRecording).is_err() {
            self.recording = RecordingPhase::Idle;
            self.shutdown_ready = true;
            return true;
        }
        self.recording = stop_phase;
        false
    }

    /// Blocking shutdown for the CLI and `on_exit`: waits up to `timeout` for
    /// the recording to finish, persists settings, stops both workers and
    /// joins them within the remaining budget. Idempotent.
    pub fn shutdown_blocking(&mut self, timeout: Duration) -> ShutdownReport {
        let deadline = Instant::now() + timeout;
        let mut timed_out = false;

        if !self.shutting_down {
            self.begin_shutdown();
        }

        // 1. Let an active recording finish.
        while self.recording.is_busy() && Instant::now() < deadline {
            self.poll();
            if self.recording.is_busy() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.poll();
        if self.recording.is_busy() {
            timed_out = true;
        }

        // 2. Persist settings unconditionally.
        if self.save_settings_now() {
            // flush_settings already reported errors via toast; nothing else.
        }

        // 3. Stop the workers.
        let _ = self.capture_tx.send(CaptureCommand::Shutdown);
        let _ = self.media_tx.send(MediaCommand::Shutdown);

        // 4. Join them within the remaining budget.
        if !timed_out {
            loop {
                let capture_done = self
                    .capture_join
                    .as_ref()
                    .is_none_or(|handle| handle.is_finished());
                let media_done = self
                    .media_join
                    .as_ref()
                    .is_none_or(|handle| handle.is_finished());
                if capture_done && media_done {
                    break;
                }
                if Instant::now() >= deadline {
                    timed_out = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(3));
            }
        }
        // Reap whatever finished; unfinished handles are detached so a stuck
        // device read can never block application exit.
        if self
            .capture_join
            .as_ref()
            .is_none_or(|handle| handle.is_finished())
        {
            if let Some(handle) = self.capture_join.take() {
                if handle.join().is_err() {
                    tracing::warn!("采集线程异常退出");
                }
            }
        }
        if self
            .media_join
            .as_ref()
            .is_none_or(|handle| handle.is_finished())
        {
            if let Some(handle) = self.media_join.take() {
                if handle.join().is_err() {
                    tracing::warn!("媒体线程异常退出");
                }
            }
        }

        self.shutting_down = true;
        self.shutdown_ready = true;
        self.shutdown_complete = true;

        ShutdownReport {
            clean: !timed_out,
            recording_finished: !self.recording.is_busy(),
            timed_out,
        }
    }
}

impl Drop for AppController {
    fn drop(&mut self) {
        if !self.shutdown_complete {
            let _ = self.shutdown_blocking(Duration::from_secs(15));
        }
    }
}

/// Loads settings from the store, turning corruption / read failures into
/// warnings and falling back to defaults.
fn load_initial_settings(
    store: &SettingsStore,
    startup_toasts: &mut Vec<(ToastKind, String)>,
) -> Settings {
    let settings = match store.load() {
        SettingsLoadOutcome::Loaded(settings) => settings.normalized(),
        SettingsLoadOutcome::Missing => Settings::default(),
        SettingsLoadOutcome::Recovered {
            settings,
            backup_path,
            error,
        } => {
            let message = match backup_path {
                Some(path) => format!("{error}，已备份为 {} 并恢复默认设置", path.display()),
                None => format!("{error}，已恢复默认设置"),
            };
            startup_toasts.push((ToastKind::Warning, message));
            settings.normalized()
        }
        SettingsLoadOutcome::ReadFailed { error } => {
            startup_toasts.push((ToastKind::Warning, format!("{error}，本次使用默认设置")));
            Settings::default()
        }
    };
    sanitize_initial_settings(settings, startup_toasts, true)
}

/// Normalizes settings, fills in the default output directory, drops a logo
/// that can no longer be loaded and optionally creates the output directory
/// (best effort).
fn sanitize_initial_settings(
    mut settings: Settings,
    startup_toasts: &mut Vec<(ToastKind, String)>,
    create_output_dir: bool,
) -> Settings {
    if settings.output.output_dir.as_os_str().is_empty() {
        settings.output.output_dir = default_output_dir();
    }
    settings = settings.normalized();

    // A logo from a previous session may have been moved or deleted.
    if let Some(path) = settings.watermark.image_path.clone() {
        if let Err(err) = load_logo_image(&path) {
            settings.watermark.image_path = None;
            settings.watermark = settings.watermark.normalized();
            startup_toasts.push((
                ToastKind::Warning,
                format!("已忽略无法读取的水印 Logo，文件可能已被移动或删除：{err}"),
            ));
        }
    }

    // Creating the output directory at startup is best effort; failure is
    // reported when a recording or snapshot is actually attempted. Read-only
    // CLI invocations (devices / probe) skip this step.
    if create_output_dir {
        if let Err(err) = std::fs::create_dir_all(&settings.output.output_dir) {
            tracing::warn!(
                %err,
                dir = %settings.output.output_dir.display(),
                "启动时无法创建输出目录"
            );
        }
    }
    settings
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
