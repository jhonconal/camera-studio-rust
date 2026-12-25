//! Desktop shell: top bar, preview canvas, right inspector, bottom bar,
//! toasts, exit overlay and the built-in file picker.
//!
//! All business logic lives in [`AppController`]; this module only renders the
//! controller's state, turns clicks into controller commands and reports
//! validation errors as transient notices.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use camera_app::{AppController, CameraPhase, RecordingPhase, ToastKind};
#[cfg(not(feature = "demo"))]
use camera_capture::NokhwaBackend;
use camera_core::{ControlKind, DeviceId, VideoFormat};
use eframe::egui::{
    self, Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Frame, Id, Key,
    Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, TextureHandle, TextureOptions, Ui, Vec2,
    ViewportCommand,
};

use crate::file_picker::{FilePicker, PickerMode, PickerOutcome};
use crate::inspector::{self, InspectorCtx, InspectorTab, OutPatch, UiAction, WmPatch};
use crate::preview::{preview_panel, PreviewState};
use crate::state::UiState;
use crate::theme::*;
use crate::widgets::{self, Icon, PillButton};

const TOAST_FADE: Duration = Duration::from_millis(300);
const MAX_VISIBLE_TOASTS: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrimaryStyle {
    Amber,
    Secondary,
}

enum TopAction {
    SelectDevice(DeviceId),
    Open(DeviceId),
    CloseCamera,
    Refresh,
}

enum BottomAction {
    Snapshot,
    StartRecording,
    StopRecording,
    OpenDir,
}

pub struct CameraStudioApp {
    controller: AppController,
    preview: PreviewState,
    ui_state: UiState,
    brand_logo: TextureHandle,
    tab: InspectorTab,
    picker: Option<FilePicker>,
    closing_wait: bool,
    close_sent: bool,
    last_view_key: Option<(DeviceId, VideoFormat)>,
}

fn load_brand_logo(ctx: &egui::Context) -> TextureHandle {
    const LOGO_PNG: &[u8] = include_bytes!("../../../assets/icons/logo-mark.png");
    let decoded = image::load_from_memory(LOGO_PNG)
        .expect("embedded assets/icons/logo-mark.png must be a valid PNG")
        .to_rgba8();
    let (width, height) = decoded.dimensions();
    let image = ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &decoded);
    ctx.load_texture("brand_logo", image, TextureOptions::LINEAR)
}

impl CameraStudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::theme::install(&cc.egui_ctx);
        let brand_logo = load_brand_logo(&cc.egui_ctx);
        #[cfg(feature = "demo")]
        let backend: Arc<dyn camera_core::CameraBackend> =
            Arc::new(crate::demo::DemoBackend::new());
        #[cfg(not(feature = "demo"))]
        let backend: Arc<dyn camera_core::CameraBackend> = Arc::new(NokhwaBackend::new());
        let controller =
            AppController::with_settings_path(backend, camera_app::default_settings_path());
        let repaint_ctx = cc.egui_ctx.clone();
        controller.set_waker(Some(Box::new(move || repaint_ctx.request_repaint())));
        let ui_state = UiState::new(controller.settings());
        let mut app = Self {
            controller,
            preview: PreviewState::new(),
            ui_state,
            brand_logo,
            tab: InspectorTab::Device,
            picker: None,
            closing_wait: false,
            close_sent: false,
            last_view_key: None,
        };
        if let Err(err) = app.controller.refresh_devices() {
            app.ui_state.notice(ToastKind::Warning, err);
        }
        app
    }

    // ------------------------------------------------------------------
    // Close handling and shortcuts
    // ------------------------------------------------------------------

    fn handle_close(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.controller.shutdown_ready() {
                // Nothing in flight: let the window close. `on_exit` joins
                // the worker threads within a bounded timeout.
            } else if !self.controller.is_shutting_down() {
                if !self.controller.begin_shutdown() {
                    // A recording is being finalized; keep the window open
                    // behind the shutdown overlay until it is saved.
                    ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                    self.closing_wait = true;
                }
            } else {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose);
                self.closing_wait = true;
            }
        }
        if self.closing_wait && self.controller.shutdown_ready() && !self.close_sent {
            self.close_sent = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if self.picker.is_some()
            || self.closing_wait
            || self.controller.is_shutting_down()
            || ctx.wants_keyboard_input()
        {
            return;
        }
        let (record_key, snap_key) = ctx.input(|i| {
            let plain = !i.modifiers.ctrl && !i.modifiers.command && !i.modifiers.alt;
            (
                plain && i.key_pressed(Key::R),
                plain && i.key_pressed(Key::P),
            )
        });
        if record_key {
            self.toggle_recording();
        }
        if snap_key {
            self.do_snapshot();
        }
    }

    fn toggle_recording(&mut self) {
        match self.controller.recording_phase() {
            RecordingPhase::Idle => {
                if let Err(err) = self.controller.start_recording() {
                    self.ui_state.notice(ToastKind::Warning, err);
                }
            }
            RecordingPhase::Recording { .. } => {
                if let Err(err) = self.controller.stop_recording() {
                    self.ui_state.notice(ToastKind::Warning, err);
                }
            }
            RecordingPhase::Starting { .. } | RecordingPhase::Stopping { .. } => {}
        }
    }

    fn do_snapshot(&mut self) {
        if let Err(err) = self.controller.snapshot() {
            self.ui_state.notice(ToastKind::Warning, err);
        }
    }

    fn open_output_dir(&mut self) {
        let dir = self.controller.settings().output.output_dir.clone();
        if let Err(err) = camera_media::open_output_dir(&dir) {
            self.ui_state.notice(ToastKind::Error, err.to_string());
        }
    }

    // ------------------------------------------------------------------
    // Applying actions returned by the panels
    // ------------------------------------------------------------------

    fn apply_top_action(&mut self, action: TopAction) {
        let result = match action {
            TopAction::SelectDevice(id) => self.controller.select_device(&id),
            TopAction::Open(id) => self.controller.open_device(&id),
            TopAction::CloseCamera => self.controller.close_camera(),
            TopAction::Refresh => self.controller.refresh_devices(),
        };
        if let Err(err) = result {
            self.ui_state.notice(ToastKind::Warning, err);
        }
    }

    fn apply_bottom_action(&mut self, action: BottomAction) {
        match action {
            BottomAction::Snapshot => self.do_snapshot(),
            BottomAction::StartRecording => {
                if let Err(err) = self.controller.start_recording() {
                    self.ui_state.notice(ToastKind::Warning, err);
                }
            }
            BottomAction::StopRecording => {
                if let Err(err) = self.controller.stop_recording() {
                    self.ui_state.notice(ToastKind::Warning, err);
                }
            }
            BottomAction::OpenDir => self.open_output_dir(),
        }
    }

    fn apply_action(&mut self, action: UiAction) {
        match action {
            UiAction::SetFormat(format) => {
                if let Err(err) = self.controller.set_format(&format) {
                    self.ui_state.notice(ToastKind::Warning, err);
                }
            }
            UiAction::SetControl { id, value } => {
                if let Err(err) = self.controller.set_control(&id, value) {
                    // Drop the local draft so the slider shows the device
                    // value again on the next frame.
                    self.ui_state.slider_drafts.remove(&id);
                    self.ui_state.notice(ToastKind::Error, err);
                }
            }
            UiAction::Watermark(patch) => self.apply_wm_patch(patch),
            UiAction::Output(patch) => self.apply_out_patch(patch),
            UiAction::OpenPicker { mode, start_dir } => {
                let fallback_dir = match mode {
                    PickerMode::Image => None,
                    PickerMode::Folder => {
                        Some(self.controller.settings().output.output_dir.clone())
                    }
                };
                self.picker = Some(FilePicker::open(mode, start_dir.or(fallback_dir)));
            }
        }
    }

    fn apply_wm_patch(&mut self, patch: WmPatch) {
        let mut spec = self.controller.settings().watermark.clone();
        match patch {
            WmPatch::Enabled(value) => {
                if value && !inspector::watermark_has_content(&spec) {
                    self.ui_state.notice(
                        ToastKind::Warning,
                        "请先填写水印文字或选择 Logo 图片，再启用水印",
                    );
                    return;
                }
                spec.enabled = value;
            }
            WmPatch::Text(text) => {
                spec.text = text;
                if spec.enabled && spec.text.trim().is_empty() && spec.image_path.is_none() {
                    self.ui_state
                        .notice(ToastKind::Warning, "水印文字为空且未选择 Logo，水印已关闭");
                }
            }
            WmPatch::Logo(path) => spec.image_path = path,
            WmPatch::Anchor(anchor) => spec.anchor = anchor,
            WmPatch::Margin(value) => spec.margin_pct = value,
            WmPatch::Size(value) => spec.size_pct = value,
            WmPatch::ImageWidth(value) => spec.image_width_pct = value,
            WmPatch::Opacity(value) => spec.opacity = value,
            WmPatch::Plate(value) => spec.plate = value,
        }
        if spec.normalized() == self.controller.settings().watermark {
            return;
        }
        if let Err(err) = self.controller.update_watermark(spec) {
            self.ui_state.notice(ToastKind::Error, err);
            self.ui_state.sync_from(self.controller.settings());
        }
    }

    fn apply_out_patch(&mut self, patch: OutPatch) {
        let mut output = self.controller.settings().output.clone();
        match patch {
            OutPatch::Dir(dir) => output.output_dir = dir,
            OutPatch::Template(template) => output.file_name_template = template,
            OutPatch::Container(container) => output.container = container,
            OutPatch::Codec(codec) => output.video_codec = codec,
            OutPatch::Quality(quality) => output.quality = quality,
            OutPatch::SnapshotFormat(format) => output.snapshot_format = format,
            OutPatch::JpegQuality(quality) => output.jpeg_quality = quality,
        }
        if output == self.controller.settings().output {
            return;
        }
        if let Err(err) = self.controller.update_output(output) {
            self.ui_state.notice(ToastKind::Error, err);
            self.ui_state.sync_from(self.controller.settings());
        }
    }

    // ------------------------------------------------------------------
    // Frame
    // ------------------------------------------------------------------

    fn draw(&mut self, ctx: &egui::Context) {
        let settings = self.controller.settings().clone();

        let mut top_action = None;
        egui::TopBottomPanel::top("cs_top_bar")
            .exact_height(64.0)
            .frame(
                Frame::NONE
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(16, 0))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                top_action = top_bar(ui, &self.controller, &self.brand_logo);
            });

        let mut bottom_action = None;
        egui::TopBottomPanel::bottom("cs_bottom_bar")
            .exact_height(76.0)
            .frame(
                Frame::NONE
                    .fill(PANEL)
                    .inner_margin(Margin::symmetric(16, 0))
                    .stroke(Stroke::new(1.0_f32, BORDER)),
            )
            .show(ctx, |ui| {
                bottom_action = bottom_bar(ui, &self.controller);
            });

        let recording_busy = self.controller.recording_phase().is_busy();
        let mut inspector_actions: Vec<UiAction> = Vec::new();
        {
            let Self {
                controller,
                ui_state,
                tab,
                ..
            } = self;
            egui::SidePanel::right("cs_inspector")
                .exact_width(384.0)
                .resizable(false)
                .frame(
                    Frame::NONE
                        .fill(PANEL)
                        .inner_margin(Margin::symmetric(14, 12))
                        .stroke(Stroke::new(1.0_f32, BORDER)),
                )
                .show(ctx, |ui| {
                    let inspector_ctx = InspectorCtx {
                        settings: &settings,
                        phase: controller.camera_phase(),
                        recording_busy,
                        ffmpeg: controller.ffmpeg(),
                        selected_device: controller.selected_device_info(),
                        shutting_down: controller.is_shutting_down(),
                    };
                    inspector_actions =
                        inspector::inspector_panel(ui, &inspector_ctx, ui_state, tab);
                });
        }

        {
            let Self {
                controller,
                preview,
                ..
            } = self;
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(PREVIEW_BG))
                .show(ctx, |ui| {
                    preview_panel(ui, controller, preview);
                });
        }

        // Apply edits after the whole frame has been painted.
        let mut had_actions = false;
        if let Some(action) = top_action {
            had_actions = true;
            self.apply_top_action(action);
        }
        for action in inspector_actions {
            had_actions = true;
            self.apply_action(action);
        }
        if let Some(action) = bottom_action {
            had_actions = true;
            self.apply_bottom_action(action);
        }

        let overlay = self.closing_wait
            || (self.controller.is_shutting_down() && !self.controller.shutdown_ready());

        if overlay {
            // The picker cannot stay open while the window is closing.
            self.picker = None;
            self.ui_state.prune_notices();
            shutdown_overlay(ctx, &self.controller);
        } else {
            // Built-in file picker modal (foreground).
            let picker_outcome = if let Some(picker) = &mut self.picker {
                let mode = picker.mode();
                Some((mode, picker.show(ctx)))
            } else {
                None
            };
            if let Some((mode, outcome)) = picker_outcome {
                match outcome {
                    PickerOutcome::None => {}
                    PickerOutcome::Cancel => self.picker = None,
                    PickerOutcome::Picked(path) => {
                        self.picker = None;
                        match mode {
                            PickerMode::Image => self.apply_wm_patch(WmPatch::Logo(Some(path))),
                            PickerMode::Folder => self.apply_out_patch(OutPatch::Dir(path)),
                        }
                    }
                }
            }
            if self.picker.is_none() {
                draw_toasts(ctx, &mut self.controller, &mut self.ui_state);
            }
        }

        // Re-sync drafts after actions were applied so rejected values never
        // linger in an unfocused field.
        if had_actions {
            self.ui_state.sync_from(self.controller.settings());
            self.ui_state
                .sync_logo_preview(ctx, &self.controller.settings().watermark);
            ctx.request_repaint();
        }

        let busy = self.controller.recording_phase().is_busy();
        let any_toast = !self.controller.toasts().is_empty() || !self.ui_state.notices.is_empty();
        let phase = self.controller.camera_phase();
        if busy
            || any_toast
            || overlay
            || self.controller.is_closing_camera()
            || phase.is_opening()
            || phase.is_switching_format()
            || self.controller.devices_loading()
        {
            let delay = if overlay {
                Duration::from_millis(33)
            } else {
                Duration::from_millis(100)
            };
            ctx.request_repaint_after(delay);
        }
    }
}

impl eframe::App for CameraStudioApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 1. Drain controller events and pick up the newest preview frame.
        self.controller.poll();
        if let Some(frame) = self.controller.take_preview() {
            self.preview.update(ctx, frame);
        }
        if self.controller.camera_view().is_none() && self.preview.has_texture() {
            self.preview.clear();
        }
        self.ui_state.prune_notices();

        // 2. Window close request: wait for an in-flight recording to finish
        //    before letting the window go away.
        self.handle_close(ctx);

        // 3. Keep drafts and previews in sync with committed settings.
        let settings = self.controller.settings().clone();
        self.ui_state.sync_from(&settings);
        self.ui_state.sync_logo_preview(ctx, &settings.watermark);

        // 4. Slider drafts follow the active control set.
        let view_key = self
            .controller
            .camera_view()
            .map(|v| (v.info.device.id.clone(), v.format.clone()));
        if view_key != self.last_view_key {
            if view_key.is_some() || self.last_view_key.is_some() {
                self.ui_state.slider_drafts.clear();
            }
            self.last_view_key = view_key;
        }
        if let Some(view) = self.controller.camera_view() {
            let live: HashSet<&str> = view
                .controls
                .iter()
                .filter(|c| matches!(c.kind, ControlKind::Slider { .. }))
                .map(|c| c.id.as_str())
                .collect();
            self.ui_state
                .slider_drafts
                .retain(|key, _| live.contains(key.as_str()));
        } else {
            self.ui_state.slider_drafts.clear();
        }

        // 5. Keyboard shortcuts (R = record, P = snapshot).
        self.handle_shortcuts(ctx);

        // 6. Draw and apply edits.
        self.draw(ctx);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        let report = self.controller.shutdown_blocking(Duration::from_secs(15));
        if !report.clean {
            tracing::warn!(?report, "退出时未能完全收尾");
        }
    }
}

impl Drop for CameraStudioApp {
    fn drop(&mut self) {
        let _ = self.controller.shutdown_blocking(Duration::from_secs(5));
    }
}

// ---------------------------------------------------------------------------
// Top bar
// ---------------------------------------------------------------------------

fn status_pill_info(controller: &AppController) -> (&'static str, Color32, Color32, Color32) {
    let amber_text = Color32::from_rgb(0xFF, 0xD9, 0x9A);
    match controller.recording_phase() {
        RecordingPhase::Starting { .. } => ("正在启动录制…", AMBER, amber_text, AMBER_BG),
        RecordingPhase::Recording { .. } => ("录制中", RED, RED_LIGHT, RED_BG),
        RecordingPhase::Stopping { .. } => ("正在保存…", AMBER, amber_text, AMBER_BG),
        RecordingPhase::Idle => {
            if controller.is_shutting_down() {
                ("正在退出…", AMBER, amber_text, AMBER_BG)
            } else if controller.is_closing_camera() {
                ("正在关闭…", AMBER, amber_text, AMBER_BG)
            } else {
                match controller.camera_phase() {
                    CameraPhase::Opening { .. } => ("正在打开…", AMBER, amber_text, AMBER_BG),
                    CameraPhase::SwitchingFormat(_) => ("正在切换…", AMBER, amber_text, AMBER_BG),
                    CameraPhase::Streaming(_) => ("预览中", GREEN, GREEN, GREEN_BG),
                    CameraPhase::Closed => ("未连接", MUTED, MUTED, CARD),
                }
            }
        }
    }
}

fn top_bar(
    ui: &mut Ui,
    controller: &AppController,
    brand_logo: &TextureHandle,
) -> Option<TopAction> {
    let mut action = None;
    ui.horizontal_centered(|ui| {
        // Brand mark loaded from assets/icons/logo-mark.png (preserving aspect ratio).
        let (slot, _) = ui.allocate_exact_size(Vec2::new(44.0, 36.0), Sense::hover());
        let [lw, lh] = brand_logo.size();
        let aspect = if lh > 0 {
            lw as f32 / lh as f32
        } else {
            1.5
        };
        let target_w = (slot.height() * aspect).min(slot.width());
        let target_h = target_w / aspect;
        let logo_rect = Rect::from_center_size(slot.center(), Vec2::new(target_w, target_h));
        ui.painter().image(
            brand_logo.id(),
            logo_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        ui.add_space(4.0);
        ui.allocate_ui_with_layout(
            Vec2::new(112.0, 38.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(RichText::new("Camera Studio").size(15.5).color(TEXT).strong());
                ui.label(RichText::new("摄像头工作站").size(11.0).color(MUTED));
            },
        );
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(4.0);

        // Device selector.
        let phase = controller.camera_phase();
        let recording_busy = controller.recording_phase().is_busy();
        let transitioning = phase.is_opening()
            || phase.is_switching_format()
            || controller.is_closing_camera();
        let devices_empty = controller.devices().is_empty();
        let combo_enabled = !recording_busy
            && !transitioning
            && !controller.is_shutting_down()
            && !devices_empty;
        let selected_id = controller.selected_device().cloned();
        let selected_text = if let Some(info) = controller.selected_device_info() {
            format!("{} · {}", info.name, info.backend)
        } else if devices_empty && controller.devices_loading() {
            "正在查找摄像头…".to_string()
        } else if devices_empty {
            "未发现摄像头".to_string()
        } else {
            "选择摄像头".to_string()
        };
        let combo_tip = if controller.is_shutting_down() {
            "正在退出"
        } else if recording_busy {
            "录制中不可切换设备"
        } else if transitioning {
            "请等待当前操作完成"
        } else {
            ""
        };
        let combo_resp = ui
            .add_enabled_ui(combo_enabled, |ui| {
                egui::ComboBox::from_id_salt("top_device_combo")
                    .selected_text(widgets::ellipsize_middle(&selected_text, 28))
                    .width(252.0)
                    .height(280.0)
                    .show_ui(ui, |ui| {
                        for device in controller.devices() {
                            let is_selected = selected_id.as_ref() == Some(&device.id);
                            let label = format!("{} · {}", device.name, device.backend);
                            let resp = ui.selectable_label(is_selected, label);
                            let resp = if let Some(detail) = &device.detail {
                                if detail.trim().is_empty() {
                                    resp
                                } else {
                                    resp.on_hover_text(format!("{}（{}）", detail, device.id))
                                }
                            } else {
                                resp
                            };
                            if resp.clicked() {
                                ui.close_menu();
                                if !is_selected {
                                    action = Some(TopAction::SelectDevice(device.id.clone()));
                                }
                            }
                        }
                    })
                    .response
            })
            .inner;
        if !combo_enabled && !combo_tip.is_empty() {
            combo_resp.on_disabled_hover_text(combo_tip);
        }

        ui.add_space(4.0);

        // Primary camera button: open preview / close preview.
        let primary_label: &str;
        let mut primary_enabled = false;
        let mut primary_disabled_tip = String::new();
        let mut primary_click: Option<TopAction> = None;
        let mut primary_style = PrimaryStyle::Amber;
        if controller.is_shutting_down() {
            primary_label = "正在退出…";
            primary_style = PrimaryStyle::Secondary;
            primary_disabled_tip = "正在退出".into();
        } else if controller.is_closing_camera() {
            primary_label = "正在关闭…";
            primary_style = PrimaryStyle::Secondary;
            primary_disabled_tip = "正在关闭摄像头，请稍候".into();
        } else {
            match phase {
                CameraPhase::Closed => {
                    primary_label = "打开预览";
                    if let Some(id) = selected_id.clone() {
                        primary_enabled = true;
                        primary_click = Some(TopAction::Open(id));
                    } else if controller.devices_loading() {
                        primary_disabled_tip = "正在查找摄像头…".into();
                    } else if devices_empty {
                        primary_disabled_tip =
                            "未发现可用摄像头，请检查连接或权限后点击刷新".into();
                    } else {
                        primary_disabled_tip = "请先选择摄像头".into();
                    }
                }
                CameraPhase::Opening { .. } => {
                    primary_label = "正在打开…";
                    primary_style = PrimaryStyle::Secondary;
                    primary_disabled_tip = "正在打开摄像头，请稍候".into();
                }
                CameraPhase::Streaming(_) => {
                    primary_label = "关闭预览";
                    primary_style = PrimaryStyle::Secondary;
                    if recording_busy {
                        primary_disabled_tip = "录制中不可关闭摄像头，请先停止录制".into();
                    } else {
                        primary_enabled = true;
                        primary_click = Some(TopAction::CloseCamera);
                    }
                }
                CameraPhase::SwitchingFormat(_) => {
                    primary_label = "正在切换…";
                    primary_style = PrimaryStyle::Secondary;
                    primary_disabled_tip = "正在切换格式，请稍候".into();
                }
            }
        }
        let primary_resp = ui
            .add_enabled_ui(primary_enabled, |ui| {
                let button = match primary_style {
                    PrimaryStyle::Amber => PillButton::new(primary_label, 116.0, 36.0, AMBER, DARK_TEXT),
                    PrimaryStyle::Secondary => PillButton::new(primary_label, 116.0, 36.0, CARD, TEXT)
                        .stroke(Stroke::new(1.0_f32, BORDER)),
                };
                button.show(ui)
            })
            .inner;
        if primary_resp.clicked() {
            if let Some(click) = primary_click {
                action = Some(click);
            }
        }
        if !primary_enabled && !primary_disabled_tip.is_empty() {
            primary_resp.on_disabled_hover_text(primary_disabled_tip);
        }

        ui.add_space(4.0);
        // Refresh devices.
        let mut refresh_reason = String::new();
        let refresh_enabled = if controller.is_shutting_down() {
            refresh_reason = "正在退出".into();
            false
        } else if recording_busy {
            refresh_reason = "录制中不可刷新设备列表".into();
            false
        } else if transitioning {
            refresh_reason = "请等待当前操作完成".into();
            false
        } else if controller.devices_loading() {
            refresh_reason = "正在查找摄像头…".into();
            false
        } else {
            true
        };
        let refresh_resp = ui
            .add_enabled_ui(refresh_enabled, |ui| {
                PillButton::new("", 36.0, 36.0, CARD, TEXT)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .icon(Icon::Refresh)
                    .show(ui)
            })
            .inner;
        if refresh_resp.clicked() {
            action = Some(TopAction::Refresh);
        }
        if refresh_enabled {
            refresh_resp.on_hover_text("刷新设备列表");
        } else {
            refresh_resp.on_disabled_hover_text(refresh_reason);
        }

        // Right-aligned status capsules.
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match controller.ffmpeg() {
                Some(info) => {
                    let resp = widgets::status_pill(ui, "FFmpeg 就绪", GREEN, GREEN, GREEN_BG);
                    resp.on_hover_text(format!("FFmpeg {}\n{}", info.version, info.path.display()));
                }
                None => {
                    let resp = widgets::status_pill(ui, "FFmpeg 未找到", AMBER, AMBER, AMBER_BG);
                    resp.on_hover_text(
                        "未找到 FFmpeg：录制不可用。\n请安装 FFmpeg，或设置环境变量 CAMERA_STUDIO_FFMPEG，\n也可将 ffmpeg 可执行文件放在程序同目录。",
                    );
                }
            }
            ui.add_space(2.0);
            let (text, dot, text_color, bg) = status_pill_info(controller);
            widgets::status_pill(ui, text, dot, text_color, bg);
        });
    });
    action
}

// ---------------------------------------------------------------------------
// Bottom bar
// ---------------------------------------------------------------------------

fn snapshot_disabled_reason(controller: &AppController) -> Option<String> {
    if controller.is_shutting_down() {
        return Some("正在退出".into());
    }
    if controller.is_closing_camera() {
        return Some("正在关闭摄像头，请稍候".into());
    }
    match controller.camera_phase() {
        CameraPhase::Closed => Some("请先打开摄像头并等待预览画面".into()),
        CameraPhase::Opening { .. } => Some("正在打开摄像头，请稍候再抓拍".into()),
        CameraPhase::SwitchingFormat(_) => Some("正在切换格式，请稍候再抓拍".into()),
        CameraPhase::Streaming(_) => {
            if matches!(
                controller.recording_phase(),
                RecordingPhase::Starting { .. }
            ) {
                Some("录制正在启动，请稍候再抓拍".into())
            } else {
                None
            }
        }
    }
}

fn start_disabled_reason(controller: &AppController) -> Option<String> {
    if controller.is_shutting_down() {
        return Some("正在退出".into());
    }
    if controller.is_closing_camera() {
        return Some("正在关闭摄像头，请稍候".into());
    }
    match controller.camera_phase() {
        CameraPhase::Closed => return Some("请先打开摄像头并等待预览画面".into()),
        CameraPhase::Opening { .. } => return Some("正在打开摄像头，请稍候".into()),
        CameraPhase::SwitchingFormat(_) => return Some("正在切换格式，请稍候".into()),
        CameraPhase::Streaming(_) => {}
    }
    let Some(ffmpeg) = controller.ffmpeg() else {
        return Some("未找到 FFmpeg，无法录制：请安装 FFmpeg 或设置 CAMERA_STUDIO_FFMPEG".into());
    };
    let codec = controller.settings().output.video_codec;
    if !ffmpeg.supports(codec) {
        return Some(format!(
            "当前 FFmpeg 不支持 {} 编码，请更换编码器或安装支持该编码器的 FFmpeg",
            codec.label()
        ));
    }
    None
}

fn bottom_bar(ui: &mut Ui, controller: &AppController) -> Option<BottomAction> {
    let mut action = None;
    ui.horizontal_centered(|ui| {
        // Snapshot.
        let snap_reason = snapshot_disabled_reason(controller);
        let snap_resp = ui
            .add_enabled_ui(snap_reason.is_none(), |ui| {
                PillButton::new("抓拍", 112.0, 40.0, CARD, TEXT)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .icon(Icon::Camera)
                    .keycap("P")
                    .show(ui)
            })
            .inner;
        if snap_resp.clicked() {
            action = Some(BottomAction::Snapshot);
        }
        if let Some(reason) = &snap_reason {
            snap_resp.on_disabled_hover_text(reason);
        } else {
            snap_resp.on_hover_text("抓拍当前画面（P）");
        }

        ui.add_space(4.0);

        // Record button reflects the recording phase.
        let phase = controller.recording_phase();
        match phase {
            RecordingPhase::Idle => {
                let reason = start_disabled_reason(controller);
                let resp = ui
                    .add_enabled_ui(reason.is_none(), |ui| {
                        PillButton::new("开始录制", 170.0, 40.0, RED, Color32::WHITE)
                            .icon(Icon::Dot)
                            .keycap("R")
                            .show(ui)
                    })
                    .inner;
                if resp.clicked() {
                    action = Some(BottomAction::StartRecording);
                }
                if let Some(reason) = &reason {
                    resp.on_disabled_hover_text(reason);
                } else {
                    resp.on_hover_text("开始录制（R）");
                }
            }
            RecordingPhase::Starting { .. } => {
                ui.add_enabled_ui(false, |ui| {
                    PillButton::new("正在启动…", 170.0, 40.0, CARD, TEXT).show(ui)
                });
            }
            RecordingPhase::Recording { .. } => {
                let resp = PillButton::new(
                    "停止录制",
                    170.0,
                    40.0,
                    Color32::from_rgb(0x3A, 0x1A, 0x1C),
                    Color32::from_rgb(0xFF, 0xD5, 0xD5),
                )
                .stroke(Stroke::new(1.5_f32, RED))
                .icon(Icon::Stop)
                .keycap("R")
                .show(ui);
                if resp.clicked() {
                    action = Some(BottomAction::StopRecording);
                }
                resp.on_hover_text("停止录制并保存（R）");
            }
            RecordingPhase::Stopping { .. } => {
                ui.add_enabled_ui(false, |ui| {
                    PillButton::new("正在保存…", 170.0, 40.0, CARD, TEXT).show(ui)
                });
            }
        }

        ui.add_space(14.0);

        // Clock and recording statistics.
        let live_format = controller.camera_view().map(|v| v.format.clone());
        let (elapsed, clock_color) = match phase {
            RecordingPhase::Recording { started_at, .. } => (started_at.elapsed(), RED_LIGHT),
            RecordingPhase::Stopping { stats, .. } => {
                (Duration::from_secs_f64(stats.elapsed_secs.max(0.0)), TEXT)
            }
            RecordingPhase::Starting { .. } | RecordingPhase::Idle => (Duration::ZERO, TEXT),
        };
        let mut parts: Vec<(String, Color32)> = Vec::new();
        match phase {
            RecordingPhase::Idle => parts.push(("就绪".to_string(), FAINT)),
            RecordingPhase::Starting { .. } => {
                parts.push(("正在启动录制…".to_string(), AMBER));
            }
            RecordingPhase::Recording { stats, .. } => {
                parts.push(("录制中".to_string(), RED_LIGHT));
                if let Some(format) = &live_format {
                    parts.push((
                        format!(" · {} · {} fps", format.resolution_label(), format.fps),
                        MUTED,
                    ));
                }
                parts.push((
                    format!(" · {}", widgets::format_bytes(stats.bytes_written)),
                    MUTED,
                ));
                if stats.frames_dropped > 0 {
                    parts.push((format!(" · 丢帧 {}", stats.frames_dropped), RED));
                }
            }
            RecordingPhase::Stopping { .. } => {
                parts.push(("正在保存录制…".to_string(), AMBER));
            }
        }
        ui.allocate_ui_with_layout(
            Vec2::new(352.0, 50.0),
            Layout::top_down(Align::LEFT),
            |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                ui.label(
                    RichText::new(widgets::format_clock(elapsed))
                        .font(FontId::monospace(20.0))
                        .color(clock_color),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (text, color) in &parts {
                        ui.label(RichText::new(text).size(12.0).color(*color));
                    }
                });
            },
        );

        // Right side: output folder button and current directory.
        let dir = controller.settings().output.output_dir.clone();
        let dir_text = dir.display().to_string();
        let dir_enabled = !controller.is_shutting_down() && !dir.as_os_str().is_empty();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let resp = ui
                .add_enabled_ui(dir_enabled, |ui| {
                    PillButton::new("打开输出目录", 136.0, 34.0, CARD, TEXT)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .icon(Icon::Folder)
                        .font_size(12.5)
                        .show(ui)
                })
                .inner;
            if resp.clicked() {
                action = Some(BottomAction::OpenDir);
            }
            if dir_enabled {
                resp.on_hover_text("在系统文件管理器中打开输出目录");
                let shown = if dir_text.is_empty() {
                    "未设置输出目录".to_string()
                } else {
                    widgets::ellipsize_middle(&dir_text, 28)
                };
                ui.label(RichText::new(shown).size(12.0).color(MUTED))
                    .on_hover_text(dir_text.clone());
            } else {
                resp.on_disabled_hover_text("正在退出");
            }
        });
    });
    action
}

// ---------------------------------------------------------------------------
// Toasts
// ---------------------------------------------------------------------------

struct ToastView {
    id: u64,
    local: bool,
    kind: ToastKind,
    message: String,
    created_at: Instant,
    expires_at: Instant,
}

fn draw_toasts(ctx: &egui::Context, controller: &mut AppController, ui_state: &mut UiState) {
    let mut views: Vec<ToastView> = Vec::new();
    for toast in controller.toasts() {
        views.push(ToastView {
            id: toast.id,
            local: false,
            kind: toast.kind,
            message: toast.message.clone(),
            created_at: toast.created_at,
            expires_at: toast.expires_at,
        });
    }
    for notice in &ui_state.notices {
        views.push(ToastView {
            id: notice.id,
            local: true,
            kind: notice.kind,
            message: notice.message.clone(),
            created_at: notice.created_at,
            expires_at: notice.expires_at,
        });
    }
    if views.is_empty() {
        return;
    }
    views.sort_by_key(|v| v.created_at);
    if views.len() > MAX_VISIBLE_TOASTS {
        let skip = views.len() - MAX_VISIBLE_TOASTS;
        views.drain(0..skip);
    }
    let now = Instant::now();
    let mut dismiss_local: Vec<u64> = Vec::new();
    let mut dismiss_controller: Vec<u64> = Vec::new();

    egui::Area::new(Id::new("cs_toasts"))
        .order(egui::Order::Foreground)
        .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -88.0))
        .interactable(true)
        .show(ctx, |ui| {
            ui.set_width(360.0);
            ui.with_layout(Layout::top_down(Align::Max), |ui| {
                ui.spacing_mut().item_spacing.y = 8.0;
                for view in &views {
                    let remaining = view.expires_at.saturating_duration_since(now);
                    if remaining.is_zero() {
                        continue;
                    }
                    let alpha = if remaining < TOAST_FADE {
                        remaining.as_secs_f32() / TOAST_FADE.as_secs_f32()
                    } else {
                        1.0
                    };
                    let accent = widgets::toast_color(view.kind);
                    let mut dismissed = false;
                    ui.scope(|ui| {
                        ui.multiply_opacity(alpha.clamp(0.0, 1.0));
                        Frame::NONE
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::same(10))
                            .show(ui, |ui| {
                                ui.set_width(340.0);
                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                    let (bar, _) = ui
                                        .allocate_exact_size(Vec2::new(3.0, 36.0), Sense::hover());
                                    ui.painter().rect_filled(bar, CornerRadius::same(2), accent);
                                    ui.add_space(2.0);
                                    ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                                        ui.set_width(286.0);
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.label(
                                            RichText::new(view.kind.label())
                                                .size(11.5)
                                                .color(accent)
                                                .strong(),
                                        );
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&view.message).size(12.8).color(TEXT),
                                            )
                                            .wrap(),
                                        );
                                    });
                                    let (rect, resp) =
                                        ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                                    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                                    widgets::paint_icon(
                                        ui.painter(),
                                        Icon::Close,
                                        rect,
                                        if resp.hovered() { TEXT } else { MUTED },
                                    );
                                    if resp.clicked() {
                                        dismissed = true;
                                    }
                                });
                            });
                    });
                    if dismissed {
                        if view.local {
                            dismiss_local.push(view.id);
                        } else {
                            dismiss_controller.push(view.id);
                        }
                    }
                }
            });
        });

    for id in dismiss_local {
        ui_state.dismiss_notice(id);
    }
    for id in dismiss_controller {
        controller.dismiss_toast(id);
    }
}

// ---------------------------------------------------------------------------
// Shutdown overlay
// ---------------------------------------------------------------------------

fn shutdown_overlay(ctx: &egui::Context, controller: &AppController) {
    let screen = ctx.screen_rect();
    let time = ctx.input(|i| i.time);
    egui::Area::new(Id::new("cs_shutdown_mask"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .interactable(true)
        .show(ctx, |ui| {
            let (rect, _) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(6, 8, 10, 195));
        });

    let phase = controller.recording_phase();
    let path = phase.path().map(|p| p.to_path_buf());
    egui::Area::new(Id::new("cs_shutdown_card"))
        .order(egui::Order::Foreground)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .interactable(false)
        .show(ctx, |ui| {
            Frame::NONE
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                .corner_radius(CornerRadius::same(16))
                .inner_margin(Margin::same(28))
                .show(ui, |ui| {
                    ui.set_width(388.0);
                    ui.vertical_centered(|ui| {
                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(64.0), Sense::hover());
                        widgets::paint_spinner(ui.painter(), rect.center(), 22.0, time, AMBER);
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("正在完成录制，请稍候…")
                                .size(17.0)
                                .color(TEXT)
                                .strong(),
                        );
                        ui.add_space(6.0);
                        match &path {
                            Some(path) => {
                                let full = path.display().to_string();
                                let shown = widgets::ellipsize_middle(&full, 40);
                                ui.label(
                                    RichText::new(format!("即将保存到 {shown}"))
                                        .size(12.5)
                                        .color(MUTED),
                                )
                                .on_hover_text(full);
                            }
                            None => {
                                ui.label(
                                    RichText::new("正在启动并收尾录制…").size(12.5).color(MUTED),
                                );
                            }
                        }
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("正在写入视频文件并安全关闭，请勿强制结束程序。")
                                .size(11.5)
                                .color(FAINT),
                        );
                    });
                });
        });
}
