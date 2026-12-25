use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use camera_core::{Frame, SnapshotFormat};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};

use crate::error::MediaError;
use crate::naming::{append_part, candidate_path_for_snapshot, ensure_output_dir};

/// Encodes a frame to PNG or JPEG bytes.
///
/// PNG keeps the alpha channel; JPEG drops it and uses `jpeg_quality`
/// (clamped to 60..=100).
pub fn encode_snapshot(
    frame: &Frame,
    format: SnapshotFormat,
    jpeg_quality: u8,
) -> Result<Vec<u8>, MediaError> {
    let mut out = Vec::new();
    match format {
        SnapshotFormat::Png => {
            let encoder = PngEncoder::new(&mut out);
            encoder
                .write_image(
                    &frame.pixels,
                    frame.width,
                    frame.height,
                    ExtendedColorType::Rgba8,
                )
                .map_err(|e| MediaError::Image(format!("PNG 编码失败：{e}")))?;
        }
        SnapshotFormat::Jpeg => {
            let quality = jpeg_quality.clamp(60, 100);
            let rgb = rgba_to_rgb(&frame.pixels);
            let mut encoder = JpegEncoder::new_with_quality(&mut out, quality);
            encoder
                .encode(&rgb, frame.width, frame.height, ExtendedColorType::Rgb8)
                .map_err(|e| MediaError::Image(format!("JPEG 编码失败：{e}")))?;
        }
    }
    Ok(out)
}

fn rgba_to_rgb(pixels: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(pixels.len() / 4 * 3);
    for pixel in pixels.chunks_exact(4) {
        rgb.extend_from_slice(&pixel[..3]);
    }
    rgb
}

/// Writes already-encoded image bytes atomically:
/// `{final}.part` is created with `create_new`, filled and renamed.
pub fn write_snapshot_atomic(
    dir: &Path,
    stem: &str,
    format: SnapshotFormat,
    bytes: &[u8],
) -> Result<PathBuf, MediaError> {
    ensure_output_dir(dir)?;
    let extension = format.extension();
    for index in 0..=9999 {
        let final_path = candidate_path_for_snapshot(dir, stem, extension, index);
        if final_path.exists() {
            continue;
        }
        let temp_path = append_part(&final_path);
        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(MediaError::io(&temp_path, err)),
        };
        let write_result = file
            .write_all(bytes)
            .and_then(|()| file.flush())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(err) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(MediaError::io(&temp_path, err));
        }
        match fs::rename(&temp_path, &final_path) {
            Ok(()) => return Ok(final_path),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                let _ = fs::remove_file(&temp_path);
                continue;
            }
            Err(err) => {
                let _ = fs::remove_file(&temp_path);
                return Err(MediaError::io(&final_path, err));
            }
        }
    }
    Err(MediaError::io(
        dir,
        "同名文件超过 9999 个，无法继续自动编号",
    ))
}

/// Encodes and atomically saves one snapshot, returning the final path.
pub fn save_snapshot_atomic(
    frame: &Frame,
    dir: &Path,
    stem: &str,
    format: SnapshotFormat,
    jpeg_quality: u8,
) -> Result<PathBuf, MediaError> {
    let bytes = encode_snapshot(frame, format, jpeg_quality)?;
    write_snapshot_atomic(dir, stem, format, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn test_frame() -> Frame {
        let mut pixels = Vec::with_capacity(16 * 12 * 4);
        for y in 0..12 {
            for x in 0..16 {
                pixels.extend_from_slice(&[(x * 16) as u8, (y * 20) as u8, 90, 255]);
            }
        }
        Frame::from_vec(7, SystemTime::now(), 16, 12, pixels).unwrap()
    }

    #[test]
    fn png_has_signature_and_decodes() {
        let frame = test_frame();
        let bytes = encode_snapshot(&frame, SnapshotFormat::Png, 92).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(decoded.dimensions(), (16, 12));
        assert_eq!(
            decoded.get_pixel(3, 2).0,
            frame.pixels[(2 * 16 + 3) * 4..][..4]
        );
    }

    #[test]
    fn jpeg_has_soi_marker_and_decodes() {
        let frame = test_frame();
        let bytes = encode_snapshot(&frame, SnapshotFormat::Jpeg, 90).unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
        let decoded = image::load_from_memory(&bytes).unwrap();
        assert_eq!(decoded.width(), 16);
        assert_eq!(decoded.height(), 12);
    }

    #[test]
    fn atomic_write_avoids_overwriting_and_leaves_no_part() {
        let dir = tempfile::tempdir().unwrap();
        let frame = test_frame();
        let first = save_snapshot_atomic(
            frame_ref(&frame),
            dir.path(),
            "shot",
            SnapshotFormat::Png,
            92,
        )
        .unwrap();
        let second = save_snapshot_atomic(
            frame_ref(&frame),
            dir.path(),
            "shot",
            SnapshotFormat::Png,
            92,
        )
        .unwrap();
        assert_eq!(first.file_name().unwrap(), "shot.png");
        assert_eq!(second.file_name().unwrap(), "shot_01.png");
        assert!(first.exists() && second.exists());
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".part"))
            .collect();
        assert!(leftovers.is_empty());
        assert!(image::open(&first).is_ok());
    }

    fn frame_ref(frame: &Frame) -> &Frame {
        frame
    }
}
