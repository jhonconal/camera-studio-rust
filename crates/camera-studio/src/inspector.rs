//! Right-hand inspector: camera device and format, driver controls, and
//! watermark / output preferences.
//!
//! The inspector never mutates the controller directly. It reads a snapshot of
//! the application state and records [`UiAction`]s while painting; the shell in
//! `app.rs` applies them in order after the frame has been laid out. That keeps
//! borrows simple and makes it possible for several edits in one frame (for
//! example committing a text field and toggling a switch) to compose.

use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use camera_app::CameraPhase;
use camera_core::{
    Anchor, ContainerFormat, ControlDescriptor, ControlGroup, ControlKind, ControlValue,
    DeviceInfo, FfmpegInfo, PixelFormat, QualityPreset, Settings, SnapshotFormat, VideoCodec,
    VideoFormat, WatermarkSpec,
};
use chrono::Local;
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Layout, Margin, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};

use crate::file_picker::PickerMode;
use crate::state::{SliderDraft, UiState};
use crate::theme::*;
use crate::widgets::{self, Icon, PillButton};

/// Edits to the watermark settings. Applied as patches so that several
/// changes in the same frame compose on top of the latest committed spec.
pub enum WmPatch {
    Enabled(bool),
    Text(String),
    Logo(Option<PathBuf>),
    Anchor(Anchor),
    Margin(f32),
    Size(f32),
    ImageWidth(f32),
    Opacity(f32),
    Plate(bool),
}

/// Edits to the output preferences.
pub enum OutPatch {
    Dir(PathBuf),
    Template(String),
    Container(ContainerFormat),
    Codec(VideoCodec),
    Quality(QualityPreset),
    SnapshotFormat(SnapshotFormat),
    JpegQuality(u8),
}

pub enum UiAction {
    SetFormat(VideoFormat),
    SetControl {
        id: String,
        value: ControlValue,
    },
    Watermark(WmPatch),
    Output(OutPatch),
    OpenPicker {
        mode: PickerMode,
        start_dir: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum InspectorTab {
    Device,
    Controls,
    Output,
}

impl InspectorTab {
    fn index(self) -> u8 {
        match self {
            InspectorTab::Device => 0,
            InspectorTab::Controls => 1,
            InspectorTab::Output => 2,
        }
    }
}

/// Everything the inspector needs to read from the controller for one frame.
pub struct InspectorCtx<'a> {
    pub settings: &'a Settings,
    pub phase: &'a CameraPhase,
    pub recording_busy: bool,
    pub ffmpeg: Option<&'a FfmpegInfo>,
    pub selected_device: Option<&'a DeviceInfo>,
    pub shutting_down: bool,
}

pub fn inspector_panel(
    ui: &mut Ui,
    ctx: &InspectorCtx<'_>,
    state: &mut UiState,
    tab: &mut InspectorTab,
) -> Vec<UiAction> {
    let mut actions = Vec::new();
    tab_bar(ui, tab);
    ui.add_space(12.0);
    ScrollArea::vertical()
        .id_salt(("inspector_scroll", tab.index()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            match tab {
                InspectorTab::Device => device_tab(ui, ctx, &mut actions),
                InspectorTab::Controls => controls_tab(ui, ctx, state, &mut actions),
                InspectorTab::Output => output_tab(ui, ctx, state, &mut actions),
            }
            ui.add_space(8.0);
        });
    actions
}

// ---------------------------------------------------------------------------
// Tab bar
// ---------------------------------------------------------------------------

fn tab_bar(ui: &mut Ui, tab: &mut InspectorTab) {
    let tabs = [
        (InspectorTab::Device, "设备"),
        (InspectorTab::Controls, "控制"),
        (InspectorTab::Output, "输出"),
    ];
    let total_w = ui.available_width();
    let gap = 6.0;
    let w = ((total_w - gap * 2.0) / 3.0).max(40.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (target, label) in tabs {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::click());
            let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
            let selected = *tab == target;
            let painter = ui.painter();
            let fill = if selected {
                Color32::from_rgb(0x2A, 0x24, 0x16)
            } else if resp.hovered() {
                CARD
            } else {
                Color32::TRANSPARENT
            };
            painter.rect_filled(rect, CornerRadius::same(8), fill);
            if selected {
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(8),
                    Stroke::new(1.0_f32, mix(AMBER, CARD, 0.45)),
                    StrokeKind::Inside,
                );
            }
            let text_color = if selected {
                AMBER
            } else if resp.hovered() {
                TEXT
            } else {
                MUTED
            };
            let galley =
                painter.layout_no_wrap(label.to_owned(), FontId::proportional(14.0), text_color);
            painter.galley(rect.center() - galley.size() / 2.0, galley, text_color);
            if resp.clicked() {
                *tab = target;
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn field_label(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(12.5).color(MUTED));
    ui.add_space(2.0);
}

fn note(ui: &mut Ui, text: &str, color: Color32) {
    ui.add_space(4.0);
    ui.label(RichText::new(text).size(12.0).color(color));
}

fn placeholder_card(ui: &mut Ui, icon: Icon, title: &str, body: &str) {
    widgets::card(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
            ui.painter().circle_filled(rect.center(), 24.0, BG);
            widgets::paint_icon(
                ui.painter(),
                icon,
                Rect::from_center_size(rect.center(), Vec2::splat(24.0)),
                MUTED,
            );
            ui.add_space(8.0);
            ui.label(RichText::new(title).size(14.5).color(TEXT).strong());
            ui.add_space(2.0);
            ui.label(RichText::new(body).size(12.0).color(MUTED));
            ui.add_space(10.0);
        });
    });
}

fn combo<T: PartialEq + Clone>(
    ui: &mut Ui,
    id: &str,
    selected_text: &str,
    selected: &T,
    options: &[(T, String)],
) -> Option<T> {
    let mut picked = None;
    egui::ComboBox::from_id_salt(id)
        .selected_text(selected_text.to_owned())
        .width(ui.available_width())
        .height(260.0)
        .show_ui(ui, |ui| {
            for (value, label) in options {
                if ui
                    .selectable_label(value == selected, label.as_str())
                    .clicked()
                {
                    ui.close_menu();
                    if value != selected {
                        picked = Some(value.clone());
                    }
                }
            }
        });
    picked
}

fn format_meta_text(device: &DeviceInfo) -> String {
    let mut meta = device.backend.clone();
    if let Some(detail) = &device.detail {
        let detail = detail.trim();
        if !detail.is_empty() {
            meta.push_str(" · ");
            meta.push_str(detail);
        }
    }
    meta
}

// ---------------------------------------------------------------------------
// Device tab
// ---------------------------------------------------------------------------

fn device_tab(ui: &mut Ui, ctx: &InspectorCtx<'_>, actions: &mut Vec<UiAction>) {
    let view = ctx.phase.view();

    widgets::card(ui, |ui| {
        let (icon, name, meta, id_text, open_text) = if let Some(view) = view {
            let device = &view.info.device;
            (
                Icon::Camera,
                device.name.clone(),
                format_meta_text(device),
                device.id.to_string(),
                Some(view.format.label()),
            )
        } else if let Some(device) = ctx.selected_device {
            (
                Icon::Camera,
                device.name.clone(),
                format_meta_text(device),
                device.id.to_string(),
                None,
            )
        } else {
            (
                Icon::Camera,
                "未选择摄像头".to_string(),
                "请在顶栏的设备列表中选择一个摄像头".to_string(),
                String::new(),
                None,
            )
        };
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(42.0), Sense::hover());
            ui.painter()
                .rect_filled(rect, CornerRadius::same(10), AMBER_BG);
            widgets::paint_icon(
                ui.painter(),
                icon,
                Rect::from_center_size(rect.center(), Vec2::splat(22.0)),
                if view.is_some() { AMBER } else { MUTED },
            );
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(&name).size(15.0).color(TEXT).strong());
                ui.label(
                    RichText::new(widgets::ellipsize_middle(&meta, 36))
                        .size(11.5)
                        .color(MUTED),
                )
                .on_hover_text(&meta);
            });
        });
        if view.is_some() || ctx.selected_device.is_some() {
            ui.add_space(8.0);
            widgets::hsep(ui);
            ui.add_space(6.0);
            if let Some(active) = &open_text {
                key_value_row(ui, "当前画面", active, false);
            } else {
                key_value_row(ui, "状态", "摄像头未打开", false);
            }
            if !id_text.is_empty() {
                key_value_row(ui, "设备标识", &id_text, true);
            }
        }
    });

    let Some(view) = view else {
        ui.add_space(10.0);
        widgets::card(ui, |ui| {
            ui.label(
                RichText::new("打开摄像头后，可在此查看设备信息，并切换分辨率、帧率与像素格式。")
                    .size(12.5)
                    .color(MUTED),
            );
        });
        return;
    };

    let formats = &view.info.capabilities.formats;
    let current = &view.format;
    let streaming = ctx.phase.is_streaming();
    let switching = ctx.phase.is_switching_format();
    let can_switch = streaming && !ctx.recording_busy && !ctx.shutting_down;

    ui.add_space(14.0);
    widgets::section_title(ui, "画面格式");
    ui.add_space(5.0);

    if formats.is_empty() {
        widgets::card(ui, |ui| {
            ui.label(
                RichText::new("未读取到可用格式列表，当前沿用摄像头默认格式。")
                    .size(12.5)
                    .color(MUTED),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!("当前格式：{}", current.label()))
                    .size(12.5)
                    .color(TEXT),
            );
        });
        return;
    }

    // Resolution options: deduplicated, largest area first.
    let mut resolutions: Vec<(u32, u32)> = formats.iter().map(|f| (f.width, f.height)).collect();
    resolutions.sort_by(|a, b| {
        (b.0 as u64 * b.1 as u64)
            .cmp(&(a.0 as u64 * a.1 as u64))
            .then_with(|| b.0.cmp(&a.0))
            .then_with(|| b.1.cmp(&a.1))
    });
    resolutions.dedup();
    let res_options: Vec<((u32, u32), String)> = resolutions
        .iter()
        .map(|&(w, h)| ((w, h), format!("{w}×{h}")))
        .collect();

    // FPS options at the current resolution: highest first.
    let mut fps_list: Vec<u32> = formats
        .iter()
        .filter(|f| f.width == current.width && f.height == current.height)
        .map(|f| f.fps)
        .collect();
    fps_list.sort_unstable_by(|a, b| b.cmp(a));
    fps_list.dedup();
    let fps_options: Vec<(u32, String)> = fps_list
        .iter()
        .map(|&fps| (fps, format!("{fps} fps")))
        .collect();

    // Pixel formats at the current resolution + fps, best first.
    let mut pix_list: Vec<PixelFormat> = formats
        .iter()
        .filter(|f| f.width == current.width && f.height == current.height && f.fps == current.fps)
        .map(|f| f.pixel_format.clone())
        .collect();
    pix_list.sort_by_key(|p| p.preference_rank());
    pix_list.dedup();
    let pix_options: Vec<(PixelFormat, String)> = pix_list
        .iter()
        .map(|p| (p.clone(), p.label().to_owned()))
        .collect();

    let mut picked_res: Option<(u32, u32)> = None;
    let mut picked_fps: Option<u32> = None;
    let mut picked_pix: Option<PixelFormat> = None;

    widgets::card(ui, |ui| {
        ui.add_enabled_ui(can_switch, |ui| {
            field_label(ui, "分辨率");
            picked_res = combo(
                ui,
                "fmt_resolution",
                &current.resolution_label(),
                &(current.width, current.height),
                &res_options,
            );
            ui.add_space(4.0);
            field_label(ui, "帧率");
            picked_fps = combo(
                ui,
                "fmt_fps",
                &format!("{} fps", current.fps),
                &current.fps,
                &fps_options,
            );
            ui.add_space(4.0);
            field_label(ui, "像素格式");
            picked_pix = combo(
                ui,
                "fmt_pixel",
                current.pixel_format.label(),
                &current.pixel_format,
                &pix_options,
            );
        });
        if ctx.recording_busy {
            note(ui, "录制中不可切换格式", AMBER);
        } else if switching {
            note(ui, "正在切换格式…", AMBER);
        } else if !streaming {
            note(ui, "正在打开摄像头，请稍候…", FAINT);
        }
    });

    // Apply combination rules described in docs/DESIGN.md §9.4:
    //  - resolution: keep the current fps when available, else the highest fps
    //    at that resolution, with the best pixel format for (resolution, fps);
    //  - fps: keep the resolution, prefer the best pixel format;
    //  - pixel format: keep the resolution, keep the current fps when the
    //    format supports it, else the highest fps with that pixel format.
    let mut chosen: Option<VideoFormat> = None;
    if let Some((w, h)) = picked_res {
        let keep_fps = formats
            .iter()
            .any(|f| f.width == w && f.height == h && f.fps == current.fps);
        let fps = if keep_fps {
            current.fps
        } else {
            formats
                .iter()
                .filter(|f| f.width == w && f.height == h)
                .map(|f| f.fps)
                .max()
                .unwrap_or(current.fps)
        };
        chosen = best_format_at(formats, w, h, fps);
    } else if let Some(fps) = picked_fps {
        chosen = best_format_at(formats, current.width, current.height, fps);
    } else if let Some(pix) = picked_pix {
        let mut candidates: Vec<&VideoFormat> = formats
            .iter()
            .filter(|f| {
                f.width == current.width && f.height == current.height && f.pixel_format == pix
            })
            .collect();
        candidates.sort_by_key(|a| std::cmp::Reverse(a.fps));
        chosen = candidates
            .iter()
            .find(|f| f.fps == current.fps)
            .copied()
            .or_else(|| candidates.first().copied())
            .cloned();
    }
    if let Some(format) = chosen {
        if format != *current {
            actions.push(UiAction::SetFormat(format));
        }
    }

    ui.add_space(14.0);
    widgets::section_title(ui, &format!("支持格式（{}）", formats.len()));
    ui.add_space(5.0);
    widgets::card(ui, |ui| {
        let mut sorted: Vec<&VideoFormat> = formats.iter().collect();
        sorted.sort_by(|a, b| {
            b.pixels()
                .cmp(&a.pixels())
                .then_with(|| b.fps.cmp(&a.fps))
                .then_with(|| {
                    a.pixel_format
                        .preference_rank()
                        .cmp(&b.pixel_format.preference_rank())
                })
        });
        ScrollArea::vertical()
            .id_salt("supported_formats")
            .max_height(212.0)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                for format in sorted {
                    let is_current = *format == *current;
                    let resp =
                        widgets::format_row(ui, format, is_current, can_switch && !is_current);
                    if resp.clicked() && can_switch && !is_current {
                        actions.push(UiAction::SetFormat(format.clone()));
                    }
                }
            });
    });

    ui.add_space(8.0);
    let effective = if switching {
        format!("切换中，当前仍为：{}", current.label())
    } else {
        format!("实际生效：{}", current.label())
    };
    ui.label(RichText::new(effective).size(12.0).color(MUTED));
}

fn best_format_at(
    formats: &[VideoFormat],
    width: u32,
    height: u32,
    fps: u32,
) -> Option<VideoFormat> {
    formats
        .iter()
        .filter(|f| f.width == width && f.height == height && f.fps == fps)
        .min_by_key(|f| f.pixel_format.preference_rank())
        .cloned()
}

fn key_value_row(ui: &mut Ui, key: &str, value: &str, mono: bool) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(12.0).color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if mono {
                ui.label(
                    RichText::new(widgets::ellipsize_middle(value, 30))
                        .font(FontId::monospace(12.0))
                        .color(Color32::from_rgb(0xCF, 0xD8, 0xE1)),
                )
                .on_hover_text(value);
            } else {
                ui.label(RichText::new(value).size(12.5).color(TEXT));
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Controls tab
// ---------------------------------------------------------------------------

fn controls_tab(
    ui: &mut Ui,
    ctx: &InspectorCtx<'_>,
    state: &mut UiState,
    actions: &mut Vec<UiAction>,
) {
    if ctx.phase.is_switching_format() {
        placeholder_card(
            ui,
            Icon::Camera,
            "正在切换格式…",
            "控制项将在切换完成后刷新",
        );
        return;
    }
    let Some(view) = ctx.phase.view() else {
        placeholder_card(
            ui,
            Icon::Camera,
            "摄像头尚未打开",
            "打开摄像头后，可在此调整曝光、白平衡、图像等控制项",
        );
        return;
    };
    if view.controls.is_empty() {
        placeholder_card(
            ui,
            Icon::Warning,
            "没有可调节的控制项",
            "此摄像头未提供曝光、白平衡或图像调节能力",
        );
        return;
    }

    ui.label(
        RichText::new("控制项修改后即时生效；录制期间仍可调整曝光、焦距、白平衡等。")
            .size(12.0)
            .color(FAINT),
    );

    let mut first_group = true;
    for group in [
        ControlGroup::Exposure,
        ControlGroup::WhiteBalance,
        ControlGroup::Image,
        ControlGroup::Other,
    ] {
        let items: Vec<&ControlDescriptor> =
            view.controls.iter().filter(|c| c.group == group).collect();
        if items.is_empty() {
            continue;
        }
        if !first_group {
            ui.add_space(14.0);
        }
        first_group = false;
        widgets::section_title(ui, group.label());
        ui.add_space(5.0);
        widgets::card(ui, |ui| {
            for (index, descriptor) in items.iter().enumerate() {
                if index > 0 {
                    ui.add_space(8.0);
                    widgets::hsep(ui);
                    ui.add_space(8.0);
                }
                control_row(ui, descriptor, state, actions);
            }
        });
    }
}

fn control_row(
    ui: &mut Ui,
    descriptor: &ControlDescriptor,
    state: &mut UiState,
    actions: &mut Vec<UiAction>,
) {
    let enabled = !descriptor.inactive && !descriptor.read_only;
    let disabled_tip = if descriptor.read_only {
        "只读：摄像头驱动不允许修改"
    } else if descriptor.inactive {
        "当前自动模式下不可用"
    } else {
        ""
    };
    let raw_tip = format!("驱动名称：{}", descriptor.raw_name);

    ui.push_id(&descriptor.id, |ui| {
        if !enabled {
            ui.multiply_opacity(0.45);
        }
        match &descriptor.kind {
            ControlKind::Toggle { value } => {
                let mut clicked = false;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&descriptor.label).size(13.5).color(TEXT))
                        .on_hover_text(&raw_tip);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut resp = widgets::toggle_switch(ui, *value, enabled);
                        if !enabled {
                            resp = resp.on_hover_text(disabled_tip);
                        }
                        if resp.clicked() {
                            clicked = true;
                        }
                    });
                });
                if clicked {
                    actions.push(UiAction::SetControl {
                        id: descriptor.id.clone(),
                        value: ControlValue::Toggle(!*value),
                    });
                }
            }
            ControlKind::Slider {
                value,
                min,
                max,
                step,
                unit,
                ..
            } => {
                let now = Instant::now();
                let key = descriptor.id.clone();
                let entry = state
                    .slider_drafts
                    .entry(key.clone())
                    .or_insert(SliderDraft {
                        value: *value,
                        last_sent: None,
                        last_sent_value: None,
                        dragging: false,
                        owned: false,
                    });
                if !entry.owned {
                    entry.value = *value;
                    entry.dragging = false;
                } else if !entry.dragging {
                    let echoed = *value == entry.value;
                    let timed_out = entry.last_sent.is_some_and(|t| {
                        now.saturating_duration_since(t) >= Duration::from_millis(1200)
                    });
                    if echoed || timed_out {
                        entry.owned = false;
                        entry.value = *value;
                    }
                }
                let mut current = entry.value.clamp(*min, *max);
                let unit_text = if unit.trim().is_empty() {
                    String::new()
                } else if unit.starts_with('%') || unit.starts_with('°') {
                    unit.clone()
                } else {
                    format!(" {}", unit)
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&descriptor.label).size(13.5).color(TEXT))
                        .on_hover_text(&raw_tip);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{current}{unit_text}"))
                                .font(FontId::monospace(12.5))
                                .color(Color32::from_rgb(0xCF, 0xD8, 0xE1)),
                        );
                    });
                });
                ui.add_space(2.0);
                let slider = egui::Slider::new(&mut current, *min..=*max)
                    .step_by((*step).max(1) as f64)
                    .show_value(false);
                let mut resp = ui.add_enabled(enabled, slider);
                if !enabled {
                    resp = resp.on_disabled_hover_text(disabled_tip);
                }

                let mut send: Option<i64> = None;
                if let Some(entry) = state.slider_drafts.get_mut(&key) {
                    if resp.dragged() {
                        entry.dragging = true;
                        entry.owned = true;
                        entry.value = current;
                        let due = entry.last_sent.is_none_or(|t| {
                            now.saturating_duration_since(t) >= Duration::from_millis(80)
                        });
                        if due && entry.last_sent_value != Some(current) {
                            send = Some(current);
                        }
                    } else if resp.drag_stopped() {
                        entry.dragging = false;
                        entry.owned = true;
                        entry.value = current;
                        if entry.last_sent_value != Some(current) {
                            send = Some(current);
                        }
                    } else if resp.changed() {
                        // Keyboard arrows or a click on the track.
                        entry.dragging = false;
                        entry.owned = true;
                        entry.value = current;
                        if entry.last_sent_value != Some(current) {
                            send = Some(current);
                        }
                    } else if entry.dragging && !resp.is_pointer_button_down_on() {
                        // The release was not reported (e.g. the window lost
                        // focus mid-drag): settle with the last value.
                        entry.dragging = false;
                        entry.value = entry.value.clamp(*min, *max);
                        if entry.last_sent_value != Some(entry.value) {
                            send = Some(entry.value);
                        }
                    }
                    if let Some(v) = send {
                        entry.last_sent = Some(Instant::now());
                        entry.last_sent_value = Some(v);
                        actions.push(UiAction::SetControl {
                            id: descriptor.id.clone(),
                            value: ControlValue::Integer(v),
                        });
                    }
                }
            }
            ControlKind::Choice { value, options, .. } => {
                ui.label(RichText::new(&descriptor.label).size(13.5).color(TEXT))
                    .on_hover_text(&raw_tip);
                ui.add_space(2.0);
                let selected_text = options
                    .iter()
                    .find(|o| o.value == *value)
                    .map(|o| o.label.clone())
                    .unwrap_or_else(|| "—".to_string());
                let option_rows: Vec<(i64, String)> =
                    options.iter().map(|o| (o.value, o.label.clone())).collect();
                let mut picked = None;
                ui.add_enabled_ui(enabled, |ui| {
                    let response = egui::ComboBox::from_id_salt(("control_choice", &descriptor.id))
                        .selected_text(selected_text)
                        .width(ui.available_width())
                        .show_ui(ui, |ui| {
                            for (option_value, label) in &option_rows {
                                if ui
                                    .selectable_label(option_value == value, label.as_str())
                                    .clicked()
                                    && option_value != value
                                {
                                    picked = Some(*option_value);
                                }
                            }
                        });
                    if !enabled {
                        response.response.on_disabled_hover_text(disabled_tip);
                    }
                });
                if let Some(option_value) = picked {
                    actions.push(UiAction::SetControl {
                        id: descriptor.id.clone(),
                        value: ControlValue::Integer(option_value),
                    });
                }
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Output tab
// ---------------------------------------------------------------------------

fn output_tab(
    ui: &mut Ui,
    ctx: &InspectorCtx<'_>,
    state: &mut UiState,
    actions: &mut Vec<UiAction>,
) {
    let locked = ctx.recording_busy || ctx.shutting_down;
    if locked {
        egui::Frame::NONE
            .fill(AMBER_BG)
            .stroke(Stroke::new(1.0_f32, mix(AMBER, CARD, 0.55)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                    widgets::paint_icon(ui.painter(), Icon::Warning, rect, AMBER);
                    ui.label(
                        RichText::new("录制中：水印与输出设置已锁定")
                            .size(13.5)
                            .color(Color32::from_rgb(0xFF, 0xD9, 0x9A))
                            .strong(),
                    );
                });
                ui.label(
                    RichText::new("停止录制后即可修改水印与输出设置。")
                        .size(12.0)
                        .color(MUTED),
                );
            });
        ui.add_space(10.0);
    }

    ui.add_enabled_ui(!locked, |ui| {
        if locked {
            ui.multiply_opacity(0.55);
        }
        watermark_section(ui, ctx, state, locked, actions);
        ui.add_space(14.0);
        output_section(ui, ctx, state, locked, actions);
    });
}

fn watermark_section(
    ui: &mut Ui,
    ctx: &InspectorCtx<'_>,
    state: &mut UiState,
    locked: bool,
    actions: &mut Vec<UiAction>,
) {
    let wm = &ctx.settings.watermark;
    widgets::section_title(ui, "水印");
    ui.add_space(5.0);
    widgets::card(ui, |ui| {
        // Master switch.
        ui.horizontal(|ui| {
            ui.label(RichText::new("启用水印").size(14.0).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::toggle_switch(ui, wm.enabled, !locked).clicked() {
                    actions.push(UiAction::Watermark(WmPatch::Enabled(!wm.enabled)));
                }
            });
        });
        ui.add_space(8.0);

        // Text template.
        field_label(ui, "水印文字");
        let resp = ui.add(
            TextEdit::singleline(&mut state.wm_text)
                .desired_width(f32::INFINITY)
                .hint_text("例如：CAM-01  {datetime}")
                .font(FontId::proportional(13.5))
                .margin(Margin::symmetric(8, 6)),
        );
        state.wm_text_focused = resp.has_focus();
        if resp.lost_focus() && state.wm_text != wm.text {
            actions.push(UiAction::Watermark(WmPatch::Text(state.wm_text.clone())));
        }
        ui.label(
            RichText::new(
                "占位符：{camera} 摄像头名 · {date} 日期 · {time} 时间 · {datetime} 日期时间",
            )
            .size(11.5)
            .color(FAINT),
        );
        if wm.enabled && wm.text.trim().is_empty() && wm.image_path.is_none() {
            note(
                ui,
                "已启用水印，但还没有文字或 Logo；请填写文字或选择图片。",
                AMBER,
            );
        }
        ui.add_space(8.0);

        // Anchor grid.
        field_label(ui, "位置");
        ui.horizontal(|ui| {
            if let Some(anchor) = widgets::anchor_grid(ui, wm.anchor, !locked) {
                if anchor != wm.anchor {
                    actions.push(UiAction::Watermark(WmPatch::Anchor(anchor)));
                }
            }
            ui.add_space(8.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(RichText::new(wm.anchor.label()).size(15.0).color(AMBER).strong());
                ui.label(
                    RichText::new("点击九宫格选择水印在画面中的位置。\n多行时 Logo 在上、文字在下，整体按锚点对齐。")
                        .size(11.5)
                        .color(MUTED),
                );
            });
        });
        ui.add_space(10.0);

        // Text sliders.
        if let Some(v) = float_slider(
            ui,
            "wm_size",
            "字号",
            wm.size_pct,
            1.0..=8.0,
            0.1,
            1,
            "% 画面宽度",
            !locked,
        ) {
            actions.push(UiAction::Watermark(WmPatch::Size(v)));
        }
        if let Some(v) = float_slider(
            ui,
            "wm_margin",
            "边距",
            wm.margin_pct,
            0.0..=10.0,
            0.1,
            1,
            "% 画面宽度",
            !locked,
        ) {
            actions.push(UiAction::Watermark(WmPatch::Margin(v)));
        }
        if let Some(v) = float_slider(
            ui,
            "wm_opacity",
            "不透明度",
            wm.opacity * 100.0,
            10.0..=100.0,
            1.0,
            0,
            "%",
            !locked,
        ) {
            actions.push(UiAction::Watermark(WmPatch::Opacity(v / 100.0)));
        }

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("文字底板").size(13.5).color(TEXT));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::toggle_switch(ui, wm.plate, !locked).clicked() {
                    actions.push(UiAction::Watermark(WmPatch::Plate(!wm.plate)));
                }
            });
        });
        ui.label(
            RichText::new("在文字背后叠加半透明深色衬底，提升画面可读性。")
                .size(11.5)
                .color(FAINT),
        );

        ui.add_space(8.0);
        widgets::hsep(ui);
        ui.add_space(8.0);

        // Logo image.
        field_label(ui, "Logo 图片（可选）");
        ui.horizontal(|ui| {
            let button_w = 92.0;
            let clear_w = 52.0;
            let gaps = 16.0;
            let field_w = (ui.available_width() - button_w - clear_w - gaps).max(80.0);
            let resp = ui.add_sized(
                [field_w, 30.0],
                TextEdit::singleline(&mut state.wm_logo)
                    .hint_text("PNG / JPEG 路径")
                    .font(FontId::proportional(12.5))
                    .margin(Margin::symmetric(8, 6)),
            );
            state.wm_logo_focused = resp.has_focus();
            if resp.lost_focus() {
                let parsed = parse_optional_path(&state.wm_logo);
                if parsed != wm.image_path {
                    actions.push(UiAction::Watermark(WmPatch::Logo(parsed)));
                }
            }
            if PillButton::new("选择图片…", button_w, 30.0, CARD, TEXT)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .font_size(12.5)
                .show(ui)
                .clicked()
            {
                let start = wm
                    .image_path
                    .as_ref()
                    .and_then(|p| p.parent().map(|d| d.to_path_buf()));
                actions.push(UiAction::OpenPicker {
                    mode: PickerMode::Image,
                    start_dir: start,
                });
            }
            if PillButton::new("清除", clear_w, 30.0, CARD, TEXT)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .font_size(12.5)
                .show(ui)
                .clicked()
            {
                state.wm_logo.clear();
                if wm.image_path.is_some() {
                    actions.push(UiAction::Watermark(WmPatch::Logo(None)));
                }
            }
        });

        // Logo thumbnail or load error.
        if wm.image_path.is_some() {
            ui.add_space(6.0);
            if let Some(err) = &state.logo_preview.error {
                let short = widgets::ellipsize_middle(err, 56);
                ui.label(
                    RichText::new(format!("无法加载图片：{short}"))
                        .size(12.0)
                        .color(RED),
                )
                .on_hover_text(err);
            } else if let Some(texture) = &state.logo_preview.texture {
                let [tw, th] = texture.size();
                let tw_f = tw.max(1) as f32;
                let th_f = th.max(1) as f32;
                let scale = (150.0 / tw_f).min(64.0 / th_f).min(1.0);
                let size = Vec2::new((tw_f * scale).max(4.0), (th_f * scale).max(4.0));
                ui.horizontal(|ui| {
                    egui::Frame::NONE
                        .fill(BG)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::same(4))
                        .show(ui, |ui| {
                            ui.add(egui::Image::new((texture.id(), size)));
                        });
                    ui.label(
                        RichText::new(format!("{tw}×{th}"))
                            .font(FontId::monospace(11.5))
                            .color(FAINT),
                    );
                });
            } else {
                ui.label(RichText::new("正在加载图片…").size(12.0).color(MUTED));
            }
        }

        ui.add_space(6.0);
        if let Some(v) = float_slider(
            ui,
            "wm_logo_width",
            "Logo 宽度",
            wm.image_width_pct,
            3.0..=40.0,
            0.5,
            1,
            "% 画面宽度",
            !locked,
        ) {
            actions.push(UiAction::Watermark(WmPatch::ImageWidth(v)));
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn float_slider(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: f32,
    range: RangeInclusive<f32>,
    step: f64,
    decimals: usize,
    suffix: &str,
    enabled: bool,
) -> Option<f32> {
    let mut v = value;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(13.0).color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{value:.decimals$}{suffix}"))
                    .font(FontId::monospace(12.5))
                    .color(Color32::from_rgb(0xCF, 0xD8, 0xE1)),
            );
        });
    });
    let resp = ui
        .push_id(id, |ui| {
            ui.add_enabled(
                enabled,
                egui::Slider::new(&mut v, range)
                    .step_by(step)
                    .show_value(false),
            )
        })
        .inner;
    if enabled && resp.changed() {
        Some(v)
    } else {
        None
    }
}

fn int_slider(
    ui: &mut Ui,
    id: &str,
    label: &str,
    value: i64,
    range: RangeInclusive<i64>,
    suffix: &str,
    enabled: bool,
) -> Option<i64> {
    let mut v = value;
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(13.0).color(MUTED));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{value}{suffix}"))
                    .font(FontId::monospace(12.5))
                    .color(Color32::from_rgb(0xCF, 0xD8, 0xE1)),
            );
        });
    });
    let resp = ui
        .push_id(id, |ui| {
            ui.add_enabled(
                enabled,
                egui::Slider::new(&mut v, range)
                    .step_by(1.0)
                    .show_value(false),
            )
        })
        .inner;
    if enabled && resp.changed() {
        Some(v)
    } else {
        None
    }
}

fn parse_optional_path(text: &str) -> Option<PathBuf> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(PathBuf::from(trimmed))
    }
}

fn output_section(
    ui: &mut Ui,
    ctx: &InspectorCtx<'_>,
    state: &mut UiState,
    locked: bool,
    actions: &mut Vec<UiAction>,
) {
    let out = &ctx.settings.output;
    widgets::section_title(ui, "文件与编码");
    ui.add_space(5.0);
    widgets::card(ui, |ui| {
        // Output directory.
        field_label(ui, "输出目录");
        let resp = ui.add(
            TextEdit::singleline(&mut state.out_dir)
                .desired_width(f32::INFINITY)
                .font(FontId::proportional(12.5))
                .margin(Margin::symmetric(8, 6)),
        );
        state.out_dir_focused = resp.has_focus();
        if resp.lost_focus() {
            let trimmed = state.out_dir.trim().to_string();
            let parsed = PathBuf::from(&trimmed);
            if parsed != out.output_dir {
                actions.push(UiAction::Output(OutPatch::Dir(parsed)));
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if PillButton::new("选择文件夹…", 114.0, 30.0, CARD, TEXT)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .icon(Icon::Folder)
                .font_size(12.5)
                .show(ui)
                .clicked()
            {
                let start = if out.output_dir.is_dir() {
                    Some(out.output_dir.clone())
                } else {
                    None
                };
                actions.push(UiAction::OpenPicker {
                    mode: PickerMode::Folder,
                    start_dir: start,
                });
            }
            if PillButton::new("恢复默认", 86.0, 30.0, CARD, TEXT)
                .stroke(Stroke::new(1.0_f32, BORDER))
                .font_size(12.5)
                .show(ui)
                .clicked()
            {
                let default_dir = camera_app::default_output_dir();
                state.out_dir = default_dir.display().to_string();
                if default_dir != out.output_dir {
                    actions.push(UiAction::Output(OutPatch::Dir(default_dir)));
                }
            }
        });
        ui.add_space(8.0);

        // File-name template.
        field_label(ui, "文件名模板");
        let resp = ui.add(
            TextEdit::singleline(&mut state.out_template)
                .desired_width(f32::INFINITY)
                .font(FontId::proportional(13.0))
                .margin(Margin::symmetric(8, 6)),
        );
        state.out_template_focused = resp.has_focus();
        if resp.lost_focus() && state.out_template != out.file_name_template {
            actions.push(UiAction::Output(OutPatch::Template(
                state.out_template.clone(),
            )));
        }
        ui.label(
            RichText::new("占位符：{camera} 摄像头名 · {date} YYYYMMDD · {time} HHMMSS · {datetime} YYYYMMDD-HHMMSS")
                .size(11.5)
                .color(FAINT),
        );
        let camera_name = ctx
            .phase
            .view()
            .map(|v| v.info.device.name.clone())
            .or_else(|| ctx.selected_device.map(|d| d.name.clone()))
            .unwrap_or_else(|| "camera".to_string());
        let example = format!(
            "{}.{}",
            camera_media::expand_file_name_template(
                &state.out_template,
                &camera_name,
                &Local::now()
            ),
            out.container.extension()
        );
        let shown_example = widgets::ellipsize_middle(&example, 42);
        ui.label(
            RichText::new(format!("示例：{shown_example}"))
                .font(FontId::monospace(12.0))
                .color(Color32::from_rgb(0xCF, 0xD8, 0xE1)),
        )
        .on_hover_text(example);

        ui.add_space(10.0);
        widgets::hsep(ui);
        ui.add_space(10.0);

        // Container.
        field_label(ui, "录制格式");
        let container_sel = match out.container {
            ContainerFormat::Mp4 => 0,
            ContainerFormat::Mkv => 1,
        };
        if let Some(index) = widgets::segmented(
            ui,
            "out_container",
            &["MP4", "MKV"],
            &[true, true],
            Some(container_sel),
            !locked,
        ) {
            let next = if index == 0 {
                ContainerFormat::Mp4
            } else {
                ContainerFormat::Mkv
            };
            if next != out.container {
                actions.push(UiAction::Output(OutPatch::Container(next)));
            }
        }
        ui.add_space(10.0);

        // Video codec.
        field_label(ui, "视频编码");
        let h264_ok = ctx.ffmpeg.is_some_and(|f| f.supports(VideoCodec::H264));
        let h265_ok = ctx.ffmpeg.is_some_and(|f| f.supports(VideoCodec::H265));
        let codec_sel = match out.video_codec {
            VideoCodec::H264 => 0,
            VideoCodec::H265 => 1,
        };
        if let Some(index) = widgets::segmented(
            ui,
            "out_codec",
            &["H.264", "H.265"],
            &[h264_ok, h265_ok],
            Some(codec_sel),
            !locked,
        ) {
            let next = if index == 0 {
                VideoCodec::H264
            } else {
                VideoCodec::H265
            };
            if next != out.video_codec {
                actions.push(UiAction::Output(OutPatch::Codec(next)));
            }
        }
        if ctx.ffmpeg.is_none() {
            note(
                ui,
                "未找到 FFmpeg，录制不可用。请安装 FFmpeg 或设置 CAMERA_STUDIO_FFMPEG。",
                AMBER,
            );
        } else if out.video_codec == VideoCodec::H265 && !h265_ok {
            note(
                ui,
                "当前 FFmpeg 不支持 H.265 编码，请改用 H.264 或更换 FFmpeg。",
                AMBER,
            );
        } else if !h265_ok {
            note(ui, "当前 FFmpeg 不支持 H.265 编码，已禁用该选项。", FAINT);
        } else if !h264_ok {
            note(ui, "当前 FFmpeg 不支持 H.264 编码，已禁用该选项。", FAINT);
        }
        ui.add_space(10.0);

        // Quality preset.
        field_label(ui, "视频质量");
        let quality_sel = match out.quality {
            QualityPreset::High => 0,
            QualityPreset::Standard => 1,
            QualityPreset::Light => 2,
        };
        if let Some(index) = widgets::segmented(
            ui,
            "out_quality",
            &["高质量", "标准", "轻量"],
            &[true, true, true],
            Some(quality_sel),
            !locked,
        ) {
            let next = match index {
                0 => QualityPreset::High,
                1 => QualityPreset::Standard,
                _ => QualityPreset::Light,
            };
            if next != out.quality {
                actions.push(UiAction::Output(OutPatch::Quality(next)));
            }
        }
        ui.label(
            RichText::new(format!(
                "CRF {} · 编码预设 {}（{}）",
                out.quality.crf(),
                out.quality.preset(),
                out.video_codec.label()
            ))
            .size(11.5)
            .color(FAINT),
        );

        ui.add_space(10.0);
        widgets::hsep(ui);
        ui.add_space(10.0);

        // Snapshot format.
        field_label(ui, "抓拍格式");
        let snap_sel = match out.snapshot_format {
            SnapshotFormat::Png => 0,
            SnapshotFormat::Jpeg => 1,
        };
        if let Some(index) = widgets::segmented(
            ui,
            "out_snapshot",
            &["PNG（无损）", "JPEG（体积小）"],
            &[true, true],
            Some(snap_sel),
            !locked,
        ) {
            let next = if index == 0 {
                SnapshotFormat::Png
            } else {
                SnapshotFormat::Jpeg
            };
            if next != out.snapshot_format {
                actions.push(UiAction::Output(OutPatch::SnapshotFormat(next)));
            }
        }
        if out.snapshot_format == SnapshotFormat::Jpeg {
            ui.add_space(6.0);
            if let Some(v) = int_slider(
                ui,
                "out_jpeg_quality",
                "JPEG 质量",
                out.jpeg_quality as i64,
                60..=100,
                "",
                !locked,
            ) {
                if v as u8 != out.jpeg_quality {
                    actions.push(UiAction::Output(OutPatch::JpegQuality(v as u8)));
                }
            }
        }
    });
}

/// Helper used by the app when a watermark becomes empty: kept here so the
/// definition of "no visible content" lives next to the output inspector.
pub fn watermark_has_content(spec: &WatermarkSpec) -> bool {
    !spec.text.trim().is_empty() || spec.image_path.is_some()
}
