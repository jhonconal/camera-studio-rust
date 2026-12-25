//! Synthetic virtual camera backend enabled with `--features demo`.
//!
//! Used for UI development, automated screenshots, and documentation so no real
//! camera feed or personal environment is ever captured.

use std::thread;
use std::time::{Duration, SystemTime};

use camera_core::{
    CameraBackend, CameraCapabilities, CameraInfo, CameraSession, ControlDescriptor, ControlGroup,
    ControlKind, ControlOption, ControlValue, CoreError, DeviceId, DeviceInfo, Frame, PixelFormat,
    VideoFormat,
};

const AUTO_EXPOSURE: &str = "demo:auto-exposure";
const EXPOSURE_TIME: &str = "demo:exposure-time";
const DYNAMIC_FPS: &str = "demo:dynamic-fps";
const AUTO_WB: &str = "demo:auto-wb";
const TEMPERATURE: &str = "demo:wb-temp";
const BRIGHTNESS: &str = "demo:brightness";
const CONTRAST: &str = "demo:contrast";
const SATURATION: &str = "demo:saturation";
const POWER_LINE: &str = "demo:power-line";
const SHARPNESS: &str = "demo:sharpness";
const BACKLIGHT: &str = "demo:backlight";

/// Virtual backend exposing two synthetic studio test-card cameras.
#[derive(Debug, Default)]
pub struct DemoBackend;

impl DemoBackend {
    pub fn new() -> Self {
        Self
    }
}

fn demo_devices() -> Vec<DeviceInfo> {
    vec![
        DeviceInfo {
            id: DeviceId::new("demo:0"),
            name: "Studio Cam Pro".into(),
            backend: "Virtual".into(),
            detail: Some("USB 3.0 · 1080p30".into()),
        },
        DeviceInfo {
            id: DeviceId::new("demo:1"),
            name: "Desk Cam HD".into(),
            backend: "Virtual".into(),
            detail: Some("USB 2.0 · 720p30".into()),
        },
    ]
}

fn demo_formats() -> Vec<VideoFormat> {
    vec![
        VideoFormat::new(PixelFormat::Mjpeg, 1920, 1080, 30),
        VideoFormat::new(PixelFormat::Mjpeg, 1280, 720, 30),
        VideoFormat::new(PixelFormat::Mjpeg, 640, 480, 30),
        VideoFormat::new(PixelFormat::Yuyv, 640, 480, 30),
    ]
}

fn demo_controls() -> Vec<ControlDescriptor> {
    vec![
        ControlDescriptor {
            id: AUTO_EXPOSURE.into(),
            label: "自动曝光".into(),
            raw_name: "Auto Exposure".into(),
            group: ControlGroup::Exposure,
            kind: ControlKind::Choice {
                value: 3,
                options: vec![
                    ControlOption {
                        value: 1,
                        label: "手动".into(),
                    },
                    ControlOption {
                        value: 3,
                        label: "自动（光圈优先）".into(),
                    },
                ],
                default: 3,
            },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: EXPOSURE_TIME.into(),
            label: "曝光时间".into(),
            raw_name: "Exposure Time, Absolute".into(),
            group: ControlGroup::Exposure,
            kind: ControlKind::Slider {
                value: 166,
                min: 3,
                max: 2047,
                step: 1,
                default: 166,
                unit: "×100µs".into(),
            },
            inactive: true,
            read_only: false,
        },
        ControlDescriptor {
            id: DYNAMIC_FPS.into(),
            label: "动态帧率".into(),
            raw_name: "Exposure, Dynamic Framerate".into(),
            group: ControlGroup::Exposure,
            kind: ControlKind::Toggle { value: true },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: AUTO_WB.into(),
            label: "自动白平衡".into(),
            raw_name: "White Balance, Automatic".into(),
            group: ControlGroup::WhiteBalance,
            kind: ControlKind::Toggle { value: true },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: TEMPERATURE.into(),
            label: "色温".into(),
            raw_name: "White Balance Temperature".into(),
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
            id: BRIGHTNESS.into(),
            label: "亮度".into(),
            raw_name: "Brightness".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Slider {
                value: 0,
                min: -64,
                max: 64,
                step: 1,
                default: 0,
                unit: String::new(),
            },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: CONTRAST.into(),
            label: "对比度".into(),
            raw_name: "Contrast".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Slider {
                value: 32,
                min: 0,
                max: 95,
                step: 1,
                default: 32,
                unit: String::new(),
            },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: SATURATION.into(),
            label: "饱和度".into(),
            raw_name: "Saturation".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Slider {
                value: 64,
                min: 0,
                max: 100,
                step: 1,
                default: 64,
                unit: String::new(),
            },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: POWER_LINE.into(),
            label: "防闪烁频率".into(),
            raw_name: "Power Line Frequency".into(),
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
        ControlDescriptor {
            id: SHARPNESS.into(),
            label: "锐度".into(),
            raw_name: "Sharpness".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Slider {
                value: 3,
                min: 1,
                max: 7,
                step: 1,
                default: 3,
                unit: String::new(),
            },
            inactive: false,
            read_only: false,
        },
        ControlDescriptor {
            id: BACKLIGHT.into(),
            label: "背光补偿".into(),
            raw_name: "Backlight Compensation".into(),
            group: ControlGroup::Image,
            kind: ControlKind::Toggle { value: true },
            inactive: false,
            read_only: false,
        },
    ]
}

impl CameraBackend for DemoBackend {
    fn backend_name(&self) -> &'static str {
        "Virtual"
    }

    fn list_devices(&self) -> Result<Vec<DeviceInfo>, CoreError> {
        Ok(demo_devices())
    }

    fn open(
        &self,
        id: &DeviceId,
        prefer: Option<&VideoFormat>,
    ) -> Result<Box<dyn CameraSession>, CoreError> {
        let device = demo_devices()
            .into_iter()
            .find(|d| &d.id == id)
            .ok_or_else(|| CoreError::DeviceNotFound(id.to_string()))?;
        let formats = demo_formats();
        let format = prefer
            .cloned()
            .filter(|f| formats.contains(f))
            .unwrap_or_else(|| {
                if id.as_str() == "demo:1" {
                    VideoFormat::new(PixelFormat::Mjpeg, 1280, 720, 30)
                } else {
                    formats[0].clone()
                }
            });
        let base_pixels = render_test_card(format.width, format.height);
        Ok(Box::new(DemoSession {
            device,
            capabilities: CameraCapabilities {
                formats,
                controls: demo_controls(),
            },
            format,
            base_pixels,
            sequence: 0,
        }))
    }
}

struct DemoSession {
    device: DeviceInfo,
    format: VideoFormat,
    capabilities: CameraCapabilities,
    base_pixels: Vec<u8>,
    sequence: u64,
}

impl DemoSession {
    fn sync_coupling(&mut self) {
        let auto_exp = self
            .capabilities
            .controls
            .iter()
            .find(|c| c.id == AUTO_EXPOSURE)
            .is_some_and(|c| matches!(c.kind, ControlKind::Choice { value: 3, .. }));
        let auto_wb = self
            .capabilities
            .controls
            .iter()
            .find(|c| c.id == AUTO_WB)
            .is_some_and(|c| matches!(c.kind, ControlKind::Toggle { value: true }));
        for ctrl in &mut self.capabilities.controls {
            if ctrl.id == EXPOSURE_TIME {
                ctrl.inactive = auto_exp;
            } else if ctrl.id == TEMPERATURE {
                ctrl.inactive = auto_wb;
            }
        }
    }
}

impl CameraSession for DemoSession {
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
            return Err(CoreError::Unsupported(format.label()));
        }
        self.format = format.clone();
        self.base_pixels = render_test_card(format.width, format.height);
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
        let Some(ctrl) = self.capabilities.controls.iter_mut().find(|c| c.id == id) else {
            return Err(CoreError::Unsupported(format!("未知控制项：{id}")));
        };
        match (&mut ctrl.kind, value) {
            (ControlKind::Toggle { value: dst }, ControlValue::Toggle(v)) => *dst = v,
            (ControlKind::Toggle { value: dst }, ControlValue::Integer(v)) => *dst = v != 0,
            (ControlKind::Slider { value: dst, .. }, ControlValue::Integer(v)) => *dst = v,
            (ControlKind::Choice { value: dst, .. }, ControlValue::Integer(v)) => *dst = v,
            _ => return Err(CoreError::InvalidInput("控制值类型不匹配".into())),
        }
        self.sync_coupling();
        Ok(self.capabilities.controls.clone())
    }

    fn next_frame(&mut self) -> Result<Frame, CoreError> {
        let fps = self.format.fps.max(1);
        thread::sleep(Duration::from_nanos(1_000_000_000 / u64::from(fps)));
        let mut pixels = self.base_pixels.clone();
        draw_animated_accent(
            &mut pixels,
            self.format.width,
            self.format.height,
            self.sequence,
        );
        self.sequence = self.sequence.wrapping_add(1);
        Frame::new(
            self.sequence,
            SystemTime::now(),
            self.format.width,
            self.format.height,
            pixels,
        )
        .map_err(|e| CoreError::Capture(e.to_string()))
    }
}

/// Generates a clean, studio-grade synthetic test card once per format.
fn render_test_card(width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut pixels = vec![0u8; w * h * 4];

    let wf = width.max(1) as f32;
    let hf = height.max(1) as f32;
    let cx = wf * 0.5;
    let cy = hf * 0.48;
    let min_dim = wf.min(hf);
    let r_outer = min_dim * 0.30;
    let r_mid = min_dim * 0.21;
    let r_inner = min_dim * 0.11;
    let r_dot = min_dim * 0.022;
    let grid_step = (min_dim / 12.0).round().max(16.0) as usize;
    let stroke = (min_dim * 0.0028).max(1.2);
    let rule_w = (min_dim * 0.0018).max(1.0);

    // Safe-area rectangle (10% margin)
    let safe_x0 = (wf * 0.08).round() as usize;
    let safe_x1 = (wf * 0.92).round() as usize;
    let safe_y0 = (hf * 0.08).round() as usize;
    let safe_y1 = (hf * 0.92).round() as usize;
    let corner_len = (min_dim * 0.055).round() as usize;
    let corner_t = (min_dim * 0.004).round().max(2.0) as usize;

    // Color reference bar strip along bottom
    let strip_y0 = (hf * 0.80).round() as usize;
    let strip_y1 = (hf * 0.86).round() as usize;
    let strip_x0 = (wf * 0.16).round() as usize;
    let strip_x1 = (wf * 0.84).round() as usize;
    let palette: [[u8; 3]; 8] = [
        [0xE9, 0xEE, 0xF3],
        [0xF5, 0xA5, 0x24],
        [0x34, 0xD3, 0x99],
        [0x38, 0xBD, 0xF8],
        [0x81, 0x8C, 0xF8],
        [0xF4, 0x72, 0xB6],
        [0xEF, 0x44, 0x44],
        [0x33, 0x41, 0x55],
    ];

    // Grayscale ramp right underneath color bar
    let ramp_y0 = (hf * 0.865).round() as usize;
    let ramp_y1 = (hf * 0.888).round() as usize;

    for y in 0..h {
        let yf = y as f32;
        let ty = yf / hf;
        for x in 0..w {
            let xf = x as f32;
            let tx = xf / wf;

            // Subtle radial + vertical dark studio gradient (#161E28 -> #0C1016)
            let dx = xf - cx;
            let dy = yf - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            let vig = (dist / (wf * 0.65)).clamp(0.0, 1.0);
            let glow = (1.0 - vig) * (1.0 - vig);

            let mut r = 12.0 + glow * 16.0 + (1.0 - ty) * 6.0;
            let mut g = 16.0 + glow * 21.0 + (1.0 - ty) * 7.0;
            let mut b = 22.0 + glow * 28.0 + tx * 5.0;

            // Calibration grid
            if x % grid_step == 0 || y % grid_step == 0 {
                r += 7.0;
                g += 9.0;
                b += 12.0;
            }

            // Center crosshairs
            if (dx.abs() <= rule_w && dist <= r_outer * 1.32)
                || (dy.abs() <= rule_w && dist <= r_outer * 1.32)
            {
                r = 0x3D as f32;
                g = 0x4A as f32;
                b = 0x58 as f32;
            }

            // Subtle 45-degree diagonal reference lines inside mid ring
            if ((dx - dy).abs() <= rule_w * 0.8 || (dx + dy).abs() <= rule_w * 0.8)
                && dist <= r_outer
                && dist >= r_mid
            {
                r += 14.0;
                g += 18.0;
                b += 24.0;
            }

            // Optical lens target rings
            if (dist - r_outer).abs() <= stroke {
                r = 0x4B as f32;
                g = 0x5A as f32;
                b = 0x6A as f32;
            }
            if (dist - r_mid).abs() <= stroke * 1.5 {
                r = 0xF5 as f32;
                g = 0xA5 as f32;
                b = 0x24 as f32;
            }
            if (dist - r_inner).abs() <= stroke * 1.15 {
                r = 0x7A as f32;
                g = 0x8B as f32;
                b = 0x9C as f32;
            }
            if dist <= r_dot {
                r = 0xF5 as f32;
                g = 0xA5 as f32;
                b = 0x24 as f32;
            }

            // Framing corner brackets
            let near_left = x >= safe_x0 && x < safe_x0 + corner_len;
            let near_right = x <= safe_x1 && x + corner_len > safe_x1;
            let near_top = y >= safe_y0 && y < safe_y0 + corner_len;
            let near_bot = y <= safe_y1 && y + corner_len > safe_y1;
            let on_h = (y >= safe_y0 && y < safe_y0 + corner_t)
                || (y + corner_t > safe_y1 && y <= safe_y1);
            let on_v = (x >= safe_x0 && x < safe_x0 + corner_t)
                || (x + corner_t > safe_x1 && x <= safe_x1);
            if ((near_left || near_right) && on_h) || ((near_top || near_bot) && on_v) {
                r = 0xF5 as f32;
                g = 0xA5 as f32;
                b = 0x24 as f32;
            }

            // Studio color reference bar
            if y >= strip_y0 && y < strip_y1 && x >= strip_x0 && x < strip_x1 {
                let sw = (strip_x1 - strip_x0).max(1);
                let idx = ((x - strip_x0) * palette.len() / sw).min(palette.len() - 1);
                let c = palette[idx];
                r = c[0] as f32 * 0.88;
                g = c[1] as f32 * 0.88;
                b = c[2] as f32 * 0.88;
            }

            // Grayscale ramp
            if y >= ramp_y0 && y < ramp_y1 && x >= strip_x0 && x < strip_x1 {
                let sw = (strip_x1 - strip_x0).max(1) as f32;
                let t = (x - strip_x0) as f32 / sw;
                let v = 24.0 + t * 208.0;
                r = v;
                g = v;
                b = v;
            }

            let i = (y * w + x) * 4;
            pixels[i] = r.round().clamp(0.0, 255.0) as u8;
            pixels[i + 1] = g.round().clamp(0.0, 255.0) as u8;
            pixels[i + 2] = b.round().clamp(0.0, 255.0) as u8;
            pixels[i + 3] = 255;
        }
    }
    pixels
}

/// Draws a subtle sweeping amber progress bar along the bottom reference strip
/// so consecutive frames differ cleanly while remaining fast in debug builds.
fn draw_animated_accent(pixels: &mut [u8], width: u32, height: u32, sequence: u64) {
    let w = width as usize;
    let strip_x0 = (width as f32 * 0.16).round() as usize;
    let strip_x1 = (width as f32 * 0.84).round() as usize;
    let span = strip_x1.saturating_sub(strip_x0).max(1);
    let y0 = (height as f32 * 0.90).round() as usize;
    let y1 = (height as f32 * 0.906)
        .round()
        .max((y0 + 3) as f32)
        .min(height as f32) as usize;
    let seg_w = (span / 6).max(24);
    let pos = (sequence as usize * (span / 45).max(3)) % span;

    for y in y0..y1 {
        for x in strip_x0..strip_x1 {
            let rel = x - strip_x0;
            let dist = if rel >= pos {
                rel - pos
            } else {
                rel + span - pos
            };
            let i = (y * w + x) * 4;
            if dist < seg_w {
                pixels[i] = 0xF5;
                pixels[i + 1] = 0xA5;
                pixels[i + 2] = 0x24;
            } else {
                pixels[i] = 0x23;
                pixels[i + 1] = 0x2C;
                pixels[i + 2] = 0x37;
            }
            pixels[i + 3] = 255;
        }
    }
}
