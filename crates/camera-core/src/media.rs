use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Container written by the recorder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContainerFormat {
    #[default]
    Mp4,
    Mkv,
}

impl ContainerFormat {
    pub fn extension(self) -> &'static str {
        match self {
            ContainerFormat::Mp4 => "mp4",
            ContainerFormat::Mkv => "mkv",
        }
    }

    /// Muxer name passed to FFmpeg via `-f`.
    pub fn ffmpeg_muxer(self) -> &'static str {
        match self {
            ContainerFormat::Mp4 => "mp4",
            ContainerFormat::Mkv => "matroska",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ContainerFormat::Mp4 => "MP4",
            ContainerFormat::Mkv => "MKV",
        }
    }
}

/// Video codec. Restricted to the encoders Camera Studio knows how to drive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    #[default]
    H264,
    H265,
}

impl VideoCodec {
    pub fn ffmpeg_encoder(self) -> &'static str {
        match self {
            VideoCodec::H264 => "libx264",
            VideoCodec::H265 => "libx265",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::H265 => "H.265",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "h264" | "h.264" | "avc" => Some(VideoCodec::H264),
            "h265" | "h.265" | "hevc" => Some(VideoCodec::H265),
            _ => None,
        }
    }
}

/// Quality preset mapped to CRF + x264/x265 preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QualityPreset {
    High,
    #[default]
    Standard,
    Light,
}

impl QualityPreset {
    pub fn label(self) -> &'static str {
        match self {
            QualityPreset::High => "高质量",
            QualityPreset::Standard => "标准",
            QualityPreset::Light => "轻量",
        }
    }

    pub fn crf(self) -> u8 {
        match self {
            QualityPreset::High => 18,
            QualityPreset::Standard => 21,
            QualityPreset::Light => 27,
        }
    }

    pub fn preset(self) -> &'static str {
        match self {
            QualityPreset::High => "medium",
            QualityPreset::Standard | QualityPreset::Light => "veryfast",
        }
    }
}

/// Still-image format for snapshots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SnapshotFormat {
    #[default]
    Png,
    Jpeg,
}

impl SnapshotFormat {
    pub fn extension(self) -> &'static str {
        match self {
            SnapshotFormat::Png => "png",
            SnapshotFormat::Jpeg => "jpg",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SnapshotFormat::Png => "PNG（无损）",
            SnapshotFormat::Jpeg => "JPEG（体积小）",
        }
    }

    pub fn parse_extension(ext: &str) -> Option<Self> {
        match ext.to_ascii_lowercase().as_str() {
            "png" => Some(SnapshotFormat::Png),
            "jpg" | "jpeg" => Some(SnapshotFormat::Jpeg),
            _ => None,
        }
    }
}

/// Output preferences: where files go, how they are named and encoded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct OutputSpec {
    pub output_dir: PathBuf,
    pub file_name_template: String,
    pub container: ContainerFormat,
    pub video_codec: VideoCodec,
    pub quality: QualityPreset,
    pub snapshot_format: SnapshotFormat,
    pub jpeg_quality: u8,
}

impl Default for OutputSpec {
    fn default() -> Self {
        Self {
            output_dir: PathBuf::new(),
            file_name_template: "{camera}_{datetime}".to_string(),
            container: ContainerFormat::Mp4,
            video_codec: VideoCodec::H264,
            quality: QualityPreset::Standard,
            snapshot_format: SnapshotFormat::Png,
            jpeg_quality: 92,
        }
    }
}

impl OutputSpec {
    pub fn normalized(&self) -> Self {
        let defaults = OutputSpec::default();
        let mut out = self.clone();
        if out.file_name_template.trim().is_empty() {
            out.file_name_template = defaults.file_name_template;
        }
        out.jpeg_quality = out.jpeg_quality.clamp(60, 100);
        out
    }
}

/// Result of probing FFmpeg at startup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FfmpegInfo {
    pub path: PathBuf,
    pub version: String,
    pub codecs: Vec<VideoCodec>,
}

impl FfmpegInfo {
    pub fn supports(&self, codec: VideoCodec) -> bool {
        self.codecs.contains(&codec)
    }
}
