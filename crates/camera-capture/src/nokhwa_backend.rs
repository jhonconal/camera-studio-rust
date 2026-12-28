//! nokhwa-backed implementation of the capture port.
//!
//! nokhwa handles device access and frame decoding on every platform. On Linux
//! we additionally filter `/dev/video*` nodes and read/write V4L2 controls
//! natively (see `linux.rs`); other platforms rely on nokhwa's portable
//! control abstraction.

use std::collections::BTreeMap;
use std::time::SystemTime;

use camera_core::{
    CameraBackend, CameraCapabilities, CameraInfo, CameraSession, ControlDescriptor, ControlKind,
    ControlOption, ControlValue, CoreError, DeviceId, DeviceInfo, Frame, PixelFormat, VideoFormat,
};
use nokhwa::pixel_format::{FormatDecoder, RgbAFormat};
#[cfg(not(target_os = "linux"))]
use nokhwa::utils::ApiBackend;
use nokhwa::utils::{
    CameraControl, CameraFormat, CameraIndex, ControlValueDescription, ControlValueSetter,
    FrameFormat, KnownCameraControl, KnownCameraControlFlag, RequestedFormat, RequestedFormatType,
};
use nokhwa::Camera;

use crate::labels;
use crate::prefer::{select_preferred_format, sort_formats};

const PREFIX: &str = "nokhwa:";

/// The default capture backend for every supported operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct NokhwaBackend;

impl NokhwaBackend {
    pub fn new() -> Self {
        Self
    }
}

impl CameraBackend for NokhwaBackend {
    fn backend_name(&self) -> &'static str {
        "nokhwa"
    }

    fn list_devices(&self) -> Result<Vec<DeviceInfo>, CoreError> {
        #[cfg(target_os = "linux")]
        {
            crate::linux::list_capture_devices()
        }
        #[cfg(not(target_os = "linux"))]
        {
            let infos = nokhwa::query(ApiBackend::Auto).map_err(map_nokhwa_error)?;
            Ok(infos.into_iter().map(device_info_from_nokhwa).collect())
        }
    }

    fn open(
        &self,
        id: &DeviceId,
        prefer: Option<&VideoFormat>,
    ) -> Result<Box<dyn CameraSession>, CoreError> {
        let index = parse_camera_index(id)?;

        #[cfg(target_os = "linux")]
        if let CameraIndex::Index(number) = &index {
            if !crate::linux::is_capture_index(*number) {
                return Err(CoreError::DeviceNotFound(format!(
                    "{} 不是可采集视频的设备节点",
                    id
                )));
            }
        }

        let request = RequestedFormat::with_formats(
            RequestedFormatType::AbsoluteHighestResolution,
            RgbAFormat::FORMATS,
        );
        let camera = Camera::new(index.clone(), request).map_err(|err| {
            let mapped = map_nokhwa_error(err);
            match mapped {
                CoreError::Backend(message) => {
                    CoreError::DeviceNotFound(format!("无法打开摄像头 {id}：{message}"))
                }
                other => other,
            }
        })?;

        let session = NokhwaSession::open(camera, id.clone(), index, prefer)?;
        Ok(Box::new(session))
    }
}

fn parse_camera_index(id: &DeviceId) -> Result<CameraIndex, CoreError> {
    let raw = id
        .as_str()
        .strip_prefix(PREFIX)
        .ok_or_else(|| CoreError::DeviceNotFound(format!("无法识别的设备 ID：{id}")))?;
    if raw.is_empty() {
        return Err(CoreError::DeviceNotFound(format!(
            "无法识别的设备 ID：{id}"
        )));
    }
    match raw.parse::<u32>() {
        Ok(number) => Ok(CameraIndex::Index(number)),
        Err(_) => Ok(CameraIndex::String(raw.to_string())),
    }
}

fn device_detail(info: &nokhwa::utils::CameraInfo) -> Option<String> {
    let mut parts = Vec::new();
    let description = info.description().trim().to_string();
    let misc = info.misc().trim().to_string();
    if !description.is_empty() {
        parts.push(description);
    }
    if !misc.is_empty() {
        parts.push(misc);
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" · "))
    }
}

fn backend_label() -> &'static str {
    if cfg!(target_os = "linux") {
        "V4L2"
    } else if cfg!(target_os = "macos") {
        "AVFoundation"
    } else if cfg!(target_os = "windows") {
        "MediaFoundation"
    } else {
        "nokhwa"
    }
}

#[cfg(not(target_os = "linux"))]
fn device_info_from_nokhwa(info: nokhwa::utils::CameraInfo) -> DeviceInfo {
    let index = info.index().as_string();
    let human = info.human_name();
    let name = if human.trim().is_empty() {
        format!("摄像头 {index}")
    } else {
        human.trim().to_string()
    };
    DeviceInfo {
        id: DeviceId::new(format!("{PREFIX}{index}")),
        name,
        backend: backend_label().to_string(),
        detail: device_detail(&info),
    }
}

fn frame_format_to_pixel(format: FrameFormat) -> Option<PixelFormat> {
    match format {
        FrameFormat::MJPEG => Some(PixelFormat::Mjpeg),
        FrameFormat::YUYV => Some(PixelFormat::Yuyv),
        FrameFormat::NV12 => Some(PixelFormat::Nv12),
        FrameFormat::GRAY => Some(PixelFormat::Gray),
        FrameFormat::RAWRGB => Some(PixelFormat::RawRgb),
        FrameFormat::RAWBGR => Some(PixelFormat::RawBgr),
    }
}

fn pixel_to_frame_format(pixel: &PixelFormat) -> Option<FrameFormat> {
    match pixel {
        PixelFormat::Mjpeg => Some(FrameFormat::MJPEG),
        PixelFormat::Yuyv => Some(FrameFormat::YUYV),
        PixelFormat::Nv12 => Some(FrameFormat::NV12),
        PixelFormat::Gray => Some(FrameFormat::GRAY),
        PixelFormat::RawRgb => Some(FrameFormat::RAWRGB),
        PixelFormat::RawBgr => Some(FrameFormat::RAWBGR),
        PixelFormat::Unknown(_) => None,
    }
}

fn is_decodable_color_format(format: FrameFormat) -> bool {
    RgbAFormat::FORMATS.contains(&format)
}

fn video_format_from_camera_format(format: &CameraFormat) -> Option<VideoFormat> {
    let pixel = frame_format_to_pixel(format.format())?;
    if format.width() == 0 || format.height() == 0 {
        return None;
    }
    Some(VideoFormat::new(
        pixel,
        format.width(),
        format.height(),
        format.frame_rate(),
    ))
}

fn camera_format_from_video(format: &VideoFormat) -> Result<CameraFormat, CoreError> {
    let frame_format = pixel_to_frame_format(&format.pixel_format).ok_or_else(|| {
        CoreError::Unsupported(format!("不支持的像素格式：{}", format.pixel_format))
    })?;
    Ok(CameraFormat::new_from(
        format.width,
        format.height,
        frame_format,
        format.fps,
    ))
}

fn map_nokhwa_error(err: nokhwa::NokhwaError) -> CoreError {
    let text = err.to_string();
    let lower = text.to_ascii_lowercase();
    if lower.contains("permission denied")
        || lower.contains("operation not permitted")
        || lower.contains("access is denied")
        || lower.contains("not authorized")
    {
        return CoreError::PermissionDenied(text);
    }
    if lower.contains("busy")
        || lower.contains("resource temporarily unavailable")
        || lower.contains("in use")
        || lower.contains("being used")
    {
        return CoreError::Busy(text);
    }
    if lower.contains("no such file")
        || lower.contains("not found")
        || lower.contains("no device")
        || lower.contains("device not found")
    {
        return CoreError::DeviceNotFound(text);
    }
    match err {
        nokhwa::NokhwaError::ReadFrameError(_) | nokhwa::NokhwaError::ProcessFrameError { .. } => {
            CoreError::Capture(text)
        }
        nokhwa::NokhwaError::UnsupportedOperationError(_)
        | nokhwa::NokhwaError::NotImplementedError(_) => CoreError::Unsupported(text),
        _ => CoreError::Backend(text),
    }
}

fn nokhwa_control_to_descriptor(
    control: &CameraControl,
) -> Option<(ControlDescriptor, KnownCameraControl)> {
    let known = control.control();
    let debug_name = format!("{known:?}");
    let (label, group, _) = labels::known_meta(&debug_name);
    let raw_name = control.name().to_string();
    let kind = match control.description() {
        ControlValueDescription::Boolean { value, .. } => ControlKind::Toggle { value: *value },
        ControlValueDescription::IntegerRange {
            min,
            max,
            value,
            step,
            default,
        } => {
            if *min == 0 && *max == 1 {
                ControlKind::Toggle { value: *value != 0 }
            } else {
                ControlKind::Slider {
                    value: (*value).clamp(*min, *max),
                    min: *min,
                    max: *max,
                    step: if *step <= 0 { 1 } else { *step },
                    default: (*default).clamp(*min, *max),
                    unit: String::new(),
                }
            }
        }
        ControlValueDescription::Integer {
            value,
            default,
            step,
        } => ControlKind::Slider {
            value: *value,
            min: 0,
            max: (*value).max(*default).max(100),
            step: if *step <= 0 { 1 } else { *step },
            default: *default,
            unit: String::new(),
        },
        ControlValueDescription::Enum {
            value,
            possible,
            default,
        } => {
            if possible.is_empty() {
                return None;
            }
            let options: Vec<ControlOption> = possible
                .iter()
                .map(|option| ControlOption {
                    value: *option,
                    label: option.to_string(),
                })
                .collect();
            let current = if options.iter().any(|o| o.value == *value) {
                *value
            } else {
                options[0].value
            };
            ControlKind::Choice {
                value: current,
                options,
                default: *default,
            }
        }
        _ => return None,
    };
    let flags = control.flag();
    let inactive = !control.active() || flags.contains(&KnownCameraControlFlag::Disabled);
    let read_only = flags.contains(&KnownCameraControlFlag::ReadOnly);
    let id = format!("nokhwa:{debug_name}");
    Some((
        ControlDescriptor {
            id,
            label,
            raw_name,
            group,
            kind,
            inactive,
            read_only,
        },
        known,
    ))
}

struct Ordered<T> {
    order: (u8, u8, u32),
    value: T,
}

/// An opened nokhwa camera plus Camera Studio's cached capabilities.
struct NokhwaSession {
    camera: Camera,
    device: DeviceInfo,
    format: VideoFormat,
    capabilities: CameraCapabilities,
    sequence: u64,
    /// Maps `nokhwa:<KnownCameraControl>` IDs to nokhwa's control enum.
    nokhwa_ids: BTreeMap<String, KnownCameraControl>,
    /// On Linux: path to the V4L2 node used for native control access.
    #[cfg(target_os = "linux")]
    control_path: Option<std::path::PathBuf>,
}

impl NokhwaSession {
    fn open(
        mut camera: Camera,
        requested_id: DeviceId,
        requested_index: CameraIndex,
        prefer: Option<&VideoFormat>,
    ) -> Result<Self, CoreError> {
        let initial_camera_format = camera.camera_format();
        let mut formats = enumerate_formats(&mut camera);
        let current_video = video_format_from_camera_format(&initial_camera_format);

        if let Some(current) = &current_video {
            if !formats.contains(current) {
                formats.push(current.clone());
            }
        }
        sort_formats(&mut formats);
        if formats.is_empty() {
            return Err(CoreError::Unsupported(
                "摄像头没有可解码的视频格式（需要 MJPEG / YUYV / NV12 / RGB 之一）".into(),
            ));
        }

        // Choose the format to stream with.
        let explicit = prefer.and_then(|wanted| formats.iter().find(|f| *f == wanted).cloned());
        if prefer.is_some() && explicit.is_none() {
            return Err(CoreError::Unsupported(format!(
                "摄像头不支持请求的格式：{}",
                prefer.map(VideoFormat::label).unwrap_or_default()
            )));
        }
        let target = explicit
            .clone()
            .or_else(|| select_preferred_format(&formats))
            .unwrap_or_else(|| formats[0].clone());

        let mut selected = target.clone();
        if Some(&target) != current_video.as_ref() {
            match apply_camera_format(&mut camera, &target) {
                Ok(()) => {}
                Err(err) if prefer.is_some() => return Err(err),
                Err(err) => {
                    tracing::warn!(%err, "无法切换到首选格式，保留摄像头当前格式");
                    selected = current_video.clone().unwrap_or_else(|| formats[0].clone());
                    // Make sure the format cache matches what is active.
                    restore_initial_format(&mut camera, initial_camera_format);
                }
            }
        }

        if let Err(err) = camera.open_stream() {
            if prefer.is_none() && Some(&selected) != current_video.as_ref() {
                // Last-resort fallback to the format the camera opened with.
                tracing::warn!(%err, "打开首选格式的视频流失败，回退到原始格式");
                if let Some(original) = &current_video {
                    let _ = camera.stop_stream();
                    restore_initial_format(&mut camera, initial_camera_format);
                    selected = original.clone();
                    camera.open_stream().map_err(map_nokhwa_error)?;
                } else {
                    return Err(map_nokhwa_error(err));
                }
            } else {
                return Err(map_nokhwa_error(err).into_stream_error());
            }
        }

        let actual_camera_format = camera.camera_format();
        let actual = video_format_from_camera_format(&actual_camera_format)
            .unwrap_or_else(|| selected.clone());
        if !formats.contains(&actual) {
            formats.push(actual.clone());
            sort_formats(&mut formats);
        }

        let raw_info = camera.info();
        let human_name = raw_info.human_name();
        let name = if human_name.trim().is_empty() {
            format!("摄像头 {}", requested_index.as_string())
        } else {
            human_name.trim().to_string()
        };
        let mut detail_parts: Vec<String> = Vec::new();
        #[cfg(target_os = "linux")]
        if let CameraIndex::Index(number) = &requested_index {
            detail_parts.push(crate::linux::device_path(*number).display().to_string());
        }
        if let Some(extra) = device_detail(raw_info) {
            detail_parts.push(extra);
        }
        let device = DeviceInfo {
            id: requested_id,
            name,
            backend: backend_label().to_string(),
            detail: if detail_parts.is_empty() {
                None
            } else {
                Some(detail_parts.join(" · "))
            },
        };

        let mut session = Self {
            camera,
            device,
            format: actual,
            capabilities: CameraCapabilities {
                formats,
                controls: Vec::new(),
            },
            sequence: 0,
            nokhwa_ids: BTreeMap::new(),
            #[cfg(target_os = "linux")]
            control_path: match &requested_index {
                CameraIndex::Index(number) => Some(crate::linux::device_path(*number)),
                _ => None,
            },
        };
        session.refresh_controls();
        Ok(session)
    }

    /// Re-enumerates controls after a control or format change. On Linux V4L2
    /// is tried first; if the control handle cannot be used we fall back to
    /// nokhwa's portable controls.
    fn refresh_controls(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(path) = self.control_path.clone() {
            match crate::linux::read_controls(&path) {
                Ok(controls) => {
                    self.capabilities.controls = controls;
                    self.nokhwa_ids.clear();
                    return;
                }
                Err(err) => {
                    tracing::warn!(%err, path = %path.display(), "V4L2 控制项读取失败，回退到 nokhwa 控制项");
                    self.control_path = None;
                }
            }
        }

        self.nokhwa_ids.clear();
        let result = self.camera.camera_controls();
        let mut ordered: Vec<Ordered<ControlDescriptor>> = Vec::new();
        match result {
            Ok(controls) => {
                for control in controls {
                    let known = control.control();
                    let debug_name = format!("{known:?}");
                    if let Some((descriptor, known)) = nokhwa_control_to_descriptor(&control) {
                        let (_, _, (group_order, local_order)) = labels::known_meta(&debug_name);
                        let raw_id = match known {
                            KnownCameraControl::Other(id) => (id & 0xFFFF_FFFF) as u32,
                            _ => 0,
                        };
                        ordered.push(Ordered {
                            order: (group_order, local_order, raw_id),
                            value: descriptor,
                        });
                        self.nokhwa_ids
                            .insert(format!("nokhwa:{debug_name}"), known);
                    }
                }
            }
            Err(err) => {
                tracing::warn!(%err, "nokhwa 控制项读取失败");
            }
        }
        ordered.sort_by_key(|item| item.order);
        self.capabilities.controls = ordered.into_iter().map(|item| item.value).collect();
    }

    fn validate_and_apply_control(
        &mut self,
        id: &str,
        value: &ControlValue,
    ) -> Result<(), CoreError> {
        let Some(current) = self.capabilities.controls.iter().find(|c| c.id == id) else {
            return Err(CoreError::Unsupported(format!("未知的控制项：{id}")));
        };
        if current.read_only {
            return Err(CoreError::Unsupported(format!(
                "“{}”是只读控制项，无法修改",
                current.label
            )));
        }
        if current.inactive {
            return Err(CoreError::Unsupported(format!(
                "“{}”在当前自动模式下不可用",
                current.label
            )));
        }

        match (&current.kind, value) {
            (ControlKind::Toggle { .. }, ControlValue::Toggle(_)) => {}
            (ControlKind::Toggle { .. }, ControlValue::Integer(number)) => {
                if *number != 0 && *number != 1 {
                    return Err(CoreError::InvalidInput(format!(
                        "“{}”只接受开关值",
                        current.label
                    )));
                }
            }
            (ControlKind::Slider { min, max, .. }, ControlValue::Integer(number)) => {
                if number < min || number > max {
                    return Err(CoreError::InvalidInput(format!(
                        "“{}”的取值必须在 {min} 到 {max} 之间",
                        current.label
                    )));
                }
            }
            (ControlKind::Choice { options, .. }, ControlValue::Integer(number)) => {
                if !options.iter().any(|option| option.value == *number) {
                    return Err(CoreError::InvalidInput(format!(
                        "“{}”不接受选项值 {number}",
                        current.label
                    )));
                }
            }
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "“{}”的控制值类型不匹配",
                    current.label
                )));
            }
        }

        if let Some(hex) = id.strip_prefix("v4l2:") {
            #[cfg(target_os = "linux")]
            {
                let raw_id = u32::from_str_radix(hex.trim_start_matches("0x"), 16)
                    .map_err(|_| CoreError::Unsupported(format!("无效的控制项 ID：{id}")))?;
                let path = self.control_path.clone().ok_or_else(|| {
                    CoreError::Unsupported("当前摄像头无法通过 V4L2 写入控制项".into())
                })?;
                let write_value = match (&current.kind, value) {
                    (ControlKind::Toggle { .. }, ControlValue::Toggle(flag)) => {
                        ControlValue::Toggle(*flag)
                    }
                    (ControlKind::Toggle { .. }, ControlValue::Integer(number)) => {
                        ControlValue::Toggle(*number != 0)
                    }
                    (_, ControlValue::Integer(number)) => ControlValue::Integer(*number),
                    _ => value.clone(),
                };
                crate::linux::write_control(&path, raw_id, &write_value)?;
                return Ok(());
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = hex;
                return Err(CoreError::Unsupported(
                    "V4L2 控制项仅在 Linux 上可用".into(),
                ));
            }
        }

        let known = *self
            .nokhwa_ids
            .get(id)
            .ok_or_else(|| CoreError::Unsupported(format!("当前摄像头无法写入控制项：{id}")))?;
        let setter = match (&current.kind, value) {
            (ControlKind::Toggle { .. }, ControlValue::Toggle(flag)) => {
                ControlValueSetter::Boolean(*flag)
            }
            (ControlKind::Toggle { .. }, ControlValue::Integer(number)) => {
                ControlValueSetter::Boolean(*number != 0)
            }
            (ControlKind::Choice { .. }, ControlValue::Integer(number)) => {
                ControlValueSetter::EnumValue(*number)
            }
            (ControlKind::Slider { .. }, ControlValue::Integer(number)) => {
                ControlValueSetter::Integer(*number)
            }
            _ => {
                return Err(CoreError::InvalidInput(format!(
                    "“{}”的控制值类型不匹配",
                    current.label
                )));
            }
        };
        self.camera
            .set_camera_control(known, setter)
            .map_err(|err| {
                let mapped = map_nokhwa_error(err);
                match mapped {
                    CoreError::Unsupported(_) => {
                        CoreError::Unsupported(format!("无法设置“{}”", current.label))
                    }
                    other => other,
                }
            })
    }
}

trait StreamErrorExt {
    fn into_stream_error(self) -> CoreError;
}

impl StreamErrorExt for CoreError {
    fn into_stream_error(self) -> CoreError {
        match self {
            CoreError::Backend(message) => CoreError::Capture(message),
            other => other,
        }
    }
}

fn enumerate_formats(camera: &mut Camera) -> Vec<VideoFormat> {
    match camera.compatible_camera_formats() {
        Ok(formats) => {
            let mut mapped: Vec<VideoFormat> = formats
                .iter()
                .filter(|format| is_decodable_color_format(format.format()))
                .filter_map(video_format_from_camera_format)
                .filter(|format| format.fps > 0)
                .collect();
            sort_formats(&mut mapped);
            mapped
        }
        Err(err) => {
            tracing::warn!(%err, "无法枚举摄像头格式，仅使用当前格式");
            Vec::new()
        }
    }
}

// nokhwa marks `set_camera_format` deprecated in favour of `set_camera_requset`,
// which re-queries and "fulfills" a request. We already enumerated the exact
// capability, and asking for an exact format again is slower and can fail on
// drivers whose queries are flaky, so the direct setter is the right call.
#[allow(deprecated)]
fn apply_camera_format(camera: &mut Camera, format: &VideoFormat) -> Result<(), CoreError> {
    let camera_format = camera_format_from_video(format)?;
    camera
        .set_camera_format(camera_format)
        .map_err(|err| map_nokhwa_error(err).into_stream_error())
}

#[allow(deprecated)]
fn restore_initial_format(camera: &mut Camera, initial: CameraFormat) {
    let _ = camera.set_camera_format(initial);
}

impl CameraSession for NokhwaSession {
    fn info(&self) -> CameraInfo {
        CameraInfo {
            device: self.device.clone(),
            format: self.format.clone(),
            capabilities: self.capabilities.clone(),
        }
    }

    fn format(&self) -> VideoFormat {
        self.format.clone()
    }

    fn capabilities(&self) -> &CameraCapabilities {
        &self.capabilities
    }

    fn set_format(&mut self, format: &VideoFormat) -> Result<Vec<ControlDescriptor>, CoreError> {
        if !self.capabilities.formats.contains(format) {
            return Err(CoreError::Unsupported(format!(
                "摄像头不支持格式：{}",
                format.label()
            )));
        }
        if format == &self.format && self.camera.is_stream_open() {
            return Ok(self.capabilities.controls.clone());
        }
        if self.camera.is_stream_open() {
            self.camera.stop_stream().map_err(|err| {
                let mapped = map_nokhwa_error(err);
                CoreError::Capture(format!("切换格式前无法停止当前视频流：{mapped}"))
            })?;
        }
        apply_camera_format(&mut self.camera, format)?;
        self.camera.open_stream().map_err(|err| {
            let mapped = map_nokhwa_error(err);
            CoreError::Capture(format!("切换格式后无法重新打开视频流：{mapped}"))
        })?;
        let actual = video_format_from_camera_format(&self.camera.camera_format())
            .unwrap_or_else(|| format.clone());
        self.format = actual.clone();
        if !self.capabilities.formats.contains(&actual) {
            self.capabilities.formats.push(actual);
            sort_formats(&mut self.capabilities.formats);
        }
        self.sequence = 0;
        self.refresh_controls();
        Ok(self.capabilities.controls.clone())
    }

    fn controls(&self) -> &[ControlDescriptor] {
        &self.capabilities.controls
    }

    fn set_control(
        &mut self,
        id: &str,
        value: ControlValue,
    ) -> Result<Vec<ControlDescriptor>, CoreError> {
        self.validate_and_apply_control(id, &value)?;
        self.refresh_controls();
        Ok(self.capabilities.controls.clone())
    }

    fn next_frame(&mut self) -> Result<Frame, CoreError> {
        let buffer = self
            .camera
            .frame()
            .map_err(|err| match map_nokhwa_error(err) {
                CoreError::Capture(message) => CoreError::Capture(message),
                other => CoreError::Capture(other.to_string()),
            })?;
        let decoded = buffer.decode_image::<RgbAFormat>().map_err(|err| {
            CoreError::Capture(format!(
                "无法将 {:?} 画面解码为 RGBA：{err}",
                buffer.source_frame_format()
            ))
        })?;
        let (width, height) = decoded.dimensions();
        let mut pixels = decoded.into_raw();
        let expected = width as usize * height as usize * 4;
        if pixels.len() > expected {
            // On macOS AVFoundation, nokhwa uses CVPixelBufferGetDataSize which may
            // include trailing padding/alignment bytes past width * height (e.g.
            // 1845760 vs 1843200 bytes for 1280x720 YUYV, producing 3691520 RGBA
            // bytes instead of 3686400). ImageBuffer::from_raw accepts oversized
            // Vecs, so trim the trailing padding before Frame's strict check.
            tracing::trace!(
                width,
                height,
                actual = pixels.len(),
                expected,
                "截断解码后 RGBA 缓冲区末尾的对齐填充字节"
            );
            pixels.truncate(expected);
        }
        self.sequence = self.sequence.wrapping_add(1);
        Frame::new(self.sequence, SystemTime::now(), width, height, pixels)
            .map_err(|err| CoreError::Capture(err.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_ids() {
        assert_eq!(
            parse_camera_index(&DeviceId::new("nokhwa:0")).unwrap(),
            CameraIndex::Index(0)
        );
        assert_eq!(
            parse_camera_index(&DeviceId::new("nokhwa:cam-a")).unwrap(),
            CameraIndex::String("cam-a".into())
        );
        assert!(parse_camera_index(&DeviceId::new("bogus")).is_err());
        assert!(parse_camera_index(&DeviceId::new("nokhwa:")).is_err());
    }

    #[test]
    fn pixel_and_frame_formats_roundtrip() {
        for format in [
            FrameFormat::MJPEG,
            FrameFormat::YUYV,
            FrameFormat::NV12,
            FrameFormat::RAWRGB,
            FrameFormat::RAWBGR,
        ] {
            let pixel = frame_format_to_pixel(format).unwrap();
            assert_eq!(pixel_to_frame_format(&pixel), Some(format));
            assert!(is_decodable_color_format(format));
        }
        assert!(!is_decodable_color_format(FrameFormat::GRAY));
    }

    #[test]
    fn camera_format_conversion_keeps_values() {
        let video = VideoFormat::new(PixelFormat::Mjpeg, 1920, 1080, 30);
        let camera_format = camera_format_from_video(&video).unwrap();
        assert_eq!(camera_format.width(), 1920);
        assert_eq!(camera_format.height(), 1080);
        assert_eq!(camera_format.frame_rate(), 30);
        assert_eq!(video_format_from_camera_format(&camera_format), Some(video));
        assert!(camera_format_from_video(&VideoFormat::new(
            PixelFormat::Unknown("XY".into()),
            1,
            1,
            1
        ))
        .is_err());
    }

    #[test]
    fn permission_errors_map_to_permission_denied() {
        let err = nokhwa::NokhwaError::OpenDeviceError(
            "0".into(),
            "Permission denied (os error 13)".into(),
        );
        assert!(matches!(
            map_nokhwa_error(err),
            CoreError::PermissionDenied(_)
        ));
        let err = nokhwa::NokhwaError::ReadFrameError("Could not capture frame".into());
        assert!(matches!(map_nokhwa_error(err), CoreError::Capture(_)));
    }

    mod mock_session {
        use std::borrow::Cow;
        use std::collections::HashMap;
        use std::sync::{Arc, Mutex};

        use nokhwa::camera_traits::CaptureBackendTrait;
        use nokhwa::utils::{
            ApiBackend, CameraControl, CameraFormat, CameraIndex, CameraInfo as NokhwaCameraInfo,
            ControlValueSetter, FrameFormat, KnownCameraControl, Resolution,
        };
        use nokhwa::{Buffer, NokhwaError};

        use super::*;

        #[derive(Debug, Default)]
        pub struct MockState {
            pub events: Vec<String>,
            pub stream_open: bool,
            pub format: Option<CameraFormat>,
            pub fail_set_format: Option<CameraFormat>,
        }

        pub struct MockCaptureBackend {
            info: NokhwaCameraInfo,
            supported: Vec<CameraFormat>,
            state: Arc<Mutex<MockState>>,
        }

        impl MockCaptureBackend {
            pub fn new(
                index: CameraIndex,
                initial: CameraFormat,
                supported: Vec<CameraFormat>,
                state: Arc<Mutex<MockState>>,
            ) -> Self {
                state.lock().unwrap().format = Some(initial);
                Self {
                    info: NokhwaCameraInfo::new("Mock Cam", "mock", "", index),
                    supported,
                    state,
                }
            }
        }

        impl CaptureBackendTrait for MockCaptureBackend {
            fn backend(&self) -> ApiBackend {
                ApiBackend::Auto
            }

            fn camera_info(&self) -> &NokhwaCameraInfo {
                &self.info
            }

            fn refresh_camera_format(&mut self) -> Result<(), NokhwaError> {
                Ok(())
            }

            fn camera_format(&self) -> CameraFormat {
                self.state.lock().unwrap().format.unwrap()
            }

            fn set_camera_format(&mut self, new_fmt: CameraFormat) -> Result<(), NokhwaError> {
                let mut state = self.state.lock().unwrap();
                state.events.push(format!(
                    "set:{}x{}@{}",
                    new_fmt.width(),
                    new_fmt.height(),
                    new_fmt.frame_rate()
                ));
                if state.stream_open {
                    return Err(NokhwaError::SetPropertyError {
                        property: "Resolution, FrameFormat".into(),
                        value: new_fmt.to_string(),
                        error: "Device or resource busy (os error 16)".into(),
                    });
                }
                if state.fail_set_format == Some(new_fmt) {
                    return Err(NokhwaError::SetPropertyError {
                        property: "Resolution, FrameFormat".into(),
                        value: new_fmt.to_string(),
                        error: "Simulated reconfigure failure".into(),
                    });
                }
                state.format = Some(new_fmt);
                Ok(())
            }

            fn compatible_list_by_resolution(
                &mut self,
                fourcc: FrameFormat,
            ) -> Result<HashMap<Resolution, Vec<u32>>, NokhwaError> {
                let mut map: HashMap<Resolution, Vec<u32>> = HashMap::new();
                for fmt in &self.supported {
                    if fmt.format() == fourcc {
                        map.entry(fmt.resolution())
                            .or_default()
                            .push(fmt.frame_rate());
                    }
                }
                Ok(map)
            }

            fn compatible_fourcc(&mut self) -> Result<Vec<FrameFormat>, NokhwaError> {
                let mut fourccs: Vec<FrameFormat> =
                    self.supported.iter().map(CameraFormat::format).collect();
                fourccs.sort();
                fourccs.dedup();
                Ok(fourccs)
            }

            fn resolution(&self) -> Resolution {
                self.camera_format().resolution()
            }

            fn set_resolution(&mut self, new_res: Resolution) -> Result<(), NokhwaError> {
                let mut fmt = self.camera_format();
                fmt.set_resolution(new_res);
                self.set_camera_format(fmt)
            }

            fn frame_rate(&self) -> u32 {
                self.camera_format().frame_rate()
            }

            fn set_frame_rate(&mut self, new_fps: u32) -> Result<(), NokhwaError> {
                let mut fmt = self.camera_format();
                fmt.set_frame_rate(new_fps);
                self.set_camera_format(fmt)
            }

            fn frame_format(&self) -> FrameFormat {
                self.camera_format().format()
            }

            fn set_frame_format(&mut self, fourcc: FrameFormat) -> Result<(), NokhwaError> {
                let mut fmt = self.camera_format();
                fmt.set_format(fourcc);
                self.set_camera_format(fmt)
            }

            fn camera_control(
                &self,
                control: KnownCameraControl,
            ) -> Result<CameraControl, NokhwaError> {
                Err(NokhwaError::GetPropertyError {
                    property: control.to_string(),
                    error: "not supported".into(),
                })
            }

            fn camera_controls(&self) -> Result<Vec<CameraControl>, NokhwaError> {
                Ok(Vec::new())
            }

            fn set_camera_control(
                &mut self,
                id: KnownCameraControl,
                _value: ControlValueSetter,
            ) -> Result<(), NokhwaError> {
                Err(NokhwaError::SetPropertyError {
                    property: id.to_string(),
                    value: String::new(),
                    error: "not supported".into(),
                })
            }

            fn open_stream(&mut self) -> Result<(), NokhwaError> {
                let mut state = self.state.lock().unwrap();
                state.events.push("open".into());
                state.stream_open = true;
                Ok(())
            }

            fn is_stream_open(&self) -> bool {
                self.state.lock().unwrap().stream_open
            }

            fn frame(&mut self) -> Result<Buffer, NokhwaError> {
                Err(NokhwaError::ReadFrameError("no frame".into()))
            }

            fn frame_raw(&mut self) -> Result<Cow<'_, [u8]>, NokhwaError> {
                Err(NokhwaError::ReadFrameError("no frame".into()))
            }

            fn stop_stream(&mut self) -> Result<(), NokhwaError> {
                let mut state = self.state.lock().unwrap();
                state.events.push("stop".into());
                state.stream_open = false;
                Ok(())
            }
        }

        pub fn open_mock_session() -> (NokhwaSession, Arc<Mutex<MockState>>, VideoFormat, VideoFormat)
        {
            let fmt_1080p = VideoFormat::new(PixelFormat::Mjpeg, 1920, 1080, 30);
            let fmt_720p = VideoFormat::new(PixelFormat::Mjpeg, 1280, 720, 30);
            let cam_1080p = camera_format_from_video(&fmt_1080p).unwrap();
            let cam_720p = camera_format_from_video(&fmt_720p).unwrap();
            let state = Arc::new(Mutex::new(MockState::default()));
            let index = CameraIndex::String("mock".into());
            let mock = MockCaptureBackend::new(
                index.clone(),
                cam_1080p,
                vec![cam_1080p, cam_720p],
                Arc::clone(&state),
            );
            let camera = Camera::with_custom(index.clone(), ApiBackend::Auto, Box::new(mock));
            let session =
                NokhwaSession::open(camera, DeviceId::new("nokhwa:mock"), index, Some(&fmt_1080p))
                    .unwrap();
            state.lock().unwrap().events.clear();
            (session, state, fmt_1080p, fmt_720p)
        }
    }

    #[test]
    fn set_format_stops_stream_before_reconfiguring() {
        let (mut session, state, fmt_1080p, fmt_720p) = mock_session::open_mock_session();
        assert_eq!(session.format(), fmt_1080p);
        assert!(state.lock().unwrap().stream_open);

        session.set_format(&fmt_720p).unwrap();

        assert_eq!(session.format(), fmt_720p);
        let guard = state.lock().unwrap();
        assert!(guard.stream_open);
        assert_eq!(guard.events, vec!["stop", "set:1280x720@30", "open"]);
    }

    #[test]
    fn set_format_recovers_previous_format_after_reconfigure_failure() {
        let (mut session, state, fmt_1080p, fmt_720p) = mock_session::open_mock_session();
        state.lock().unwrap().fail_set_format = Some(camera_format_from_video(&fmt_720p).unwrap());

        assert!(session.set_format(&fmt_720p).is_err());
        session.set_format(&fmt_1080p).unwrap();

        assert_eq!(session.format(), fmt_1080p);
        let guard = state.lock().unwrap();
        assert!(guard.stream_open);
        assert_eq!(
            guard.events,
            vec!["stop", "set:1280x720@30", "set:1920x1080@30", "open"]
        );
    }

    #[test]
    fn set_format_noop_when_already_streaming_same_format_and_unsupported_keeps_stream_open() {
        let (mut session, state, fmt_1080p, _fmt_720p) = mock_session::open_mock_session();

        let unsupported = VideoFormat::new(PixelFormat::Mjpeg, 3840, 2160, 60);
        assert!(matches!(
            session.set_format(&unsupported),
            Err(CoreError::Unsupported(_))
        ));
        assert!(state.lock().unwrap().stream_open);
        assert!(state.lock().unwrap().events.is_empty());

        session.set_format(&fmt_1080p).unwrap();
        assert_eq!(session.format(), fmt_1080p);
        let guard = state.lock().unwrap();
        assert!(guard.stream_open);
        assert!(guard.events.is_empty());
    }
}
