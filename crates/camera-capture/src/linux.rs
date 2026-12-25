//! Native Linux V4L2 helpers.
//!
//! nokhwa is used for streaming; this module adds two things nokhwa's V4L
//! backend does not do well enough for a workstation:
//!   * filtering `/dev/video*` down to nodes that can actually capture video
//!     (UVC cameras expose metadata nodes with the same card name);
//!   * reading and writing the complete V4L2 control set, including menu
//!     labels and UVC controls such as auto exposure.
//!
//! Control calls open a short-lived file descriptor, which V4L2 permits while
//! nokhwa holds the streaming descriptor.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use camera_core::{
    ControlDescriptor, ControlGroup, ControlKind, ControlValue, CoreError, DeviceId, DeviceInfo,
    PixelFormat, VideoFormat,
};
use v4l::capability::Flags as CapFlags;
use v4l::control::Value;
use v4l::video::Capture;
use v4l::Device;

use crate::labels;

pub fn device_path(index: u32) -> PathBuf {
    PathBuf::from(format!("/dev/video{index}"))
}

fn map_io(err: &io::Error, path: &Path) -> CoreError {
    match err.kind() {
        io::ErrorKind::PermissionDenied => {
            CoreError::PermissionDenied(format!("无法访问 {}：{err}", path.display()))
        }
        io::ErrorKind::WouldBlock | io::ErrorKind::ResourceBusy => {
            CoreError::Busy(format!("{} 正被占用：{err}", path.display()))
        }
        io::ErrorKind::NotFound => CoreError::DeviceNotFound(format!("{} 不存在", path.display())),
        _ => {
            let text = err.to_string();
            if text.contains("Permission denied") || text.contains("os error 13") {
                CoreError::PermissionDenied(format!("无法访问 {}：{err}", path.display()))
            } else if text.contains("busy") || text.contains("os error 16") {
                CoreError::Busy(format!("{} 正被占用：{err}", path.display()))
            } else if text.contains("No such file") || text.contains("os error 2") {
                CoreError::DeviceNotFound(format!("{} 不存在", path.display()))
            } else {
                CoreError::Io(format!("{}：{err}", path.display()))
            }
        }
    }
}

/// Lists only nodes that advertise video capture capability.
pub fn list_capture_devices() -> Result<Vec<DeviceInfo>, CoreError> {
    let mut indices: Vec<u32> = Vec::new();
    let entries = fs::read_dir("/dev").map_err(|e| map_io(&e, Path::new("/dev")))?;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if let Some(num) = name.strip_prefix("video") {
            if let Ok(index) = num.parse::<u32>() {
                indices.push(index);
            }
        }
    }
    indices.sort_unstable();

    let mut devices = Vec::new();
    for index in indices {
        let path = device_path(index);
        let Ok(device) = Device::with_path(&path) else {
            continue;
        };
        let caps = match device.query_caps() {
            Ok(caps) => caps,
            Err(err) => {
                let mapped = map_io(&err, &path);
                if matches!(mapped, CoreError::PermissionDenied(_)) {
                    return Err(mapped);
                }
                continue;
            }
        };
        let can_capture = caps
            .capabilities
            .intersects(CapFlags::VIDEO_CAPTURE | CapFlags::VIDEO_CAPTURE_MPLANE);
        if !can_capture {
            continue;
        }
        let name = caps.card.trim().to_string();
        let name = if name.is_empty() {
            format!("Camera {index}")
        } else {
            name
        };
        // Metadata nodes (/dev/video1, /dev/video3 on UVC cameras) do not
        // advertise VIDEO_CAPTURE and were filtered out above. Capture nodes
        // are all kept, even when two physical cameras share a card name.
        let bus = caps.bus.trim().to_string();
        let detail = if bus.is_empty() {
            format!("{}", path.display())
        } else {
            format!("{} · {}", path.display(), bus)
        };
        devices.push(DeviceInfo {
            id: DeviceId(format!("nokhwa:{index}")),
            name,
            backend: "V4L2".to_string(),
            detail: Some(detail),
        });
    }
    Ok(devices)
}

/// True when `/dev/video{index}` advertises video capture capability.
pub fn is_capture_index(index: u32) -> bool {
    let path = device_path(index);
    let Ok(device) = Device::with_path(&path) else {
        return false;
    };
    device
        .query_caps()
        .map(|caps| {
            caps.capabilities
                .intersects(CapFlags::VIDEO_CAPTURE | CapFlags::VIDEO_CAPTURE_MPLANE)
        })
        .unwrap_or(false)
}

struct OrderedControl {
    order: (u8, u8, u32),
    descriptor: ControlDescriptor,
}

/// Raw V4L2 control type codes we care about. The `v4l` crate panics while
/// enumerating controls when the driver exposes a compound type it does not
/// know (e.g. `V4L2_CTRL_TYPE_RECT` on UVC region-of-interest controls), so
/// enumeration is done here with `VIDIOC_QUERY_EXT_CTRL` directly and every
/// unknown type is skipped instead of panicking.
const V4L2_CTRL_TYPE_INTEGER: u32 = 1;
const V4L2_CTRL_TYPE_BOOLEAN: u32 = 2;
const V4L2_CTRL_TYPE_MENU: u32 = 3;
const V4L2_CTRL_TYPE_INTEGER64: u32 = 5;
const V4L2_CTRL_TYPE_INTEGER_MENU: u32 = 9;

const V4L2_CTRL_FLAG_DISABLED: u32 = 0x0001;
const V4L2_CTRL_FLAG_READ_ONLY: u32 = 0x0004;
const V4L2_CTRL_FLAG_INACTIVE: u32 = 0x0010;
const V4L2_CTRL_FLAG_WRITE_ONLY: u32 = 0x0040;
const V4L2_CTRL_FLAG_NEXT_CTRL: u32 = 0x8000_0000;
const V4L2_CTRL_FLAG_NEXT_COMPOUND: u32 = 0x4000_0000;

const EINVAL: i32 = 22;
const ENOTTY: i32 = 25;

struct RawControl {
    id: u32,
    typ: u32,
    name: String,
    minimum: i64,
    maximum: i64,
    step: u64,
    default_value: i64,
    flags: u32,
    /// `(index, label)` pairs for `Menu` / `IntegerMenu` controls.
    items: Vec<(u32, String)>,
}

fn fixed_c_string(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// Enumerates every control the driver exposes, including compound ones (which
/// are filtered out later by type), using the same `NEXT_CTRL | NEXT_COMPOUND`
/// walk as `v4l::Device::query_controls` but without panicking on unknown types.
unsafe fn query_raw_controls(fd: i32, path: &Path) -> Result<Vec<RawControl>, CoreError> {
    let mut controls = Vec::new();
    let mut query: v4l::v4l_sys::v4l2_query_ext_ctrl = std::mem::zeroed();
    loop {
        query.id |= V4L2_CTRL_FLAG_NEXT_CTRL | V4L2_CTRL_FLAG_NEXT_COMPOUND;
        if let Err(err) = v4l::v4l2::ioctl(
            fd,
            v4l::v4l2::vidioc::VIDIOC_QUERY_EXT_CTRL,
            &mut query as *mut _ as *mut std::os::raw::c_void,
        ) {
            match err.raw_os_error() {
                // EINVAL (or ENOTTY) means there are no more controls.
                Some(EINVAL) | Some(ENOTTY) => break,
                _ => return Err(map_io(&err, path)),
            }
        }
        let typ = query.type_;
        let flags = query.flags;
        let displayable = matches!(
            typ,
            V4L2_CTRL_TYPE_INTEGER
                | V4L2_CTRL_TYPE_BOOLEAN
                | V4L2_CTRL_TYPE_MENU
                | V4L2_CTRL_TYPE_INTEGER64
                | V4L2_CTRL_TYPE_INTEGER_MENU
        ) && (flags & (V4L2_CTRL_FLAG_DISABLED | V4L2_CTRL_FLAG_WRITE_ONLY)) == 0;

        if displayable {
            let mut items = Vec::new();
            if typ == V4L2_CTRL_TYPE_MENU || typ == V4L2_CTRL_TYPE_INTEGER_MENU {
                let step = if query.step == 0 {
                    1
                } else {
                    query.step as i64
                };
                let mut index = query.minimum;
                let mut guard = 0u32;
                while index <= query.maximum && guard < 4096 {
                    guard += 1;
                    let mut menu: v4l::v4l_sys::v4l2_querymenu = std::mem::zeroed();
                    menu.id = query.id & !(V4L2_CTRL_FLAG_NEXT_CTRL | V4L2_CTRL_FLAG_NEXT_COMPOUND);
                    menu.index = index as u32;
                    // Drivers may legitimately reject indices between minimum
                    // and maximum; those are simply not offered.
                    if v4l::v4l2::ioctl(
                        fd,
                        v4l::v4l2::vidioc::VIDIOC_QUERYMENU,
                        &mut menu as *mut _ as *mut std::os::raw::c_void,
                    )
                    .is_ok()
                    {
                        let label = if typ == V4L2_CTRL_TYPE_MENU {
                            // `v4l2_querymenu` is packed: read the name bytes
                            // through raw pointers instead of taking references.
                            let mut name = [0u8; 32];
                            let source = std::ptr::addr_of!(menu.__bindgen_anon_1) as *const u8;
                            std::ptr::copy_nonoverlapping(source, name.as_mut_ptr(), name.len());
                            fixed_c_string(&name)
                        } else {
                            let value = std::ptr::read_unaligned(std::ptr::addr_of!(
                                menu.__bindgen_anon_1
                            )
                                as *const i64);
                            value.to_string()
                        };
                        items.push((index as u32, label));
                    }
                    match index.checked_add(step) {
                        Some(next) => index = next,
                        None => break,
                    }
                }
            }
            controls.push(RawControl {
                id: query.id & !(V4L2_CTRL_FLAG_NEXT_CTRL | V4L2_CTRL_FLAG_NEXT_COMPOUND),
                typ,
                name: fixed_c_string(&*(query.name.as_ptr() as *const [u8; 32])),
                minimum: query.minimum,
                maximum: query.maximum,
                step: query.step,
                default_value: query.default_value,
                flags,
                items,
            });
        }
    }
    Ok(controls)
}

/// Reads a 32-bit control value with `VIDIOC_G_CTRL` (Boolean, Integer, Menu
/// and IntegerMenu). Integer64 controls go through `v4l::Device::control`.
fn read_raw_value(fd: i32, id: u32) -> io::Result<i64> {
    let mut control: v4l::v4l_sys::v4l2_control = unsafe { std::mem::zeroed() };
    control.id = id;
    let result = unsafe {
        v4l::v4l2::ioctl(
            fd,
            v4l::v4l2::vidioc::VIDIOC_G_CTRL,
            &mut control as *mut _ as *mut std::os::raw::c_void,
        )
    };
    result.map(|()| i64::from(control.value))
}

/// Reads every displayable V4L2 control from `path`.
pub fn read_controls(path: &Path) -> Result<Vec<ControlDescriptor>, CoreError> {
    let device = Device::with_path(path).map_err(|e| map_io(&e, path))?;
    let fd = device.handle().fd();
    let raw_controls = unsafe { query_raw_controls(fd, path)? };
    let mut controls: Vec<OrderedControl> = Vec::new();

    for raw in raw_controls {
        // Compound / bitmask / button / string controls are not useful in this
        // UI; only booleans, integers and menus are presented.
        let is_menu = raw.typ == V4L2_CTRL_TYPE_MENU || raw.typ == V4L2_CTRL_TYPE_INTEGER_MENU;
        let is_int = raw.typ == V4L2_CTRL_TYPE_INTEGER || raw.typ == V4L2_CTRL_TYPE_INTEGER64;
        if raw.typ != V4L2_CTRL_TYPE_BOOLEAN && !is_int && !is_menu {
            continue;
        }
        let value: i64 = if raw.typ == V4L2_CTRL_TYPE_INTEGER64 {
            match device.control(raw.id) {
                Ok(v4l::control::Control {
                    value: Value::Integer(v),
                    ..
                }) => v,
                _ => continue,
            }
        } else {
            // Unreadable controls (e.g. write-protected) are skipped.
            match read_raw_value(fd, raw.id) {
                Ok(v) => v,
                Err(_) => continue,
            }
        };

        let (label, group, order) = labels::v4l2_meta(raw.id, &raw.name);
        let inactive = raw.flags & V4L2_CTRL_FLAG_INACTIVE != 0;
        let read_only = raw.flags & V4L2_CTRL_FLAG_READ_ONLY != 0;

        let kind = match raw.typ {
            V4L2_CTRL_TYPE_BOOLEAN => Some(ControlKind::Toggle { value: value != 0 }),
            V4L2_CTRL_TYPE_INTEGER | V4L2_CTRL_TYPE_INTEGER64 => {
                let min = raw.minimum.min(raw.maximum);
                let max = raw.minimum.max(raw.maximum);
                if min == 0 && max == 1 {
                    Some(ControlKind::Toggle { value: value != 0 })
                } else {
                    let step = if raw.step == 0 { 1 } else { raw.step as i64 };
                    Some(ControlKind::Slider {
                        value: value.clamp(min, max),
                        min,
                        max,
                        step,
                        default: raw.default_value.clamp(min, max),
                        unit: labels::v4l2_unit(raw.id).to_string(),
                    })
                }
            }
            V4L2_CTRL_TYPE_MENU | V4L2_CTRL_TYPE_INTEGER_MENU => {
                let raw_items: Vec<(i64, String)> = raw
                    .items
                    .iter()
                    .map(|(index, text)| (i64::from(*index), text.clone()))
                    .collect();
                let options = labels::menu_options(raw.id, &raw_items);
                if options.is_empty() {
                    None
                } else {
                    let mut value = value;
                    if !options.iter().any(|o| o.value == value) {
                        value = options[0].value;
                    }
                    Some(ControlKind::Choice {
                        value,
                        default: raw.default_value,
                        options,
                    })
                }
            }
            _ => None,
        };

        if let Some(kind) = kind {
            let id = format!("v4l2:{:#010x}", raw.id);
            controls.push(OrderedControl {
                order,
                descriptor: ControlDescriptor {
                    id,
                    label,
                    raw_name: raw.name,
                    group,
                    kind,
                    inactive,
                    read_only,
                },
            });
        }
    }

    controls.sort_by_key(|c| c.order);
    Ok(controls.into_iter().map(|c| c.descriptor).collect())
}

/// Writes one control value. Validation against the descriptor is done by the
/// session before this is called.
pub fn write_control(path: &Path, raw_id: u32, value: &ControlValue) -> Result<(), CoreError> {
    let device = Device::with_path(path).map_err(|e| map_io(&e, path))?;
    let ctrl_value = match value {
        ControlValue::Toggle(flag) => Value::Boolean(*flag),
        ControlValue::Integer(number) => Value::Integer(*number),
    };
    device
        .set_control(v4l::control::Control {
            id: raw_id,
            value: ctrl_value,
        })
        .map_err(|e| {
            let mapped = map_io(&e, path);
            match mapped {
                CoreError::Io(_) => CoreError::Backend(format!("设置控制项失败：{e}")),
                other => other,
            }
        })
}

/// Used by the backend to validate V4L2 format lists independently of nokhwa.
#[allow(dead_code)]
pub fn probe_formats(index: u32) -> Result<Vec<VideoFormat>, CoreError> {
    let path = device_path(index);
    let device = Device::with_path(&path).map_err(|e| map_io(&e, &path))?;
    let mut formats = Vec::new();
    for fourcc in device.enum_formats().map_err(|e| map_io(&e, &path))? {
        let pixel = match fourcc.fourcc.to_string().as_str() {
            "MJPG" => PixelFormat::Mjpeg,
            "YUYV" => PixelFormat::Yuyv,
            "NV12" => PixelFormat::Nv12,
            "GREY" | "GRAY" => PixelFormat::Gray,
            "RGB3" => PixelFormat::RawRgb,
            "BGR3" => PixelFormat::RawBgr,
            other => PixelFormat::Unknown(other.to_string()),
        };
        let Ok(sizes) = device.enum_framesizes(fourcc.fourcc) else {
            continue;
        };
        for size in sizes {
            if let v4l::framesize::FrameSizeEnum::Discrete(d) = size.size {
                let fps = device
                    .enum_frameintervals(fourcc.fourcc, d.width, d.height)
                    .map(|intervals| {
                        intervals
                            .into_iter()
                            .filter_map(|i| match i.interval {
                                v4l::frameinterval::FrameIntervalEnum::Discrete(frac) => {
                                    (frac.numerator == 1).then_some(frac.denominator)
                                }
                                _ => None,
                            })
                            .filter(|f| *f > 0)
                            .collect::<Vec<u32>>()
                    })
                    .unwrap_or_default();
                if fps.is_empty() {
                    formats.push(VideoFormat::new(pixel.clone(), d.width, d.height, 30));
                } else {
                    for f in fps {
                        formats.push(VideoFormat::new(pixel.clone(), d.width, d.height, f));
                    }
                }
            }
        }
    }
    crate::prefer::sort_formats(&mut formats);
    Ok(formats)
}

/// Not used directly; keeps `ControlGroup` referenced in cfg(doc) builds.
#[allow(dead_code)]
fn _group_doc(_: ControlGroup) {}
