//! Watermark rendering.
//!
//! One compositor is used for every output (preview, snapshots, recording), so
//! what the user sees is exactly what is written to disk. The rendered overlay
//! is cached: static text is rasterized once, dynamic time tokens refresh at
//! most once per second because the expanded text is part of the cache key.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use chrono::{DateTime, Local};
use image::imageops::FilterType;
use image::RgbaImage;

use camera_core::{expand_watermark_text, Frame, WatermarkSpec};

use crate::error::MediaError;

/// Embedded Noto Sans SC (SIL OFL 1.1) shared with the UI.
pub const FONT_DATA: &[u8] = include_bytes!("../../../assets/fonts/NotoSansSC-Regular.otf");
const PLATE_COLOR: [u8; 4] = [10, 12, 16, 148];
const TEXT_SHADOW_ALPHA_COLOR: [u8; 4] = [0, 0, 0, 160];

/// Expands `{camera}`, `{date}`, `{time}`, `{datetime}` for overlay text.
pub fn expand_overlay_text(template: &str, camera_name: &str, now: &DateTime<Local>) -> String {
    expand_watermark_text(template, camera_name, now)
}

/// Loads and decodes a watermark logo as RGBA8.
pub fn load_logo_image(path: &Path) -> Result<Arc<RgbaImage>, MediaError> {
    let decoded = image::open(path).map_err(|err| MediaError::Logo {
        path: path.to_path_buf(),
        message: err.to_string(),
    })?;
    let rgba = decoded.to_rgba8();
    if rgba.width() == 0 || rgba.height() == 0 {
        return Err(MediaError::Logo {
            path: path.to_path_buf(),
            message: "图片尺寸为 0".to_string(),
        });
    }
    Ok(Arc::new(rgba))
}

/// Validates user-supplied watermark settings (currently the logo image).
/// Pure text changes never fail: empty text simply renders no text layer.
pub fn validate_watermark_spec(spec: &WatermarkSpec) -> Result<(), MediaError> {
    let normalized = spec.normalized();
    if let Some(path) = &normalized.image_path {
        load_logo_image(path)?;
    }
    Ok(())
}

#[derive(Clone)]
struct LoadedLogo {
    path: PathBuf,
    modified: Option<SystemTime>,
    image: Arc<RgbaImage>,
}

impl LoadedLogo {
    fn load(path: &Path) -> Result<Self, MediaError> {
        let image = load_logo_image(path)?;
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        Ok(Self {
            path: path.to_path_buf(),
            modified,
            image,
        })
    }

    fn is_current(&self, path: &Path) -> bool {
        if self.path != path {
            return false;
        }
        let modified = fs::metadata(path).and_then(|m| m.modified()).ok();
        self.modified == modified
    }
}

#[derive(Debug, Clone, PartialEq)]
struct LayerKey {
    width: u32,
    height: u32,
    spec: WatermarkSpec,
    text: String,
    logo_rev: u64,
}

struct CachedLayer {
    key: LayerKey,
    layer: Option<OverlayLayer>,
}

/// A rendered RGBA overlay block positioned in frame coordinates.
#[derive(Debug, Clone)]
struct OverlayLayer {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// Composes watermark overlays onto RGBA frames.
pub struct OverlayCompositor {
    spec: WatermarkSpec,
    camera_name: String,
    font: FontVec,
    logo: Option<LoadedLogo>,
    logo_rev: u64,
    cache: Option<CachedLayer>,
}

impl OverlayCompositor {
    /// Creates a compositor. An unreadable logo coming from persisted settings
    /// is dropped (with a warning) instead of preventing startup; interactive
    /// changes through [`set_spec`](Self::set_spec) report errors instead.
    pub fn new(spec: WatermarkSpec, camera_name: impl Into<String>) -> Self {
        let mut spec = spec.normalized();
        let font = FontVec::try_from_vec(FONT_DATA.to_vec())
            .expect("embedded NotoSansSC-Regular.otf must be a valid font");
        let mut logo = None;
        if let Some(path) = spec.image_path.clone() {
            match LoadedLogo::load(&path) {
                Ok(loaded) => logo = Some(loaded),
                Err(err) => {
                    tracing::warn!(%err, "忽略无法读取的水印 Logo");
                    spec.image_path = None;
                }
            }
        }
        let logo_rev = u64::from(logo.is_some());
        Self {
            spec,
            camera_name: camera_name.into(),
            font,
            logo,
            logo_rev,
            cache: None,
        }
    }

    pub fn spec(&self) -> &WatermarkSpec {
        &self.spec
    }

    pub fn camera_name(&self) -> &str {
        &self.camera_name
    }

    pub fn set_camera_name(&mut self, name: impl Into<String>) {
        self.camera_name = name.into();
    }

    /// Applies a new watermark. On error (bad logo image) the previous valid
    /// configuration stays active.
    pub fn set_spec(&mut self, spec: WatermarkSpec) -> Result<(), MediaError> {
        let new_spec = spec.normalized();

        match &new_spec.image_path {
            Some(path) => {
                let unchanged = self
                    .logo
                    .as_ref()
                    .is_some_and(|loaded| loaded.is_current(path));
                if !unchanged {
                    let loaded = LoadedLogo::load(path)?;
                    self.logo = Some(loaded);
                    self.logo_rev = self.logo_rev.wrapping_add(1);
                }
            }
            None => {
                if self.logo.take().is_some() {
                    self.logo_rev = self.logo_rev.wrapping_add(1);
                }
            }
        }

        self.spec = new_spec;
        Ok(())
    }

    /// Returns the frame with the watermark applied.
    ///
    /// When the watermark is disabled (or has no visible content) the input
    /// `Arc` is returned untouched, so no pixel copy happens.
    pub fn process(
        &mut self,
        frame: &Arc<Frame>,
        now: &DateTime<Local>,
    ) -> Result<Arc<Frame>, MediaError> {
        if !self.spec.enabled {
            return Ok(Arc::clone(frame));
        }
        let text = expand_overlay_text(&self.spec.text, &self.camera_name, now);
        let key = LayerKey {
            width: frame.width,
            height: frame.height,
            spec: self.spec.clone(),
            text,
            logo_rev: self.logo_rev,
        };
        let cache_matches = self.cache.as_ref().is_some_and(|cached| cached.key == key);
        if !cache_matches {
            let layer = build_layer(
                &key.spec,
                &key.text,
                self.logo.as_ref().map(|logo| logo.image.as_ref()),
                frame.width,
                frame.height,
                &self.font,
            );
            self.cache = Some(CachedLayer { key, layer });
        }
        let Some(layer) = self.cache.as_ref().and_then(|cached| cached.layer.as_ref()) else {
            return Ok(Arc::clone(frame));
        };

        let mut pixels = frame.pixels.to_vec();
        blend_layer(
            &mut pixels,
            frame.width,
            frame.height,
            layer,
            self.spec.opacity,
        );
        let composed = Frame::new(
            frame.sequence,
            frame.captured_at,
            frame.width,
            frame.height,
            pixels,
        )
        .map_err(|err| MediaError::Image(err.to_string()))?;
        Ok(Arc::new(composed))
    }
}

/// Computes the overlay's top-left corner for an anchor. The margin is a
/// percentage of the frame width and applies to the nearest horizontal and
/// vertical edges; positions are clamped so the block never starts off-frame.
fn layer_position(
    frame_w: u32,
    frame_h: u32,
    layer_w: u32,
    layer_h: u32,
    spec: &WatermarkSpec,
) -> (i32, i32) {
    let fw = frame_w as f32;
    let fh = frame_h as f32;
    let lw = layer_w as f32;
    let lh = layer_h as f32;
    let margin = fw * spec.margin_pct.clamp(0.0, 10.0) / 100.0;

    let max_x = (fw - lw).max(0.0);
    let x = match spec.anchor.column() {
        0 => margin,
        1 => (fw - lw) / 2.0,
        _ => fw - margin - lw,
    }
    .clamp(0.0, max_x);

    let max_y = (fh - lh).max(0.0);
    let y = match spec.anchor.row() {
        0 => margin,
        1 => (fh - lh) / 2.0,
        _ => fh - margin - lh,
    }
    .clamp(0.0, max_y);

    (x.round() as i32, y.round() as i32)
}

fn measure_line<F: Font, S: ScaleFont<F>>(scaled: &S, line: &str) -> f32 {
    let mut width = 0.0f32;
    let mut previous = None;
    for ch in line.chars() {
        let glyph_id = scaled.glyph_id(ch);
        if let Some(prev) = previous {
            width += scaled.kern(prev, glyph_id);
        }
        width += scaled.h_advance(glyph_id);
        previous = Some(glyph_id);
    }
    width.max(0.0)
}

fn fill_plate(layer: &mut OverlayLayer, width: f32, height: f32, radius: f32) {
    let radius = radius.min(width / 2.0).min(height / 2.0);
    for y in 0..layer.height {
        for x in 0..layer.width {
            let px = x as f32 + 0.5;
            let py = y as f32 + 0.5;
            if inside_rounded_rect(px, py, width, height, radius) {
                blend_pixel(layer, x as i32, y as i32, PLATE_COLOR);
            }
        }
    }
}

fn inside_rounded_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> bool {
    if x < 0.0 || y < 0.0 || x > w || y > h {
        return false;
    }
    let cx = if x < r {
        r
    } else if x > w - r {
        w - r
    } else {
        return true;
    };
    let cy = if y < r {
        r
    } else if y > h - r {
        h - r
    } else {
        return true;
    };
    let dx = x - cx;
    let dy = y - cy;
    dx * dx + dy * dy <= r * r
}

fn blend_pixel(layer: &mut OverlayLayer, x: i32, y: i32, src: [u8; 4]) {
    if x < 0 || y < 0 || x >= layer.width as i32 || y >= layer.height as i32 {
        return;
    }
    let index = ((y as u32 * layer.width + x as u32) * 4) as usize;
    blend_over(&mut layer.pixels[index..index + 4], src);
}

/// Straight-alpha source-over blending inside the overlay layer.
fn blend_over(dst: &mut [u8], src: [u8; 4]) {
    let sa = src[3] as f32 / 255.0;
    if sa <= 0.0 {
        return;
    }
    let da = dst[3] as f32 / 255.0;
    let out_a = sa + da * (1.0 - sa);
    if out_a <= 0.0 {
        dst.copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    for channel in 0..3 {
        let value = (src[channel] as f32 * sa + dst[channel] as f32 * da * (1.0 - sa)) / out_a;
        dst[channel] = value.round().clamp(0.0, 255.0) as u8;
    }
    dst[3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
}

#[allow(clippy::too_many_arguments)]
fn draw_line<F: Font, S: ScaleFont<F>>(
    scaled: &S,
    line: &str,
    start_x: f32,
    baseline_y: f32,
    color: [u8; 3],
    base_alpha: f32,
    layer: &mut OverlayLayer,
) {
    let scale = scaled.scale();
    let font = scaled.font();
    let mut caret = start_x;
    let mut previous = None;
    for ch in line.chars() {
        let glyph_id = scaled.glyph_id(ch);
        if let Some(prev) = previous {
            caret += scaled.kern(prev, glyph_id);
        }
        let advance = scaled.h_advance(glyph_id);
        let glyph = glyph_id.with_scale_and_position(scale, ab_glyph::point(caret, baseline_y));
        if let Some(outlined) = font.outline_glyph(glyph) {
            let bounds = outlined.px_bounds();
            let origin_x = bounds.min.x.round() as i32;
            let origin_y = bounds.min.y.round() as i32;
            outlined.draw(|gx, gy, coverage| {
                let alpha = (coverage.clamp(0.0, 1.0) * base_alpha)
                    .round()
                    .clamp(0.0, 255.0) as u8;
                if alpha > 0 {
                    blend_pixel(
                        layer,
                        origin_x + gx as i32,
                        origin_y + gy as i32,
                        [color[0], color[1], color[2], alpha],
                    );
                }
            });
        }
        caret += advance;
        previous = Some(glyph_id);
    }
}

fn build_layer(
    spec: &WatermarkSpec,
    text: &str,
    logo: Option<&RgbaImage>,
    frame_w: u32,
    frame_h: u32,
    font: &FontVec,
) -> Option<OverlayLayer> {
    if frame_w == 0 || frame_h == 0 {
        return None;
    }
    let has_text = !text.trim().is_empty();
    let has_logo = logo.is_some();
    if !has_text && !has_logo {
        return None;
    }

    let fw = frame_w as f32;
    let fh = frame_h as f32;

    // 1. Scale the logo to the requested width, keeping aspect ratio.
    let scaled_logo: Option<RgbaImage> = logo.map(|source| {
        let target_w =
            ((fw * spec.image_width_pct / 100.0).round() as u32).clamp(1, frame_w.max(1));
        let aspect = source.height() as f32 / source.width() as f32;
        let target_h = ((target_w as f32 * aspect).round() as u32).clamp(1, frame_h.max(1) * 2);
        image::imageops::resize(source, target_w, target_h, FilterType::Triangle)
    });

    // 2. Measure text.
    let font_size = (fw * spec.size_pct / 100.0).max(10.0);
    let scale = PxScale::from(font_size);
    let scaled_font = font.as_scaled(scale);
    let ascent = scaled_font.ascent();
    let descent = scaled_font.descent();
    let line_height = font_size * 1.35;

    let lines: Vec<&str> = if has_text {
        text.split('\n').collect()
    } else {
        Vec::new()
    };
    let line_widths: Vec<f32> = lines
        .iter()
        .map(|line| measure_line(&scaled_font, line))
        .collect();
    let text_width = line_widths.iter().copied().fold(0.0f32, f32::max);
    let text_height = if has_text {
        line_height * lines.len() as f32
    } else {
        0.0
    };

    let logo_w = scaled_logo
        .as_ref()
        .map(|l| l.width() as f32)
        .unwrap_or(0.0);
    let logo_h = scaled_logo
        .as_ref()
        .map(|l| l.height() as f32)
        .unwrap_or(0.0);

    // 3. Lay out one block: logo above, text below.
    // Padding belongs to the text layer; a logo-only watermark sits flush so
    // that its width and the anchor margin are exactly what the user asked for.
    let pad = if has_text {
        (font_size * 0.28).max(6.0)
    } else {
        0.0
    };
    let gap = if has_text && has_logo {
        (font_size * 0.35).round().max(2.0)
    } else {
        0.0
    };
    let content_w = logo_w.max(text_width).ceil().max(1.0);
    let content_h = (logo_h + gap + text_height).ceil().max(1.0);
    let block_w = content_w + 2.0 * pad;
    let block_h = content_h + 2.0 * pad;

    // Guard against absurd dimensions from corrupted specs: cap at 4x frame.
    if block_w > fw * 4.0 || block_h > fh * 4.0 {
        return None;
    }

    let layer_w = block_w.ceil().max(1.0) as u32;
    let layer_h = block_h.ceil().max(1.0) as u32;
    let mut layer = OverlayLayer {
        x: 0,
        y: 0,
        width: layer_w,
        height: layer_h,
        pixels: vec![0u8; layer_w as usize * layer_h as usize * 4],
    };

    // 4. Plate underneath everything.
    if spec.plate {
        let radius = (pad * 0.75).clamp(4.0, 20.0);
        fill_plate(&mut layer, block_w, block_h, radius);
    }

    // 5. Logo centred horizontally.
    if let Some(logo_image) = &scaled_logo {
        let logo_x = (pad + (content_w - logo_w) / 2.0).round() as i32;
        let logo_y = pad.round() as i32;
        for (lx, ly, pixel) in logo_image.enumerate_pixels() {
            blend_pixel(&mut layer, logo_x + lx as i32, logo_y + ly as i32, pixel.0);
        }
    }

    // 6. Text (shadow pass first, then white glyphs).
    if has_text {
        let text_top = pad + logo_h + gap;
        let baseline_offset = (line_height - (ascent - descent)) / 2.0 + ascent;
        let shadow_offset = (font_size * 0.05).clamp(1.0, 4.0).round();

        for shadow_pass in [true, false] {
            for (index, line) in lines.iter().enumerate() {
                let line_left = pad + (content_w - line_widths[index]) / 2.0;
                let baseline = text_top + index as f32 * line_height + baseline_offset;
                let (x, y) = if shadow_pass {
                    (line_left + shadow_offset, baseline + shadow_offset)
                } else {
                    (line_left, baseline)
                };
                if shadow_pass {
                    draw_line(
                        &scaled_font,
                        line,
                        x,
                        y,
                        [
                            TEXT_SHADOW_ALPHA_COLOR[0],
                            TEXT_SHADOW_ALPHA_COLOR[1],
                            TEXT_SHADOW_ALPHA_COLOR[2],
                        ],
                        TEXT_SHADOW_ALPHA_COLOR[3] as f32,
                        &mut layer,
                    );
                } else {
                    draw_line(&scaled_font, line, x, y, [255, 255, 255], 255.0, &mut layer);
                }
            }
        }
    }

    let (x, y) = layer_position(frame_w, frame_h, layer_w, layer_h, spec);
    layer.x = x;
    layer.y = y;
    Some(layer)
}

/// Blends the finished overlay onto a copy of the frame's pixels, touching
/// only the overlay bounds.
fn blend_layer(pixels: &mut [u8], frame_w: u32, frame_h: u32, layer: &OverlayLayer, opacity: f32) {
    let opacity = if opacity.is_finite() {
        opacity.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if opacity <= 0.0 || layer.width == 0 || layer.height == 0 {
        return;
    }
    let x0 = layer.x.max(0);
    let y0 = layer.y.max(0);
    let x1 = (layer.x + layer.width as i32).min(frame_w as i32);
    let y1 = (layer.y + layer.height as i32).min(frame_h as i32);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let frame_stride = frame_w as usize * 4;

    for fy in y0..y1 {
        let ly = (fy - layer.y) as usize;
        for fx in x0..x1 {
            let lx = (fx - layer.x) as usize;
            let src_index = (ly * layer.width as usize + lx) * 4;
            let src = &layer.pixels[src_index..src_index + 4];
            if src[3] == 0 {
                continue;
            }
            let src_alpha = src[3] as f32 / 255.0 * opacity;
            if src_alpha <= 0.0 {
                continue;
            }
            let dst_index = fy as usize * frame_stride + fx as usize * 4;
            let dst = &mut pixels[dst_index..dst_index + 4];
            let dst_alpha = dst[3] as f32 / 255.0;
            let out_alpha = src_alpha + dst_alpha * (1.0 - src_alpha);
            if out_alpha <= 0.0 {
                dst.copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            for channel in 0..3 {
                let value = (src[channel] as f32 * src_alpha
                    + dst[channel] as f32 * dst_alpha * (1.0 - src_alpha))
                    / out_alpha;
                dst[channel] = value.round().clamp(0.0, 255.0) as u8;
            }
            dst[3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camera_core::Anchor;
    use chrono::TimeZone;

    fn now() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 25, 17, 30, 12).unwrap()
    }

    fn black_frame(w: u32, h: u32) -> Arc<Frame> {
        Arc::new(Frame::solid(1, SystemTime::now(), w, h, [0, 0, 0, 255]))
    }

    fn blue_frame(w: u32, h: u32) -> Arc<Frame> {
        Arc::new(Frame::solid(1, SystemTime::now(), w, h, [0, 0, 255, 255]))
    }

    fn diff_count(a: &Frame, b: &Frame) -> usize {
        a.pixels
            .chunks_exact(4)
            .zip(b.pixels.chunks_exact(4))
            .filter(|(x, y)| x != y)
            .count()
    }

    #[test]
    fn disabled_watermark_returns_same_allocation() {
        let frame = black_frame(64, 48);
        let mut compositor = OverlayCompositor::new(WatermarkSpec::default(), "FJ Camera");
        let out = compositor.process(&frame, &now()).unwrap();
        assert!(Arc::ptr_eq(&frame, &out));
    }

    #[test]
    fn empty_text_and_no_logo_renders_nothing() {
        let spec = WatermarkSpec {
            enabled: true,
            text: "   ".into(),
            ..Default::default()
        };
        let frame = black_frame(64, 48);
        let mut compositor = OverlayCompositor::new(spec, "FJ Camera");
        let out = compositor.process(&frame, &now()).unwrap();
        assert!(Arc::ptr_eq(&frame, &out));
    }

    #[test]
    fn anchor_positions_follow_the_three_by_three_grid() {
        for anchor in Anchor::ALL {
            let spec = WatermarkSpec {
                anchor,
                margin_pct: 2.0,
                ..Default::default()
            };
            let (x, y) = layer_position(1000, 800, 100, 50, &spec);
            let expected_x = match anchor.column() {
                0 => 20,
                1 => 450,
                _ => 880,
            };
            let expected_y = match anchor.row() {
                0 => 20,
                1 => 375,
                _ => 730,
            };
            assert_eq!((x, y), (expected_x, expected_y), "anchor {anchor:?}");
        }
    }

    #[test]
    fn oversized_overlay_is_clamped_inside_frame() {
        let spec = WatermarkSpec {
            anchor: Anchor::BottomRight,
            ..Default::default()
        };
        assert_eq!(layer_position(100, 80, 200, 100, &spec), (0, 0));
    }

    #[test]
    fn english_and_chinese_text_are_rasterized() {
        for text in ["CAM-01 2026-12-25", "摄像头工作站 · 测试水印"] {
            let spec = WatermarkSpec {
                enabled: true,
                text: text.into(),
                size_pct: 4.0,
                plate: false,
                opacity: 1.0,
                ..Default::default()
            };
            let frame = black_frame(640, 360);
            let mut compositor = OverlayCompositor::new(spec, "FJ Camera");
            let out = compositor.process(&frame, &now()).unwrap();
            let changed = diff_count(&frame, &out);
            assert!(changed > 300, "text {text:?} only changed {changed} pixels");
            // The overlay must stay in the bottom-right quadrant.
            let mut min_x = u32::MAX;
            let mut min_y = u32::MAX;
            for y in 0..frame.height {
                for x in 0..frame.width {
                    let i = ((y * frame.width + x) * 4) as usize;
                    if frame.pixels[i..i + 4] != out.pixels[i..i + 4] {
                        min_x = min_x.min(x);
                        min_y = min_y.min(y);
                    }
                }
            }
            assert!(min_x > frame.width / 2, "text {text:?} starts at x={min_x}");
            assert!(
                min_y > frame.height / 2,
                "text {text:?} starts at y={min_y}"
            );
        }
    }

    #[test]
    fn opacity_controls_blend_strength() {
        let frame = black_frame(400, 200);
        let make = |opacity: f32| {
            let spec = WatermarkSpec {
                enabled: true,
                text: "TEST".into(),
                anchor: Anchor::Center,
                size_pct: 12.0,
                plate: false,
                opacity,
                ..Default::default()
            };
            let mut compositor = OverlayCompositor::new(spec, "FJ Camera");
            compositor.process(&frame, &now()).unwrap()
        };
        let full = make(1.0);
        let faint = make(0.2);
        let peak = |f: &Frame| f.pixels.chunks_exact(4).map(|p| p[0]).max().unwrap_or(0);
        assert!(peak(&full) > 240, "full opacity text should be near white");
        let faint_peak = peak(&faint);
        assert!(
            faint_peak > 20 && faint_peak < 110,
            "faint text should be dim but visible, peak={faint_peak}"
        );
        assert!(diff_count(&frame, &faint) > 100);
    }

    #[test]
    fn static_text_is_cached_and_time_tokens_refresh() {
        let spec = WatermarkSpec {
            enabled: true,
            text: "{camera} {time}".into(),
            size_pct: 5.0,
            ..Default::default()
        };
        let frame = black_frame(320, 180);
        let mut compositor = OverlayCompositor::new(spec, "FJ Camera");
        let t1 = now();
        let a = compositor.process(&frame, &t1).unwrap();
        let key_before = compositor.cache.as_ref().unwrap().key.clone();
        let _b = compositor.process(&frame, &t1).unwrap();
        assert_eq!(compositor.cache.as_ref().unwrap().key, key_before);
        let t2 = Local.with_ymd_and_hms(2026, 12, 25, 17, 30, 13).unwrap();
        let c = compositor.process(&frame, &t2).unwrap();
        assert_ne!(compositor.cache.as_ref().unwrap().key, key_before);
        assert_ne!(a.pixels, c.pixels);
    }

    #[test]
    fn logo_is_scaled_and_composited() {
        let dir = tempfile::tempdir().unwrap();
        let logo_path = dir.path().join("logo.png");
        let mut logo = RgbaImage::new(40, 20);
        for pixel in logo.pixels_mut() {
            *pixel = image::Rgba([230, 30, 30, 255]);
        }
        logo.save(&logo_path).unwrap();

        let spec = WatermarkSpec {
            enabled: true,
            text: String::new(),
            image_path: Some(logo_path.clone()),
            anchor: Anchor::TopLeft,
            margin_pct: 0.0,
            image_width_pct: 5.0,
            plate: false,
            opacity: 1.0,
            ..Default::default()
        };
        let frame = blue_frame(320, 180);
        let mut compositor = OverlayCompositor::new(spec, "FJ Camera");
        let out = compositor.process(&frame, &now()).unwrap();
        assert!(diff_count(&frame, &out) > 20);
        // Target width is 16 px, so the centre pixel of the logo is red.
        let idx = (4 * 320 + 8) * 4;
        assert!(out.pixels[idx] > 180 && out.pixels[idx + 2] < 120);
        // Outside the 16x8 logo area the frame is untouched.
        let untouched = (40 * 320 + 100) * 4;
        assert_eq!(&out.pixels[untouched..untouched + 4], &[0, 0, 255, 255]);
    }

    #[test]
    fn logo_and_text_form_one_block() {
        let dir = tempfile::tempdir().unwrap();
        let logo_path = dir.path().join("logo.png");
        let mut logo = RgbaImage::new(20, 20);
        for pixel in logo.pixels_mut() {
            *pixel = image::Rgba([20, 240, 20, 255]);
        }
        logo.save(&logo_path).unwrap();
        let spec = WatermarkSpec {
            enabled: true,
            text: "CAM".into(),
            image_path: Some(logo_path),
            anchor: Anchor::Center,
            size_pct: 6.0,
            image_width_pct: 10.0,
            plate: true,
            opacity: 1.0,
            ..Default::default()
        };
        let frame = black_frame(400, 300);
        let mut compositor = OverlayCompositor::new(spec, "FJ Camera");
        let out = compositor.process(&frame, &now()).unwrap();
        assert!(diff_count(&frame, &out) > 500);
        let has_green = out
            .pixels
            .chunks_exact(4)
            .any(|p| p[1] > 180 && p[0] < 100 && p[2] < 100);
        let has_white = out.pixels.chunks_exact(4).any(|p| p[0] > 230 && p[1] > 230);
        assert!(has_green, "logo should be visible");
        assert!(has_white, "text should be visible");
    }

    #[test]
    fn invalid_logo_is_rejected_and_old_spec_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let broken = dir.path().join("broken.png");
        fs::write(&broken, b"not an image").unwrap();
        let good = WatermarkSpec {
            enabled: true,
            text: "OLD".into(),
            ..Default::default()
        };
        let mut compositor = OverlayCompositor::new(good.clone(), "FJ Camera");
        let bad = WatermarkSpec {
            enabled: true,
            text: "NEW".into(),
            image_path: Some(broken),
            ..Default::default()
        };
        let err = compositor.set_spec(bad).unwrap_err();
        assert!(matches!(err, MediaError::Logo { .. }));
        assert_eq!(compositor.spec(), &good.normalized());
        assert!(validate_watermark_spec(&compositor.spec().clone()).is_ok());

        let missing = WatermarkSpec {
            image_path: Some(dir.path().join("missing.png")),
            ..Default::default()
        };
        assert!(validate_watermark_spec(&missing).is_err());
    }

    #[test]
    fn text_change_invalidates_cache_and_keeps_processing() {
        let frame = black_frame(320, 180);
        let mut compositor = OverlayCompositor::new(
            WatermarkSpec {
                enabled: true,
                text: "A".into(),
                size_pct: 6.0,
                ..Default::default()
            },
            "FJ Camera",
        );
        let first = compositor.process(&frame, &now()).unwrap();
        compositor
            .set_spec(WatermarkSpec {
                enabled: true,
                text: "B".into(),
                size_pct: 6.0,
                ..Default::default()
            })
            .unwrap();
        let second = compositor.process(&frame, &now()).unwrap();
        assert_ne!(first.pixels, second.pixels);
    }
}
