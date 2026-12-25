use std::sync::Arc;
use std::time::SystemTime;

use crate::CoreError;

/// A decoded, owned video frame in packed RGBA8.
///
/// Frames are immutable and cheap to clone: every consumer (preview, snapshot,
/// recorder) shares the same pixels through `Arc`.
#[derive(Debug, Clone)]
pub struct Frame {
    pub sequence: u64,
    pub captured_at: SystemTime,
    pub width: u32,
    pub height: u32,
    pub pixels: Arc<[u8]>,
}

impl Frame {
    /// Creates a frame after validating that the buffer is exactly
    /// `width * height * 4` bytes.
    pub fn new(
        sequence: u64,
        captured_at: SystemTime,
        width: u32,
        height: u32,
        pixels: impl Into<Arc<[u8]>>,
    ) -> Result<Self, CoreError> {
        let pixels = pixels.into();
        if width == 0 || height == 0 {
            return Err(CoreError::InvalidInput("画面尺寸不能为 0".into()));
        }
        let expected = width as usize * height as usize * 4;
        if pixels.len() != expected {
            return Err(CoreError::InvalidInput(format!(
                "RGBA 缓冲区大小不匹配：期望 {expected} 字节，实际 {} 字节",
                pixels.len()
            )));
        }
        Ok(Self {
            sequence,
            captured_at,
            width,
            height,
            pixels,
        })
    }

    /// Convenience constructor for trusted buffers (tests, adapters).
    pub fn from_vec(
        sequence: u64,
        captured_at: SystemTime,
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    ) -> Result<Self, CoreError> {
        Self::new(sequence, captured_at, width, height, pixels)
    }

    pub fn stride(&self) -> usize {
        self.width as usize * 4
    }

    /// A solid-colour RGBA frame. Handy for tests and empty states.
    pub fn solid(
        sequence: u64,
        captured_at: SystemTime,
        width: u32,
        height: u32,
        rgba: [u8; 4],
    ) -> Self {
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for _ in 0..(width as usize * height as usize) {
            pixels.extend_from_slice(&rgba);
        }
        Self {
            sequence,
            captured_at,
            width,
            height,
            pixels: pixels.into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_buffer_size() {
        let result = Frame::new(1, SystemTime::now(), 2, 2, vec![0u8; 15]);
        assert!(matches!(result, Err(CoreError::InvalidInput(_))));
    }

    #[test]
    fn accepts_matching_buffer() {
        let frame = Frame::solid(1, SystemTime::now(), 3, 2, [10, 20, 30, 255]);
        assert_eq!(frame.pixels.len(), 24);
        assert_eq!(frame.stride(), 12);
    }
}
