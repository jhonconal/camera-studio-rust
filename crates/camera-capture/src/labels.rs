//! Friendly labels and ordering for driver controls.
//!
//! The mapping is intentionally pure data + functions so it can be unit
//! tested on every platform without touching a camera.

use camera_core::{ControlGroup, ControlOption};

// V4L2 control IDs (see linux/videodev2.h / v4l2-controls.h).
pub const V4L2_CID_BRIGHTNESS: u32 = 0x0098_0900;
pub const V4L2_CID_CONTRAST: u32 = 0x0098_0901;
pub const V4L2_CID_SATURATION: u32 = 0x0098_0902;
pub const V4L2_CID_HUE: u32 = 0x0098_0903;
pub const V4L2_CID_AUTO_WHITE_BALANCE: u32 = 0x0098_090c;
pub const V4L2_CID_GAMMA: u32 = 0x0098_0910;
pub const V4L2_CID_GAIN: u32 = 0x0098_0913;
pub const V4L2_CID_POWER_LINE_FREQUENCY: u32 = 0x0098_0918;
pub const V4L2_CID_WHITE_BALANCE_TEMPERATURE: u32 = 0x0098_091a;
pub const V4L2_CID_SHARPNESS: u32 = 0x0098_091b;
pub const V4L2_CID_BACKLIGHT_COMPENSATION: u32 = 0x0098_091c;
pub const V4L2_CID_EXPOSURE_AUTO: u32 = 0x009a_0901;
pub const V4L2_CID_EXPOSURE_ABSOLUTE: u32 = 0x009a_0902;
pub const V4L2_CID_EXPOSURE_AUTO_PRIORITY: u32 = 0x009a_0903;
pub const V4L2_CID_FOCUS_ABSOLUTE: u32 = 0x009a_090a;
pub const V4L2_CID_FOCUS_AUTO: u32 = 0x009a_090c;

/// Chinese label, group, and sort priority for a V4L2 control ID.
/// Priority is `(group_order, local_order, raw_id)`.
pub fn v4l2_meta(id: u32, driver_name: &str) -> (String, ControlGroup, (u8, u8, u32)) {
    let (group, label, local): (ControlGroup, &str, u8) = match id {
        V4L2_CID_EXPOSURE_AUTO => (ControlGroup::Exposure, "自动曝光", 0),
        V4L2_CID_EXPOSURE_ABSOLUTE => (ControlGroup::Exposure, "曝光时间", 1),
        V4L2_CID_EXPOSURE_AUTO_PRIORITY => (ControlGroup::Exposure, "动态帧率", 2),
        V4L2_CID_FOCUS_AUTO => (ControlGroup::Exposure, "自动对焦", 3),
        V4L2_CID_FOCUS_ABSOLUTE => (ControlGroup::Exposure, "对焦", 4),
        V4L2_CID_AUTO_WHITE_BALANCE => (ControlGroup::WhiteBalance, "自动白平衡", 0),
        V4L2_CID_WHITE_BALANCE_TEMPERATURE => (ControlGroup::WhiteBalance, "色温", 1),
        V4L2_CID_BRIGHTNESS => (ControlGroup::Image, "亮度", 0),
        V4L2_CID_CONTRAST => (ControlGroup::Image, "对比度", 1),
        V4L2_CID_SATURATION => (ControlGroup::Image, "饱和度", 2),
        V4L2_CID_HUE => (ControlGroup::Image, "色调", 3),
        V4L2_CID_GAMMA => (ControlGroup::Image, "伽马", 4),
        V4L2_CID_GAIN => (ControlGroup::Image, "增益", 5),
        V4L2_CID_POWER_LINE_FREQUENCY => (ControlGroup::Image, "防闪烁频率", 6),
        V4L2_CID_SHARPNESS => (ControlGroup::Image, "锐度", 7),
        V4L2_CID_BACKLIGHT_COMPENSATION => (ControlGroup::Image, "背光补偿", 8),
        _ => (ControlGroup::Other, driver_name, 50),
    };
    (label.to_string(), group, (group.order(), local, id))
}

/// Unit suffix shown next to a control's value.
pub fn v4l2_unit(id: u32) -> &'static str {
    match id {
        V4L2_CID_WHITE_BALANCE_TEMPERATURE => "K",
        V4L2_CID_EXPOSURE_ABSOLUTE => "×100µs",
        _ => "",
    }
}

/// Friendly labels for well-known menu values, falling back to the driver's
/// own menu item name.
pub fn v4l2_option_label(id: u32, value: i64, driver_label: &str) -> String {
    let translated = match (id, value) {
        (V4L2_CID_POWER_LINE_FREQUENCY, 0) => Some("禁用"),
        (V4L2_CID_POWER_LINE_FREQUENCY, 1) => Some("50 Hz"),
        (V4L2_CID_POWER_LINE_FREQUENCY, 2) => Some("60 Hz"),
        (V4L2_CID_POWER_LINE_FREQUENCY, 3) => Some("自动"),
        (V4L2_CID_EXPOSURE_AUTO, 1) => Some("手动"),
        (V4L2_CID_EXPOSURE_AUTO, 2) => Some("自动"),
        (V4L2_CID_EXPOSURE_AUTO, 3) => Some("自动（光圈优先）"),
        _ => None,
    };
    translated
        .map(str::to_string)
        .unwrap_or_else(|| driver_label.trim().to_string())
}

/// Converts raw menu items to options, keeping order by value.
pub fn menu_options(id: u32, items: &[(i64, String)]) -> Vec<ControlOption> {
    let mut options: Vec<ControlOption> = items
        .iter()
        .map(|(value, label)| ControlOption {
            value: *value,
            label: v4l2_option_label(id, *value, label),
        })
        .collect();
    options.sort_by_key(|o| o.value);
    options
}

/// Mapping for nokhwa's portable `KnownCameraControl` (used on macOS/Windows
/// and as the Linux fallback when the V4L2 control handle cannot be opened).
pub fn known_meta(debug_name: &str) -> (String, ControlGroup, (u8, u8)) {
    let (group, label, local): (ControlGroup, &str, u8) = match debug_name {
        "Exposure" => (ControlGroup::Exposure, "曝光", 0),
        "Focus" => (ControlGroup::Exposure, "对焦", 1),
        "WhiteBalance" => (ControlGroup::WhiteBalance, "白平衡", 0),
        "Brightness" => (ControlGroup::Image, "亮度", 0),
        "Contrast" => (ControlGroup::Image, "对比度", 1),
        "Saturation" => (ControlGroup::Image, "饱和度", 2),
        "Hue" => (ControlGroup::Image, "色调", 3),
        "Gamma" => (ControlGroup::Image, "伽马", 4),
        "Gain" => (ControlGroup::Image, "增益", 5),
        "Sharpness" => (ControlGroup::Image, "锐度", 6),
        "BacklightComp" => (ControlGroup::Image, "背光补偿", 7),
        "Zoom" => (ControlGroup::Image, "变焦", 8),
        "Pan" => (ControlGroup::Image, "平移", 9),
        "Tilt" => (ControlGroup::Image, "俯仰", 10),
        "Iris" => (ControlGroup::Exposure, "光圈", 12),
        _ => (ControlGroup::Other, debug_name, 50),
    };
    (label.to_string(), group, (group.order(), local))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_controls_have_expected_labels() {
        let (label, group, order) = v4l2_meta(V4L2_CID_BRIGHTNESS, "Brightness");
        assert_eq!(label, "亮度");
        assert_eq!(group, ControlGroup::Image);
        assert!(order.0 < v4l2_meta(0xdead_beef, "Vendor").2 .0);
        let (label, _, _) = v4l2_meta(V4L2_CID_EXPOSURE_ABSOLUTE, "Exposure, Absolute");
        assert_eq!(label, "曝光时间");
    }

    #[test]
    fn unknown_controls_use_driver_name() {
        let (label, group, _) = v4l2_meta(0x0800_0001, "Vendor Magic");
        assert_eq!(label, "Vendor Magic");
        assert_eq!(group, ControlGroup::Other);
    }

    #[test]
    fn menu_labels_are_localized_with_fallback() {
        let items = vec![
            (0, "Disabled".to_string()),
            (1, "50 Hz".to_string()),
            (2, "60 Hz".to_string()),
        ];
        let options = menu_options(V4L2_CID_POWER_LINE_FREQUENCY, &items);
        assert_eq!(options[0].label, "禁用");
        assert_eq!(options[1].label, "50 Hz");
        assert_eq!(options[1].value, 1);

        let exposure = vec![
            (1, "Manual Mode".into()),
            (3, "Aperture Priority Mode".into()),
        ];
        let options = menu_options(V4L2_CID_EXPOSURE_AUTO, &exposure);
        assert_eq!(options[0].label, "手动");
        assert_eq!(options[1].label, "自动（光圈优先）");

        assert_eq!(v4l2_option_label(0x1234, 7, " Mode 7 "), "Mode 7");
    }

    #[test]
    fn known_meta_matches_nokhwa_debug_names() {
        let (label, group, _) = known_meta("Brightness");
        assert_eq!(label, "亮度");
        assert_eq!(group, ControlGroup::Image);
        let (label, group, _) = known_meta("WhiteBalance");
        assert_eq!(label, "白平衡");
        assert_eq!(group, ControlGroup::WhiteBalance);
    }

    #[test]
    fn v4l2_units_have_no_leading_whitespace() {
        for id in [
            V4L2_CID_WHITE_BALANCE_TEMPERATURE,
            V4L2_CID_EXPOSURE_ABSOLUTE,
            V4L2_CID_BRIGHTNESS,
        ] {
            let unit = v4l2_unit(id);
            assert_eq!(
                unit,
                unit.trim_start(),
                "unit for {id:#x} had leading space"
            );
        }
        assert_eq!(v4l2_unit(V4L2_CID_WHITE_BALANCE_TEMPERATURE), "K");
        assert_eq!(v4l2_unit(V4L2_CID_EXPOSURE_ABSOLUTE), "×100µs");
    }
}
