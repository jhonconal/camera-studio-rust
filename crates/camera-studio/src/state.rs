//! UI-only state: editable drafts, slider ownership, logo preview cache and
//! local notices (validation errors raised by the UI itself, as opposed to
//! worker events which the controller turns into toasts).

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use camera_app::ToastKind;
use camera_core::{Settings, WatermarkSpec};
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};

/// A slider value being edited locally. `owned` means the UI is waiting for
/// the device to echo `value` back; until then the draft is not overwritten
/// by an older device value (unless the echo never arrives, in which case the
/// draft falls back to the device value after a short timeout).
pub struct SliderDraft {
    pub value: i64,
    pub last_sent: Option<Instant>,
    pub last_sent_value: Option<i64>,
    pub dragging: bool,
    pub owned: bool,
}

#[derive(Default)]
pub struct LogoPreview {
    pub path: Option<PathBuf>,
    pub modified: Option<SystemTime>,
    pub texture: Option<TextureHandle>,
    pub error: Option<String>,
}

/// A transient message raised by the UI layer itself (not the controller).
pub struct UiNotice {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
    pub created_at: Instant,
    pub expires_at: Instant,
}

pub struct UiState {
    pub wm_text: String,
    pub wm_text_focused: bool,
    pub wm_logo: String,
    pub wm_logo_focused: bool,
    pub out_dir: String,
    pub out_dir_focused: bool,
    pub out_template: String,
    pub out_template_focused: bool,
    pub slider_drafts: HashMap<String, SliderDraft>,
    pub logo_preview: LogoPreview,
    pub notices: Vec<UiNotice>,
    next_notice_id: u64,
}

impl UiState {
    pub fn new(settings: &Settings) -> Self {
        Self {
            wm_text: settings.watermark.text.clone(),
            wm_text_focused: false,
            wm_logo: settings
                .watermark
                .image_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            wm_logo_focused: false,
            out_dir: settings.output.output_dir.display().to_string(),
            out_dir_focused: false,
            out_template: settings.output.file_name_template.clone(),
            out_template_focused: false,
            slider_drafts: HashMap::new(),
            logo_preview: LogoPreview::default(),
            notices: Vec::new(),
            next_notice_id: 1_000_000,
        }
    }

    /// Copies committed settings into drafts that are not currently focused.
    pub fn sync_from(&mut self, settings: &Settings) {
        if !self.wm_text_focused {
            self.wm_text = settings.watermark.text.clone();
        }
        if !self.wm_logo_focused {
            self.wm_logo = settings
                .watermark
                .image_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
        }
        if !self.out_dir_focused {
            self.out_dir = settings.output.output_dir.display().to_string();
        }
        if !self.out_template_focused {
            self.out_template = settings.output.file_name_template.clone();
        }
    }

    pub fn notice(&mut self, kind: ToastKind, message: impl Into<String>) {
        let now = Instant::now();
        let duration = kind.default_duration();
        let message = message.into();
        tracing::debug!(?kind, %message, "界面提示");
        if self.notices.len() >= 4 {
            let overflow = self.notices.len() + 1 - 4;
            self.notices.drain(0..overflow);
        }
        self.next_notice_id = self.next_notice_id.wrapping_add(1);
        self.notices.push(UiNotice {
            id: self.next_notice_id,
            kind,
            message,
            created_at: now,
            expires_at: now + duration,
        });
    }

    pub fn prune_notices(&mut self) {
        let now = Instant::now();
        self.notices.retain(|notice| notice.expires_at > now);
    }

    pub fn dismiss_notice(&mut self, id: u64) {
        self.notices.retain(|notice| notice.id != id);
    }

    /// Loads (or reloads) the watermark logo thumbnail when the path or file
    /// modification time changes.
    pub fn sync_logo_preview(&mut self, ctx: &Context, spec: &WatermarkSpec) {
        let path = spec.image_path.clone();
        let modified = path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        if self.logo_preview.path == path && self.logo_preview.modified == modified {
            return;
        }
        self.logo_preview = LogoPreview {
            path: path.clone(),
            modified,
            texture: None,
            error: None,
        };
        let Some(path) = path else {
            return;
        };
        match camera_media::load_logo_image(&path) {
            Ok(image) => {
                let size = [image.width() as usize, image.height() as usize];
                let color = ColorImage::from_rgba_unmultiplied(size, image.as_raw());
                let texture =
                    ctx.load_texture("watermark_logo_preview", color, TextureOptions::LINEAR);
                self.logo_preview.texture = Some(texture);
            }
            Err(err) => {
                self.logo_preview.error = Some(err.to_string());
            }
        }
    }
}
