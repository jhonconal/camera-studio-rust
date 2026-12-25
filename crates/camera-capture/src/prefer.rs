use camera_core::VideoFormat;

/// Picks a sensible default format from a capability list.
///
/// 1. Prefer the best pixel format family (MJPEG > YUYV > NV12 > ...).
/// 2. Inside that family pick the largest resolution not exceeding 1920×1080
///    (or the smallest one if every option is larger, e.g. a 4K-only camera).
/// 3. At that resolution pick the highest frame rate.
pub fn select_preferred_format(formats: &[VideoFormat]) -> Option<VideoFormat> {
    let best_rank = formats
        .iter()
        .map(|f| f.pixel_format.preference_rank())
        .min()?;
    let family: Vec<&VideoFormat> = formats
        .iter()
        .filter(|f| f.pixel_format.preference_rank() == best_rank)
        .collect();

    let full_hd = 1920u64 * 1080u64;
    let mut resolutions: Vec<(u32, u32)> = family.iter().map(|f| (f.width, f.height)).collect();
    resolutions.sort_unstable();
    resolutions.dedup();

    let target = resolutions
        .iter()
        .copied()
        .filter(|(w, h)| u64::from(*w) * u64::from(*h) <= full_hd)
        .max_by_key(|(w, h)| (u64::from(*w) * u64::from(*h), *w, *h))
        .or_else(|| {
            resolutions
                .iter()
                .copied()
                .min_by_key(|(w, h)| (u64::from(*w) * u64::from(*h), *w, *h))
        })?;

    family
        .into_iter()
        .filter(|f| (f.width, f.height) == target)
        .max_by_key(|f| f.fps)
        .cloned()
}

/// Sorts capabilities in the order presented to users: best format family
/// first, then resolution from high to low, then frame rate from high to low.
pub fn sort_formats(formats: &mut Vec<VideoFormat>) {
    formats.sort_by(|a, b| {
        a.pixel_format
            .preference_rank()
            .cmp(&b.pixel_format.preference_rank())
            .then_with(|| b.pixels().cmp(&a.pixels()))
            .then_with(|| b.width.cmp(&a.width))
            .then_with(|| b.height.cmp(&a.height))
            .then_with(|| b.fps.cmp(&a.fps))
            .then_with(|| a.pixel_format.label().cmp(b.pixel_format.label()))
    });
    formats.dedup();
}

#[cfg(test)]
mod tests {
    use super::*;
    use camera_core::PixelFormat;

    fn fmt(p: PixelFormat, w: u32, h: u32, fps: u32) -> VideoFormat {
        VideoFormat::new(p, w, h, fps)
    }

    #[test]
    fn prefers_1080p_mjpeg_at_highest_fps() {
        let formats = vec![
            fmt(PixelFormat::Yuyv, 640, 480, 30),
            fmt(PixelFormat::Mjpeg, 3840, 2160, 30),
            fmt(PixelFormat::Mjpeg, 1920, 1080, 30),
            fmt(PixelFormat::Mjpeg, 1280, 720, 60),
            fmt(PixelFormat::Mjpeg, 1280, 720, 30),
        ];
        let chosen = select_preferred_format(&formats).unwrap();
        assert_eq!(chosen, fmt(PixelFormat::Mjpeg, 1920, 1080, 30));
    }

    #[test]
    fn falls_back_to_yuyv_when_no_mjpeg() {
        let formats = vec![
            fmt(PixelFormat::Yuyv, 640, 480, 30),
            fmt(PixelFormat::Yuyv, 1280, 720, 10),
        ];
        assert_eq!(
            select_preferred_format(&formats).unwrap(),
            fmt(PixelFormat::Yuyv, 1280, 720, 10)
        );
    }

    #[test]
    fn picks_smallest_resolution_when_all_are_above_1080p() {
        let formats = vec![
            fmt(PixelFormat::Mjpeg, 3840, 2160, 30),
            fmt(PixelFormat::Mjpeg, 2560, 1440, 30),
        ];
        assert_eq!(
            select_preferred_format(&formats).unwrap(),
            fmt(PixelFormat::Mjpeg, 2560, 1440, 30)
        );
    }

    #[test]
    fn sorting_is_deterministic() {
        let mut formats = vec![
            fmt(PixelFormat::Yuyv, 640, 480, 30),
            fmt(PixelFormat::Mjpeg, 640, 480, 30),
            fmt(PixelFormat::Mjpeg, 1920, 1080, 30),
        ];
        sort_formats(&mut formats);
        assert_eq!(formats[0].pixel_format, PixelFormat::Mjpeg);
        assert_eq!(formats[0].width, 1920);
        assert_eq!(formats[2].pixel_format, PixelFormat::Yuyv);
    }
}
