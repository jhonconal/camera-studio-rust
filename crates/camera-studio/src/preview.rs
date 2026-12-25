//! Preview canvas: texture upload, aspect-preserving letterbox rendering and
//! the on-screen badges (LIVE / REC / format / measured FPS).

use std::sync::Arc;
use std::time::Instant;

use camera_app::{AppController, CameraPhase, RecordingPhase};
use camera_core::Frame;
use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Layout, Pos2, Rect, Sense, Stroke,
    StrokeKind, TextureHandle, TextureOptions, Ui, UiBuilder, Vec2,
};

use crate::theme::*;
use crate::widgets::{self, Icon, PillButton};

/// Owns the GPU texture for the preview and the smoothed arrival rate.
pub struct PreviewState {
    texture: Option<TextureHandle>,
    frame_size: [usize; 2],
    last_frame_at: Option<Instant>,
    pub smoothed_fps: f32,
}

impl PreviewState {
    pub fn new() -> Self {
        Self {
            texture: None,
            frame_size: [0, 0],
            last_frame_at: None,
            smoothed_fps: 0.0,
        }
    }

    /// Uploads a newly arrived composited frame and updates the FPS estimate.
    pub fn update(&mut self, ctx: &egui::Context, frame: Arc<Frame>) {
        let now = Instant::now();
        if let Some(last) = self.last_frame_at {
            let dt = now.duration_since(last).as_secs_f32();
            if dt > 0.001 && dt < 2.0 {
                let instant = 1.0 / dt;
                self.smoothed_fps = if self.smoothed_fps <= 0.0 {
                    instant
                } else {
                    self.smoothed_fps * 0.85 + instant * 0.15
                };
            }
        }
        self.last_frame_at = Some(now);
        let size = [frame.width as usize, frame.height as usize];
        let image = ColorImage::from_rgba_unmultiplied(size, &frame.pixels);
        match &mut self.texture {
            Some(texture) if self.frame_size == size => {
                texture.set(image, TextureOptions::LINEAR);
            }
            _ => {
                self.texture =
                    Some(ctx.load_texture("preview_frame", image, TextureOptions::LINEAR));
                self.frame_size = size;
            }
        }
    }

    pub fn clear(&mut self) {
        self.texture = None;
        self.frame_size = [0, 0];
        self.last_frame_at = None;
        self.smoothed_fps = 0.0;
    }

    pub fn has_texture(&self) -> bool {
        self.texture.is_some()
    }
}

impl Default for PreviewState {
    fn default() -> Self {
        Self::new()
    }
}

struct Badge<'a> {
    text: &'a str,
    font: FontId,
    text_color: Color32,
    bg: Color32,
    dot: Option<Color32>,
}

fn paint_badge(painter: &egui::Painter, anchor: Align2, pos: Pos2, badge: Badge<'_>) -> Rect {
    let Badge {
        text,
        font,
        text_color,
        bg,
        dot,
    } = badge;
    let galley = painter.layout_no_wrap(text.to_owned(), font, text_color);
    let dot_w = if dot.is_some() { 8.0 + 6.0 } else { 0.0 };
    let size = Vec2::new(
        galley.size().x + dot_w + 20.0,
        galley.size().y.max(14.0) + 10.0,
    );
    let rect = anchor.anchor_size(pos, size);
    let radius = CornerRadius::same((size.y * 0.5).min(12.0).round() as u8);
    painter.rect_filled(rect, radius, bg);
    let mut x = rect.left() + 10.0;
    if let Some(color) = dot {
        painter.circle_filled(Pos2::new(x + 4.0, rect.center().y), 4.0, color);
        x += 14.0;
    }
    painter.galley(
        Pos2::new(x, rect.center().y - galley.size().y / 2.0),
        galley,
        text_color,
    );
    rect
}

/// Paints the whole preview area (background, image, badges and state views).
pub fn preview_panel(ui: &mut Ui, controller: &mut AppController, preview: &PreviewState) {
    let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, PREVIEW_BG);
    let padded = rect.shrink(16.0);

    let phase = controller.camera_phase().clone();
    let recording = controller.recording_phase().clone();
    let closing = controller.is_closing_camera();
    let view = phase.view().cloned();

    let has_image = preview.texture.is_some() && view.is_some();
    if let (Some(texture), Some(view)) = (&preview.texture, &view) {
        let src_w = view.format.width.max(1) as f32;
        let src_h = view.format.height.max(1) as f32;
        let scale = (padded.width() / src_w)
            .min(padded.height() / src_h)
            .max(0.01);
        let size = Vec2::new(src_w * scale, src_h * scale);
        let fit = Rect::from_center_size(padded.center(), size);
        painter.image(
            texture.id(),
            fit,
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        let border_color = if matches!(
            recording,
            RecordingPhase::Recording { .. } | RecordingPhase::Starting { .. }
        ) {
            RED
        } else {
            BORDER
        };
        painter.rect_stroke(
            fit,
            CornerRadius::same(4),
            Stroke::new(
                if border_color == RED {
                    2.0_f32
                } else {
                    1.0_f32
                },
                border_color,
            ),
            StrokeKind::Inside,
        );

        // Top-left badge: REC / recording transition / closing / switching / LIVE.
        let dark_bg = Color32::from_rgba_unmultiplied(0x09, 0x0B, 0x0D, 200);
        let amber_bg = Color32::from_rgba_unmultiplied(0x2A, 0x21, 0x14, 235);
        let rec_bg = Color32::from_rgba_unmultiplied(0xEF, 0x44, 0x44, 240);
        let tl = fit.left_top() + Vec2::new(12.0, 12.0);
        match &recording {
            RecordingPhase::Recording { started_at, .. } => {
                let time = ui.input(|i| i.time);
                let pulse = 0.55 + 0.45 * (time * 4.0).sin().abs() as f32;
                let dot = Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, (pulse * 255.0) as u8);
                paint_badge(
                    &painter,
                    Align2::LEFT_TOP,
                    tl,
                    Badge {
                        text: &format!("REC {}", widgets::format_clock(started_at.elapsed())),
                        font: FontId::monospace(13.0),
                        text_color: Color32::WHITE,
                        bg: rec_bg,
                        dot: Some(dot),
                    },
                );
            }
            RecordingPhase::Starting { .. } => {
                paint_badge(
                    &painter,
                    Align2::LEFT_TOP,
                    tl,
                    Badge {
                        text: "正在启动录制…",
                        font: FontId::proportional(12.0),
                        text_color: AMBER,
                        bg: amber_bg,
                        dot: Some(AMBER),
                    },
                );
            }
            RecordingPhase::Stopping { .. } => {
                paint_badge(
                    &painter,
                    Align2::LEFT_TOP,
                    tl,
                    Badge {
                        text: "正在保存录制…",
                        font: FontId::proportional(12.0),
                        text_color: AMBER,
                        bg: amber_bg,
                        dot: Some(AMBER),
                    },
                );
            }
            RecordingPhase::Idle => {
                if closing {
                    paint_badge(
                        &painter,
                        Align2::LEFT_TOP,
                        tl,
                        Badge {
                            text: "正在关闭摄像头…",
                            font: FontId::proportional(12.0),
                            text_color: AMBER,
                            bg: amber_bg,
                            dot: Some(AMBER),
                        },
                    );
                } else if phase.is_switching_format() {
                    paint_badge(
                        &painter,
                        Align2::LEFT_TOP,
                        tl,
                        Badge {
                            text: "正在切换格式…",
                            font: FontId::proportional(12.0),
                            text_color: AMBER,
                            bg: amber_bg,
                            dot: Some(AMBER),
                        },
                    );
                } else {
                    paint_badge(
                        &painter,
                        Align2::LEFT_TOP,
                        tl,
                        Badge {
                            text: "预览中 · LIVE",
                            font: FontId::proportional(12.0),
                            text_color: TEXT,
                            bg: dark_bg,
                            dot: Some(GREEN),
                        },
                    );
                }
            }
        }

        // Top-right: active format.
        paint_badge(
            &painter,
            Align2::RIGHT_TOP,
            fit.right_top() + Vec2::new(-12.0, 12.0),
            Badge {
                text: &view.format.label(),
                font: FontId::proportional(12.0),
                text_color: TEXT,
                bg: dark_bg,
                dot: None,
            },
        );

        // Bottom-right: measured preview rate.
        if preview.smoothed_fps > 0.0 {
            paint_badge(
                &painter,
                Align2::RIGHT_BOTTOM,
                fit.right_bottom() + Vec2::new(-12.0, -12.0),
                Badge {
                    text: &format!("预览 {:.1} fps", preview.smoothed_fps),
                    font: FontId::monospace(12.0),
                    text_color: Color32::from_rgb(0xC7, 0xD1, 0xDB),
                    bg: dark_bg,
                    dot: None,
                },
            );
        }

        // Dimming overlays for transitions.
        let overlay = if phase.is_switching_format() {
            Some("正在切换格式…")
        } else if closing {
            Some("正在关闭摄像头…")
        } else {
            None
        };
        if let Some(text) = overlay {
            painter.rect_filled(
                fit,
                CornerRadius::same(4),
                Color32::from_rgba_unmultiplied(0x06, 0x08, 0x0A, 140),
            );
            let time = ui.input(|i| i.time);
            widgets::paint_spinner(
                &painter,
                fit.center() - Vec2::new(0.0, 14.0),
                16.0,
                time,
                AMBER,
            );
            painter.text(
                fit.center() + Vec2::new(0.0, 26.0),
                Align2::CENTER_CENTER,
                text,
                FontId::proportional(14.0),
                TEXT,
            );
        }
    }

    if has_image {
        return;
    }

    // No image yet: show a state view covering the canvas.
    let content = Rect::from_center_size(
        rect.center(),
        Vec2::new((rect.width() - 64.0).clamp(320.0, 560.0), 300.0),
    );
    let mut builder = UiBuilder::new()
        .max_rect(content)
        .layout(Layout::top_down(egui::Align::Center));
    let _ = &mut builder;
    ui.scope_builder(builder, |ui| match &phase {
        CameraPhase::Opening { device } => {
            ui.add_space(60.0);
            widgets::spinner(ui, 18.0);
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new("正在打开摄像头…")
                    .size(17.0)
                    .color(TEXT),
            );
            ui.label(egui::RichText::new(&device.name).size(12.5).color(MUTED));
        }
        CameraPhase::Closed => {
            if let Some(failure) = controller.camera_error().cloned() {
                ui.add_space(22.0);
                state_icon(ui, Icon::Warning, RED);
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("无法打开摄像头")
                        .size(19.0)
                        .color(TEXT)
                        .strong(),
                );
                if let Some(name) = &failure.device_name {
                    ui.label(egui::RichText::new(name).size(12.5).color(MUTED));
                }
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(failure.error.to_string())
                        .size(13.0)
                        .color(RED_LIGHT),
                );
                if let Some(hint) = failure.error.hint() {
                    ui.label(
                        egui::RichText::new(format!("提示：{hint}"))
                            .size(12.0)
                            .color(MUTED),
                    );
                }
                ui.add_space(14.0);
                let resp = PillButton::new("重试", 132.0, 40.0, AMBER, DARK_TEXT)
                    .icon(Icon::Refresh)
                    .show(ui);
                if resp.clicked() {
                    if let Err(err) = controller.open_device(&failure.device_id) {
                        tracing::warn!(%err, "重试打开摄像头失败");
                    }
                }
            } else if controller.devices_loading() && !controller.devices_loaded_once() {
                ui.add_space(70.0);
                widgets::spinner(ui, 18.0);
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new("正在查找摄像头…")
                        .size(16.0)
                        .color(TEXT),
                );
            } else if controller.devices().is_empty() {
                ui.add_space(22.0);
                state_icon(ui, Icon::Camera, MUTED);
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("未发现摄像头")
                        .size(19.0)
                        .color(TEXT)
                        .strong(),
                );
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new(permission_hint())
                        .size(12.5)
                        .color(MUTED),
                );
                ui.add_space(14.0);
                let resp = PillButton::new("刷新设备", 140.0, 40.0, AMBER, DARK_TEXT)
                    .icon(Icon::Refresh)
                    .show(ui);
                if resp.clicked() {
                    if let Err(err) = controller.refresh_devices() {
                        tracing::warn!(%err, "刷新设备失败");
                    }
                }
            } else if let Some(info) = controller.selected_device_info().cloned() {
                ui.add_space(36.0);
                state_icon(ui, Icon::Camera, AMBER);
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(&info.name)
                        .size(19.0)
                        .color(TEXT)
                        .strong(),
                );
                ui.label(
                    egui::RichText::new("摄像头尚未打开，点击下方按钮开始预览")
                        .size(12.5)
                        .color(MUTED),
                );
                ui.add_space(16.0);
                let resp = PillButton::new("打开预览", 140.0, 40.0, AMBER, DARK_TEXT)
                    .icon(Icon::Camera)
                    .show(ui);
                if resp.clicked() {
                    if let Err(err) = controller.open_device(&info.id) {
                        tracing::warn!(%err, "打开摄像头失败");
                    }
                }
            }
        }
        CameraPhase::Streaming(_) | CameraPhase::SwitchingFormat(_) => {
            ui.add_space(70.0);
            widgets::spinner(ui, 18.0);
            ui.add_space(12.0);
            let text = if phase.is_switching_format() {
                "正在切换格式…"
            } else if closing {
                "正在关闭摄像头…"
            } else {
                "正在等待第一帧画面…"
            };
            ui.label(egui::RichText::new(text).size(16.0).color(TEXT));
        }
    });
}

fn state_icon(ui: &mut Ui, icon: Icon, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(76.0), Sense::hover());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), 38.0, CARD);
    painter.circle_stroke(rect.center(), 38.0, Stroke::new(1.0_f32, BORDER));
    widgets::paint_icon(
        painter,
        icon,
        Rect::from_center_size(rect.center(), Vec2::splat(34.0)),
        color,
    );
}

fn permission_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "请确认摄像头已连接，并在“系统设置 → 隐私与安全性 → 摄像头”中允许 Camera Studio 访问摄像头"
    } else if cfg!(target_os = "windows") {
        "请确认摄像头已连接，并在“设置 → 隐私和安全性 → 相机”中允许桌面应用访问相机"
    } else {
        "请确认摄像头已连接，并确保当前用户属于 video 组（sudo usermod -aG video $USER 后重新登录）"
    }
}
