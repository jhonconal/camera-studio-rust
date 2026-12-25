//! Shared test doubles and helpers for the camera-app integration tests.
#![allow(dead_code)]

use std::collections::HashSet;
use std::path::Path;
use std::process::Command;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use camera_app::{AppController, SettingsStore};
use camera_core::{
    CameraBackend, CameraCapabilities, CameraInfo, CameraSession, ControlDescriptor, ControlGroup,
    ControlKind, ControlOption, ControlValue, CoreError, DeviceId, DeviceInfo, FfmpegInfo, Frame,
    OutputSpec, PixelFormat, VideoFormat,
};
use camera_media::probe_ffmpeg;

pub const BRIGHTNESS: &str = "fake:brightness";
pub const CONTRAST: &str = "fake:contrast";
pub const AUTO_WB: &str = "fake:auto-wb";
pub const TEMPERATURE: &str = "fake:temperature";
pub const POWER_LINE: &str = "fake:power-line";

pub fn hd_format() -> VideoFormat {
    VideoFormat::new(PixelFormat::Mjpeg, 640, 360, 30)
}

pub fn sd_format() -> VideoFormat {
    VideoFormat::new(PixelFormat::Mjpeg, 320, 180, 30)
}

pub fn default_formats() -> Vec<VideoFormat> {
    vec![
        hd_format(),
        sd_format(),
        VideoFormat::new(PixelFormat::Yuyv, 320, 180, 30),
    ]
}

fn base_controls() -> Vec<ControlDescriptor> {
    vec![
        ControlDescriptor {
            id: BRIGHTNESS.into(),
            label: "亮度".into(),
            raw_name: "brightness".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Slider {
                value: 128,
                min: 0,
                max: 255,
                step: 1,
                default: 128,
                unit: String::new(),
            },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: CONTRAST.into(),
            label: "对比度".into(),
            raw_name: "contrast".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Slider {
                value: 32,
                min: 0,
                max: 64,
                step: 1,
                default: 32,
                unit: String::new(),
            },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: AUTO_WB.into(),
            label: "自动白平衡".into(),
            raw_name: "white_balance_automatic".into(),
            group: ControlGroup::WhiteBalance,
            kind: ControlKind::Toggle { value: true },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: TEMPERATURE.into(),
            label: "色温".into(),
            raw_name: "white_balance_temperature".into(),
            group: ControlGroup::WhiteBalance,
            kind: ControlKind::Slider {
                value: 4600,
                min: 2800,
                max: 6500,
                step: 1,
                default: 4600,
                unit: "K".into(),
            },
            inactive: true,
            read_only: false,
        },
        ControlDescriptor {
            id: POWER_LINE.into(),
            label: "防闪烁频率".into(),
            raw_name: "power_line_frequency".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Choice {
                value: 1,
                options: vec![
                    ControlOption {
                        value: 0,
                        label: "禁用".into(),
                    },
                    ControlOption {
                        value: 1,
                        label: "50 Hz".into(),
                    },
                    ControlOption {
                        value: 2,
                        label: "60 Hz".into(),
                    },
                ],
                default: 1,
            },
            inactive: false,
            read_only: false,
        },
    ]
}

pub struct FakeShared {
    pub devices: Vec<DeviceInfo>,
    pub formats: Vec<VideoFormat>,
    pub frame_delay: Duration,
    pub open_error: Option<CoreError>,
    pub fail_formats: HashSet<VideoFormat>,
    pub fail_all_formats: bool,
    pub fail_after_frames: Option<u64>,
    pub fail_controls: HashSet<String>,
    // Observability for assertions.
    pub open_calls: Vec<DeviceId>,
    pub control_writes: Vec<(String, ControlValue)>,
    pub sessions_closed: usize,
    pub set_format_calls: Vec<VideoFormat>,
    pub frames_produced: u64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Configurable in-memory camera backend.
#[derive(Clone)]
pub struct FakeBackend {
    shared: Arc<Mutex<FakeShared>>,
}

impl Default for FakeBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeBackend {
    /// Two cameras, like a typical laptop + USB camera setup.
    pub fn new() -> Self {
        let devices = vec![
            DeviceInfo {
                id: DeviceId::new("fake:0"),
                name: "测试摄像头".into(),
                backend: "Fake".into(),
                detail: Some("/dev/fake0".into()),
            },
            DeviceInfo {
                id: DeviceId::new("fake:1"),
                name: "测试 IR 摄像头".into(),
                backend: "Fake".into(),
                detail: Some("/dev/fake1".into()),
            },
        ];
        Self::with_devices(devices)
    }

    pub fn with_devices(devices: Vec<DeviceInfo>) -> Self {
        Self {
            shared: Arc::new(Mutex::new(FakeShared {
                devices,
                formats: default_formats(),
                frame_delay: Duration::from_millis(5),
                open_error: None,
                fail_formats: HashSet::new(),
                fail_all_formats: false,
                fail_after_frames: None,
                fail_controls: HashSet::new(),
                open_calls: Vec::new(),
                control_writes: Vec::new(),
                sessions_closed: 0,
                set_format_calls: Vec::new(),
                frames_produced: 0,
            })),
        }
    }

    pub fn shared(&self) -> Arc<Mutex<FakeShared>> {
        Arc::clone(&self.shared)
    }

    pub fn device_id(&self, index: usize) -> DeviceId {
        lock(&self.shared).devices[index].id.clone()
    }

    pub fn device_count(&self) -> usize {
        lock(&self.shared).devices.len()
    }

    pub fn set_frame_delay(&self, delay: Duration) {
        lock(&self.shared).frame_delay = delay;
    }

    pub fn set_open_error(&self, error: Option<CoreError>) {
        lock(&self.shared).open_error = error;
    }

    pub fn fail_format(&self, format: VideoFormat) {
        lock(&self.shared).fail_formats.insert(format);
    }

    pub fn clear_format_failures(&self) {
        let mut guard = lock(&self.shared);
        guard.fail_formats.clear();
        guard.fail_all_formats = false;
    }

    pub fn set_fail_all_formats(&self, fail: bool) {
        lock(&self.shared).fail_all_formats = fail;
    }

    pub fn set_fail_after_frames(&self, limit: Option<u64>) {
        lock(&self.shared).fail_after_frames = limit;
    }

    pub fn fail_control(&self, id: &str) {
        lock(&self.shared).fail_controls.insert(id.to_string());
    }

    pub fn control_writes(&self) -> Vec<(String, ControlValue)> {
        lock(&self.shared).control_writes.clone()
    }

    pub fn sessions_closed(&self) -> usize {
        lock(&self.shared).sessions_closed
    }

    pub fn open_calls(&self) -> Vec<DeviceId> {
        lock(&self.shared).open_calls.clone()
    }

    pub fn frames_produced(&self) -> u64 {
        lock(&self.shared).frames_produced
    }
}

impl CameraBackend for FakeBackend {
    fn backend_name(&self) -> &'static str {
        "fake"
    }

    fn list_devices(&self) -> Result<Vec<DeviceInfo>, CoreError> {
        Ok(lock(&self.shared).devices.clone())
    }

    fn open(
        &self,
        id: &DeviceId,
        _prefer: Option<&VideoFormat>,
    ) -> Result<Box<dyn CameraSession>, CoreError> {
        let mut guard = lock(&self.shared);
        guard.open_calls.push(id.clone());
        if let Some(error) = &guard.open_error {
            return Err(error.clone());
        }
        let Some(device) = guard.devices.iter().find(|d| &d.id == id).cloned() else {
            return Err(CoreError::DeviceNotFound(id.to_string()));
        };
        let formats = guard.formats.clone();
        let Some(format) = formats.first().cloned() else {
            return Err(CoreError::Unsupported("fake backend has no formats".into()));
        };
        drop(guard);
        Ok(Box::new(FakeSession {
            shared: Arc::clone(&self.shared),
            device,
            formats,
            format,
            controls: base_controls(),
            produced: 0,
            sequence: 0,
            next_frame_at: None,
        }))
    }
}

struct FakeSession {
    shared: Arc<Mutex<FakeShared>>,
    device: DeviceInfo,
    formats: Vec<VideoFormat>,
    format: VideoFormat,
    controls: Vec<ControlDescriptor>,
    produced: u64,
    sequence: u64,
    /// Deadline for the next frame so scheduling jitter does not accumulate
    /// and the fake camera sustains its advertised frame rate.
    next_frame_at: Option<Instant>,
}

impl Drop for FakeSession {
    fn drop(&mut self) {
        lock(&self.shared).sessions_closed += 1;
    }
}

impl CameraSession for FakeSession {
    fn info(&self) -> CameraInfo {
        CameraInfo {
            device: self.device.clone(),
            format: self.format.clone(),
            capabilities: CameraCapabilities {
                formats: self.formats.clone(),
                controls: self.controls.clone(),
            },
        }
    }

    fn format(&self) -> VideoFormat {
        self.format.clone()
    }

    fn capabilities(&self) -> &CameraCapabilities {
        // Used only by adapters outside the controller; nothing to return by
        // reference here without duplicating state, so tests never call it.
        unimplemented!("FakeSession::capabilities is not used by the controller")
    }

    fn set_format(&mut self, format: &VideoFormat) -> Result<Vec<ControlDescriptor>, CoreError> {
        {
            let mut guard = lock(&self.shared);
            guard.set_format_calls.push(format.clone());
            if guard.fail_all_formats || guard.fail_formats.contains(format) {
                return Err(CoreError::Unsupported(format!(
                    "模拟：驱动拒绝格式 {}",
                    format.label()
                )));
            }
        }
        if !self.formats.contains(format) {
            return Err(CoreError::Unsupported(format!(
                "摄像头不支持格式：{}",
                format.label()
            )));
        }
        self.format = format.clone();
        self.produced = 0;
        Ok(self.controls.clone())
    }

    fn controls(&self) -> &[ControlDescriptor] {
        &self.controls
    }

    fn set_control(
        &mut self,
        id: &str,
        value: ControlValue,
    ) -> Result<Vec<ControlDescriptor>, CoreError> {
        {
            let mut guard = lock(&self.shared);
            if guard.fail_controls.contains(id) {
                return Err(CoreError::Backend("模拟：控制写入失败".into()));
            }
            guard.control_writes.push((id.to_string(), value.clone()));
        }
        let Some(descriptor) = self.controls.iter_mut().find(|c| c.id == id) else {
            return Err(CoreError::Unsupported(format!("未知控制项：{id}")));
        };
        if descriptor.inactive {
            return Err(CoreError::Unsupported("当前自动模式下不可用".into()));
        }
        match (&mut descriptor.kind, value) {
            (ControlKind::Toggle { value }, ControlValue::Toggle(new_value)) => {
                *value = new_value;
            }
            (
                ControlKind::Slider {
                    value, min, max, ..
                },
                ControlValue::Integer(new_value),
            ) => {
                if new_value < *min || new_value > *max {
                    return Err(CoreError::InvalidInput("超出滑杆范围".into()));
                }
                *value = new_value;
            }
            (ControlKind::Choice { value, options, .. }, ControlValue::Integer(new_value)) => {
                if !options.iter().any(|option| option.value == new_value) {
                    return Err(CoreError::InvalidInput("无效的枚举值".into()));
                }
                *value = new_value;
            }
            _ => return Err(CoreError::InvalidInput("控制值类型不匹配".into())),
        }

        // Manual white balance controls are only active when auto mode is off.
        if id == AUTO_WB {
            let auto = self
                .controls
                .iter()
                .find(|c| c.id == AUTO_WB)
                .is_some_and(|c| matches!(c.kind, ControlKind::Toggle { value: true }));
            if let Some(temperature) = self.controls.iter_mut().find(|c| c.id == TEMPERATURE) {
                temperature.inactive = auto;
            }
        }
        Ok(self.controls.clone())
    }

    fn next_frame(&mut self) -> Result<Frame, CoreError> {
        let (delay, fail_after) = {
            let guard = lock(&self.shared);
            (guard.frame_delay, guard.fail_after_frames)
        };
        if let Some(limit) = fail_after {
            if self.produced >= limit {
                return Err(CoreError::Capture("模拟摄像头断开".into()));
            }
        }
        if !delay.is_zero() {
            // Deadline-based pacing: catch up after a scheduling hiccup instead
            // of adding the delay on top of it.
            let now = Instant::now();
            let target = *self.next_frame_at.get_or_insert(now);
            if target > now {
                std::thread::sleep(target - now);
            }
            let after = Instant::now();
            let next = target + delay;
            self.next_frame_at = Some(if next > after { next } else { after });
        }
        self.produced += 1;
        self.sequence += 1;
        lock(&self.shared).frames_produced += 1;
        Ok(make_frame(
            self.sequence,
            self.format.width,
            self.format.height,
        ))
    }
}

/// Deterministic gradient frame (identical regardless of sequence, so tests
/// can compare snapshots pixel by pixel outside the watermark area).
pub fn make_frame(sequence: u64, width: u32, height: u32) -> Frame {
    let mut pixels = vec![0u8; (width as usize) * (height as usize) * 4];
    for y in 0..height {
        let green = (y * 255 / height.max(1)) as u8;
        for x in 0..width {
            let index = ((y * width + x) * 4) as usize;
            pixels[index] = (x * 255 / width.max(1)) as u8;
            pixels[index + 1] = green;
            pixels[index + 2] = 96;
            pixels[index + 3] = 255;
        }
    }
    Frame::new(sequence, SystemTime::now(), width, height, pixels).unwrap()
}

pub fn real_ffmpeg() -> Option<FfmpegInfo> {
    probe_ffmpeg()
}

pub fn output_to(dir: &Path, template: &str) -> OutputSpec {
    OutputSpec {
        output_dir: dir.to_path_buf(),
        file_name_template: template.to_string(),
        ..OutputSpec::default()
    }
}

pub fn new_controller(
    backend: &FakeBackend,
    config_dir: &Path,
    ffmpeg: Option<FfmpegInfo>,
) -> AppController {
    AppController::with_dependencies(
        Arc::new(backend.clone()),
        SettingsStore::new(config_dir.join("settings.json")),
        ffmpeg,
    )
}

pub fn wait_until(
    controller: &mut AppController,
    timeout: Duration,
    mut condition: impl FnMut(&AppController) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        controller.poll();
        if condition(controller) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Polls the controller for a fixed amount of wall-clock time.
pub fn pump_for(controller: &mut AppController, duration: Duration) {
    let deadline = Instant::now() + duration;
    loop {
        controller.poll();
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(2).min(deadline - now));
    }
}

/// Refreshes the device list, opens the first camera and waits for Streaming.
pub fn open_first(controller: &mut AppController) -> DeviceId {
    controller.refresh_devices().unwrap();
    assert!(
        wait_until(controller, Duration::from_secs(3), |c| {
            c.devices_loaded_once() && !c.devices_loading()
        }),
        "device list did not load"
    );
    let id = controller.devices()[0].id.clone();
    controller.open_device(&id).unwrap();
    assert!(
        wait_until(controller, Duration::from_secs(3), |c| {
            c.camera_phase().is_streaming()
        }),
        "camera did not reach Streaming, error: {:?}",
        controller.camera_error().map(|f| f.error.to_string())
    );
    id
}

/// Runs ffprobe and returns its JSON output, or `None` when unavailable.
pub fn ffprobe(path: &Path) -> Option<serde_json::Value> {
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,width,height,pix_fmt,r_frame_rate,avg_frame_rate:format=format_name,duration",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .ok()?;
    if !output.status.success() {
        eprintln!(
            "ffprobe failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

/// Lists files in `dir` whose name ends with `.part`.
pub fn part_files(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".part"))
        .collect()
}

/// Serializes FFmpeg-spawning integration tests so concurrent test threads do
/// not saturate the CPU and cause spurious dropped frames.
pub fn lock_ffmpeg_test() -> MutexGuard<'static, ()> {
    static FFMPEG_TEST_LOCK: Mutex<()> = Mutex::new(());
    FFMPEG_TEST_LOCK
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}
