use serde::{Deserialize, Serialize};

use crate::{OutputSpec, WatermarkSpec};

/// Persistent user preferences. Camera controls are intentionally not stored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub version: u32,
    pub output: OutputSpec,
    pub watermark: WatermarkSpec,
    /// Last selected camera; restored as a convenience, never auto-opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_device_id: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: 1,
            output: OutputSpec::default(),
            watermark: WatermarkSpec::default(),
            last_device_id: None,
        }
    }
}

impl Settings {
    /// Clamps nested specs so anything loaded from disk is safe to use.
    pub fn normalized(&self) -> Self {
        let mut out = self.clone();
        out.output = out.output.normalized();
        out.watermark = out.watermark.normalized();
        out.version = 1;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_roundtrip_and_defaults() {
        let settings = Settings::default();
        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(settings, back);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let settings: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(settings, Settings::default());
        let partial: Settings =
            serde_json::from_str(r#"{"output":{"fileNameTemplate":"take"}}"#).unwrap();
        assert_eq!(partial.output.file_name_template, "take");
        assert_eq!(partial.output.jpeg_quality, 92);
    }
}
