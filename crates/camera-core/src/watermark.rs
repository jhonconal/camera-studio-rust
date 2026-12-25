use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

/// Position of the watermark block on the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Anchor {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    #[default]
    BottomRight,
}

impl Anchor {
    pub const ALL: [Anchor; 9] = [
        Anchor::TopLeft,
        Anchor::TopCenter,
        Anchor::TopRight,
        Anchor::MiddleLeft,
        Anchor::Center,
        Anchor::MiddleRight,
        Anchor::BottomLeft,
        Anchor::BottomCenter,
        Anchor::BottomRight,
    ];

    /// Row-major index in the 3×3 anchor picker (0..=8).
    pub fn index(self) -> usize {
        Self::ALL.iter().position(|a| *a == self).unwrap_or(8)
    }

    pub fn from_index(index: usize) -> Self {
        Self::ALL.get(index).copied().unwrap_or(Anchor::BottomRight)
    }

    pub fn label(self) -> &'static str {
        match self {
            Anchor::TopLeft => "左上",
            Anchor::TopCenter => "顶部居中",
            Anchor::TopRight => "右上",
            Anchor::MiddleLeft => "左侧居中",
            Anchor::Center => "正中",
            Anchor::MiddleRight => "右侧居中",
            Anchor::BottomLeft => "左下",
            Anchor::BottomCenter => "底部居中",
            Anchor::BottomRight => "右下",
        }
    }

    /// Horizontal alignment: 0 = left, 1 = center, 2 = right.
    pub fn column(self) -> usize {
        match self {
            Anchor::TopLeft | Anchor::MiddleLeft | Anchor::BottomLeft => 0,
            Anchor::TopCenter | Anchor::Center | Anchor::BottomCenter => 1,
            Anchor::TopRight | Anchor::MiddleRight | Anchor::BottomRight => 2,
        }
    }

    /// Vertical alignment: 0 = top, 1 = middle, 2 = bottom.
    pub fn row(self) -> usize {
        match self {
            Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => 0,
            Anchor::MiddleLeft | Anchor::Center | Anchor::MiddleRight => 1,
            Anchor::BottomLeft | Anchor::BottomCenter | Anchor::BottomRight => 2,
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        let normalized = value.trim().to_ascii_lowercase().replace('_', "-");
        Self::ALL.iter().copied().find(|anchor| {
            let name = match anchor {
                Anchor::TopLeft => "top-left",
                Anchor::TopCenter => "top-center",
                Anchor::TopRight => "top-right",
                Anchor::MiddleLeft => "middle-left",
                Anchor::Center => "center",
                Anchor::MiddleRight => "middle-right",
                Anchor::BottomLeft => "bottom-left",
                Anchor::BottomCenter => "bottom-center",
                Anchor::BottomRight => "bottom-right",
            };
            name == normalized
        })
    }
}

/// How the watermark should be rendered. Persisted as part of `Settings`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WatermarkSpec {
    pub enabled: bool,
    pub text: String,
    pub image_path: Option<std::path::PathBuf>,
    pub anchor: Anchor,
    /// Margin as a percentage of frame width.
    pub margin_pct: f32,
    /// Font size as a percentage of frame width.
    pub size_pct: f32,
    /// Logo width as a percentage of frame width.
    pub image_width_pct: f32,
    pub opacity: f32,
    pub plate: bool,
}

impl Default for WatermarkSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            text: "{camera}  {datetime}".to_string(),
            image_path: None,
            anchor: Anchor::BottomRight,
            margin_pct: 2.0,
            size_pct: 2.6,
            image_width_pct: 12.0,
            opacity: 0.85,
            plate: true,
        }
    }
}

impl WatermarkSpec {
    /// Keeps every parameter inside its documented range. Non-finite values
    /// fall back to defaults. Used at the API boundary so the compositor never
    /// has to defend against nonsensical input.
    pub fn normalized(&self) -> Self {
        let defaults = WatermarkSpec::default();
        let mut out = self.clone();
        out.margin_pct = clamp_f32(out.margin_pct, 0.0, 10.0, defaults.margin_pct);
        out.size_pct = clamp_f32(out.size_pct, 1.0, 8.0, defaults.size_pct);
        out.image_width_pct = clamp_f32(out.image_width_pct, 3.0, 40.0, defaults.image_width_pct);
        out.opacity = clamp_f32(out.opacity, 0.1, 1.0, defaults.opacity);
        if out.text.trim().is_empty() && out.image_path.is_none() {
            out.enabled = false;
        }
        if let Some(path) = &out.image_path {
            if path.as_os_str().is_empty() {
                out.image_path = None;
            }
        }
        out
    }
}

fn clamp_f32(value: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        fallback
    }
}

/// Expands watermark tokens. Unknown tokens are preserved verbatim.
pub fn expand_watermark_text(template: &str, camera_name: &str, now: &DateTime<Local>) -> String {
    template
        .replace("{camera}", camera_name)
        .replace("{date}", &now.format("%Y-%m-%d").to_string())
        .replace("{time}", &now.format("%H:%M:%S").to_string())
        .replace("{datetime}", &now.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// True when the rendered watermark can change over time.
pub fn text_is_dynamic(template: &str) -> bool {
    template.contains("{date}") || template.contains("{time}") || template.contains("{datetime}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn normalizes_out_of_range_values() {
        let spec = WatermarkSpec {
            margin_pct: 99.0,
            size_pct: f32::NAN,
            image_width_pct: -5.0,
            opacity: 0.0,
            ..Default::default()
        }
        .normalized();
        assert_eq!(spec.margin_pct, 10.0);
        assert_eq!(spec.size_pct, 2.6);
        assert_eq!(spec.image_width_pct, 3.0);
        assert_eq!(spec.opacity, 0.1);
    }

    #[test]
    fn empty_text_and_no_logo_disables_watermark() {
        let spec = WatermarkSpec {
            enabled: true,
            text: "   ".into(),
            ..Default::default()
        }
        .normalized();
        assert!(!spec.enabled);
    }

    #[test]
    fn expands_tokens_with_fixed_local_time() {
        let now = Local.with_ymd_and_hms(2026, 12, 25, 17, 30, 12).unwrap();
        let text = expand_watermark_text("{camera} | {date} {time} | {unknown}", "FJ Camera", &now);
        assert_eq!(text, "FJ Camera | 2026-12-25 17:30:12 | {unknown}");
        assert!(text_is_dynamic("{datetime}"));
        assert!(!text_is_dynamic("CAM-01"));
    }

    #[test]
    fn anchor_index_roundtrip() {
        for (i, anchor) in Anchor::ALL.iter().enumerate() {
            assert_eq!(anchor.index(), i);
            assert_eq!(Anchor::from_index(i), *anchor);
        }
        assert_eq!(Anchor::parse("top_right"), Some(Anchor::TopRight));
        assert_eq!(Anchor::parse("center"), Some(Anchor::Center));
    }
}
