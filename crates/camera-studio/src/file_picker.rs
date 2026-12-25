//! Built-in modal file and folder picker.
//!
//! The application deliberately avoids native dialogs (rfd / GTK) so the
//! binary has no extra runtime dependencies and looks the same everywhere.

use std::fs;
use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Id, Key, Layout, Margin, Modal, Pos2,
    Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
};

use crate::theme::*;
use crate::widgets::{self, Icon, PillButton};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickerMode {
    Image,
    Folder,
}

impl PickerMode {
    pub fn title(self) -> &'static str {
        match self {
            PickerMode::Image => "选择水印图片",
            PickerMode::Folder => "选择输出文件夹",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            PickerMode::Image => "仅显示 PNG / JPEG 图片",
            PickerMode::Folder => "选择文件夹作为输出目录",
        }
    }

    fn confirm_label(self) -> &'static str {
        match self {
            PickerMode::Image => "选择图片",
            PickerMode::Folder => "选择此文件夹",
        }
    }
}

#[derive(Clone)]
struct Entry {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

pub enum PickerOutcome {
    /// Modal is still open.
    None,
    Cancel,
    Picked(PathBuf),
}

pub struct FilePicker {
    mode: PickerMode,
    current_dir: PathBuf,
    path_input: String,
    entries: Vec<Entry>,
    selected: Option<PathBuf>,
    list_error: Option<String>,
    path_error: Option<String>,
}

impl FilePicker {
    /// Opens the picker in `start_dir` (or the user's home directory when it
    /// is missing).
    pub fn open(mode: PickerMode, start_dir: Option<PathBuf>) -> Self {
        let start = start_dir
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(home_dir);
        let mut picker = Self {
            mode,
            current_dir: PathBuf::new(),
            path_input: String::new(),
            entries: Vec::new(),
            selected: None,
            list_error: None,
            path_error: None,
        };
        picker.navigate(start);
        if picker.current_dir.as_os_str().is_empty() {
            // Even the home directory failed; fall back to the filesystem root.
            picker.navigate(PathBuf::from("/"));
        }
        picker
    }

    pub fn mode(&self) -> PickerMode {
        self.mode
    }

    fn navigate(&mut self, dir: PathBuf) {
        let resolved = if dir.is_absolute() {
            dir.clone()
        } else {
            self.current_dir.join(&dir)
        };
        if !resolved.is_dir() {
            self.path_error = Some(format!("文件夹不存在：{}", dir.display()));
            return;
        }
        let canonical = resolved.canonicalize().unwrap_or(resolved);
        self.current_dir = canonical;
        self.path_input = self.current_dir.display().to_string();
        self.selected = None;
        self.path_error = None;
        self.reload();
    }

    fn reload(&mut self) {
        let mut entries = Vec::new();
        match fs::read_dir(&self.current_dir) {
            Ok(read) => {
                for item in read.flatten() {
                    let path = item.path();
                    let name = item.file_name().to_string_lossy().into_owned();
                    let file_type = item.file_type().ok();
                    let is_dir = file_type
                        .map(|t| t.is_dir() || (t.is_symlink() && path.is_dir()))
                        .unwrap_or(false);
                    let is_file = file_type
                        .map(|t| t.is_file() || (t.is_symlink() && path.is_file()))
                        .unwrap_or(false);
                    if is_dir {
                        entries.push(Entry {
                            name,
                            path,
                            is_dir: true,
                        });
                    } else if is_file && self.mode == PickerMode::Image && is_image_path(&path) {
                        entries.push(Entry {
                            name,
                            path,
                            is_dir: false,
                        });
                    }
                }
                entries.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                self.entries = entries;
                self.list_error = None;
            }
            Err(err) => {
                self.entries.clear();
                self.list_error = Some(format!("无法读取文件夹：{err}"));
            }
        }
    }

    /// Draws the modal and reports whether the user confirmed or cancelled.
    pub fn show(&mut self, ctx: &egui::Context) -> PickerOutcome {
        let mut picked: Option<PathBuf> = None;
        let mut cancelled = false;
        let modal = Modal::new(Id::new("camera_studio_file_picker"))
            .backdrop_color(Color32::from_black_alpha(150))
            .frame(
                egui::Frame::NONE
                    .fill(PANEL)
                    .stroke(Stroke::new(1.0_f32, BORDER_STRONG))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(20)),
            )
            .show(ctx, |ui| {
                ui.set_width(660.0);
                // Title row.
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(self.mode.title())
                            .size(17.0)
                            .color(TEXT)
                            .strong(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(self.mode.subtitle()).size(12.0).color(MUTED));
                    });
                });
                ui.add_space(10.0);

                // Navigation row.
                let mut go_up = false;
                let mut go_home = false;
                let mut submit_path = false;
                ui.horizontal(|ui| {
                    let has_parent = self.current_dir.parent().is_some();
                    ui.add_enabled_ui(has_parent, |ui| {
                        if PillButton::new("上一级", 78.0, 32.0, CARD, TEXT)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .font_size(13.0)
                            .show(ui)
                            .clicked()
                        {
                            go_up = true;
                        }
                    });
                    if PillButton::new("主目录", 78.0, 32.0, CARD, TEXT)
                        .stroke(Stroke::new(1.0_f32, BORDER))
                        .font_size(13.0)
                        .show(ui)
                        .clicked()
                    {
                        go_home = true;
                    }
                    let field_w = (ui.available_width() - 4.0).max(120.0);
                    let resp = ui.add(
                        TextEdit::singleline(&mut self.path_input)
                            .desired_width(field_w)
                            .font(FontId::proportional(13.0)),
                    );
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit_path = true;
                    }
                });
                if go_up {
                    if let Some(parent) = self.current_dir.parent() {
                        let parent = parent.to_path_buf();
                        self.navigate(parent);
                    }
                }
                if go_home {
                    self.navigate(home_dir());
                }
                if submit_path {
                    let typed = self.path_input.trim().to_string();
                    if typed.is_empty() {
                        self.path_error = Some("请输入文件夹路径".into());
                    } else {
                        self.navigate(PathBuf::from(typed));
                    }
                }
                if let Some(err) = &self.path_error {
                    ui.add_space(2.0);
                    ui.label(RichText::new(err).size(12.0).color(RED));
                }
                ui.add_space(8.0);

                // Directory listing.
                egui::Frame::NONE
                    .fill(BG)
                    .stroke(Stroke::new(1.0_f32, BORDER))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_min_height(304.0);
                        ui.set_max_height(304.0);
                        let mut nav_to: Option<PathBuf> = None;
                        let mut select: Option<PathBuf> = None;
                        let mut confirm_now: Option<PathBuf> = None;
                        ScrollArea::vertical()
                            .id_salt("picker_list")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if let Some(err) = &self.list_error {
                                    ui.add_space(10.0);
                                    ui.label(RichText::new(err).size(13.0).color(RED));
                                } else if self.entries.is_empty() {
                                    ui.add_space(120.0);
                                    ui.vertical_centered(|ui| {
                                        ui.label(
                                            RichText::new("此文件夹为空").size(13.0).color(MUTED),
                                        );
                                    });
                                } else {
                                    for entry in &self.entries {
                                        let selected = self
                                            .selected
                                            .as_deref()
                                            .is_some_and(|p| p == entry.path.as_path());
                                        let (rect, resp) = picker_row(ui, entry, selected);
                                        if resp.double_clicked() {
                                            if entry.is_dir {
                                                nav_to = Some(entry.path.clone());
                                            } else {
                                                select = Some(entry.path.clone());
                                                confirm_now = Some(entry.path.clone());
                                            }
                                        } else if resp.clicked() {
                                            select = Some(entry.path.clone());
                                        }
                                        let _ = rect;
                                    }
                                }
                            });
                        if let Some(path) = select {
                            self.selected = Some(path);
                        }
                        if let Some(dir) = nav_to {
                            self.navigate(dir);
                        }
                        if let Some(path) = confirm_now {
                            picked = Some(path);
                        }
                    });
                ui.add_space(10.0);

                // Footer.
                ui.horizontal(|ui| {
                    let hint = match (&self.selected, self.mode) {
                        (Some(path), _) => format!("已选择：{}", path.display()),
                        (None, PickerMode::Folder) => {
                            format!("将选择当前文件夹：{}", self.current_dir.display())
                        }
                        (None, PickerMode::Image) => "请选择一张图片".to_string(),
                    };
                    let hint_max_w = (ui.available_width() - 220.0).max(120.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(hint_max_w, 34.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.label(
                                RichText::new(widgets::ellipsize_middle(&hint, 36))
                                    .size(12.0)
                                    .color(MUTED),
                            )
                            .on_hover_text(&hint);
                        },
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_confirm = match self.mode {
                            PickerMode::Image => {
                                self.selected.as_ref().is_some_and(|p| p.is_file())
                            }
                            PickerMode::Folder => true,
                        };
                        ui.add_enabled_ui(can_confirm, |ui| {
                            let confirm_resp = PillButton::new(
                                self.mode.confirm_label(),
                                126.0,
                                34.0,
                                AMBER,
                                DARK_TEXT,
                            )
                            .show(ui);
                            if confirm_resp.clicked() {
                                let target = match self.mode {
                                    PickerMode::Image => self.selected.clone(),
                                    PickerMode::Folder => self
                                        .selected
                                        .clone()
                                        .filter(|p| p.is_dir())
                                        .or_else(|| Some(self.current_dir.clone())),
                                };
                                if let Some(path) = target {
                                    picked = Some(path);
                                }
                            }
                        });
                        if PillButton::new("取消", 76.0, 34.0, CARD, TEXT)
                            .stroke(Stroke::new(1.0_f32, BORDER))
                            .show(ui)
                            .clicked()
                        {
                            cancelled = true;
                        }
                    });
                });
            });

        if let Some(path) = picked {
            return PickerOutcome::Picked(path);
        }
        if cancelled || modal.should_close() {
            return PickerOutcome::Cancel;
        }
        PickerOutcome::None
    }
}

fn picker_row(ui: &mut Ui, entry: &Entry, selected: bool) -> (Rect, egui::Response) {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    let painter = ui.painter();
    if selected {
        painter.rect_filled(
            rect,
            CornerRadius::same(6),
            Color32::from_rgb(0x2A, 0x24, 0x16),
        );
        painter.rect_stroke(
            rect,
            CornerRadius::same(6),
            Stroke::new(1.0_f32, AMBER),
            StrokeKind::Inside,
        );
    } else if resp.hovered() {
        painter.rect_filled(
            rect,
            CornerRadius::same(6),
            Color32::from_rgb(0x16, 0x1C, 0x22),
        );
    }
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 18.0, rect.center().y),
        Vec2::splat(16.0),
    );
    widgets::paint_icon(
        painter,
        if entry.is_dir {
            Icon::Folder
        } else {
            Icon::Image
        },
        icon_rect,
        if entry.is_dir { AMBER } else { MUTED },
    );
    // Keep long names inside the row.
    let max_chars = (((rect.width() - 110.0) / 8.0).floor() as usize).max(12);
    let shown = widgets::ellipsize_middle(&entry.name, max_chars);
    let name_color = if entry.is_dir {
        TEXT
    } else {
        Color32::from_rgb(0xCF, 0xD8, 0xE1)
    };
    let galley = painter.layout_no_wrap(shown, FontId::proportional(13.5), name_color);
    painter.galley(
        Pos2::new(rect.left() + 34.0, rect.center().y - galley.size().y / 2.0),
        galley,
        name_color,
    );
    if entry.is_dir {
        let tag = painter.layout_no_wrap("文件夹".to_owned(), FontId::proportional(11.0), FAINT);
        painter.galley(
            Pos2::new(
                rect.right() - tag.size().x - 10.0,
                rect.center().y - tag.size().y / 2.0,
            ),
            tag,
            FAINT,
        );
    }
    (rect, resp)
}

fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg"))
        .unwrap_or(false)
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("/"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Event, PointerButton, RawInput};

    fn run_frame(
        ctx: &egui::Context,
        picker: &mut FilePicker,
        time: f64,
        events: Vec<Event>,
    ) -> (PickerOutcome, egui::FullOutput) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0))),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut outcome = PickerOutcome::None;
        let output = ctx.run(input, |ctx| {
            outcome = picker.show(ctx);
        });
        (outcome, output)
    }

    fn pointer_click(pos: Pos2) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn find_text_rect(output: &egui::FullOutput, needle: &str) -> Option<Rect> {
        for clipped in &output.shapes {
            if let egui::epaint::Shape::Text(text) = &clipped.shape {
                if text.galley.text() == needle {
                    return Some(Rect::from_min_size(text.pos, text.galley.size()));
                }
            }
        }
        None
    }

    fn create_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "camera_studio_picker_test_{name}_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn folder_picker_confirm_returns_current_dir() {
        let dir = create_temp_dir("folder_confirm");
        let canonical = dir.canonicalize().unwrap();
        let ctx = egui::Context::default();
        let mut picker = FilePicker::open(PickerMode::Folder, Some(dir.clone()));

        // Lay out once so Modal computes its centered bounds and button rects.
        let (_, _) = run_frame(&ctx, &mut picker, 0.0, Vec::new());
        let (_, output) = run_frame(&ctx, &mut picker, 0.1, Vec::new());
        let confirm_pos = find_text_rect(&output, "选择此文件夹")
            .expect("confirm button label")
            .center();

        let (outcome, _) = run_frame(&ctx, &mut picker, 1.0, pointer_click(confirm_pos));
        let _ = fs::remove_dir_all(&dir);
        match outcome {
            PickerOutcome::Picked(picked) => assert_eq!(picked, canonical),
            PickerOutcome::Cancel => panic!("expected Picked, got Cancel"),
            PickerOutcome::None => panic!("expected Picked, got None"),
        }
    }

    #[test]
    fn image_picker_requires_selection_then_confirms() {
        let dir = create_temp_dir("image_confirm");
        let img = dir.join("logo.png");
        fs::write(&img, b"fake").unwrap();
        let canonical_img = img.canonicalize().unwrap();

        let ctx = egui::Context::default();
        let mut picker = FilePicker::open(PickerMode::Image, Some(dir.clone()));

        // Initial frames settle layout.
        let (_, _) = run_frame(&ctx, &mut picker, 0.0, Vec::new());
        let (_, output) = run_frame(&ctx, &mut picker, 0.1, Vec::new());
        let confirm_pos = find_text_rect(&output, "选择图片")
            .expect("confirm button label")
            .center();

        // Clicking confirm without a selection must do nothing.
        let (outcome, _) = run_frame(&ctx, &mut picker, 1.0, pointer_click(confirm_pos));
        assert!(matches!(outcome, PickerOutcome::None));

        // Click the image row to select it.
        let (_, output) = run_frame(&ctx, &mut picker, 2.0, Vec::new());
        let row_pos = find_text_rect(&output, "logo.png")
            .expect("image row label")
            .center();
        let (outcome, _) = run_frame(&ctx, &mut picker, 3.0, pointer_click(row_pos));
        assert!(
            matches!(outcome, PickerOutcome::None),
            "expected None after selecting row, got {}",
            match outcome {
                PickerOutcome::None => "None".to_string(),
                PickerOutcome::Cancel => "Cancel".to_string(),
                PickerOutcome::Picked(p) => format!("Picked({})", p.display()),
            }
        );
        assert_eq!(picker.selected.as_deref(), Some(canonical_img.as_path()));

        // Now confirm succeeds.
        let (_, output) = run_frame(&ctx, &mut picker, 4.0, Vec::new());
        let confirm_pos = find_text_rect(&output, "选择图片")
            .expect("confirm button label")
            .center();
        let (outcome, _) = run_frame(&ctx, &mut picker, 5.0, pointer_click(confirm_pos));
        let _ = fs::remove_dir_all(&dir);
        match outcome {
            PickerOutcome::Picked(picked) => assert_eq!(picked, canonical_img),
            PickerOutcome::Cancel => panic!("expected Picked, got Cancel"),
            PickerOutcome::None => panic!("expected Picked, got None"),
        }
    }

    #[test]
    fn picker_cancel_button_returns_cancel() {
        let dir = create_temp_dir("cancel");
        let ctx = egui::Context::default();
        let mut picker = FilePicker::open(PickerMode::Folder, Some(dir.clone()));

        let (_, _) = run_frame(&ctx, &mut picker, 0.0, Vec::new());
        let (_, output) = run_frame(&ctx, &mut picker, 0.1, Vec::new());
        let cancel_pos = find_text_rect(&output, "取消")
            .expect("cancel button label")
            .center();

        let (outcome, _) = run_frame(&ctx, &mut picker, 1.0, pointer_click(cancel_pos));
        let _ = fs::remove_dir_all(&dir);
        assert!(matches!(outcome, PickerOutcome::Cancel));
    }
}
