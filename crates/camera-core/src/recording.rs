use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{ContainerFormat, QualityPreset, VideoCodec};

/// Complete, immutable description of one recording job.
#[derive(Debug, Clone, PartialEq)]
pub struct RecordingSpec {
    pub final_path: PathBuf,
    pub temp_path: PathBuf,
    pub container: ContainerFormat,
    pub codec: VideoCodec,
    pub quality: QualityPreset,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
}

/// Live progress emitted about twice per second while recording.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RecordingStats {
    pub elapsed_secs: f64,
    pub frames_written: u64,
    pub frames_dropped: u64,
    pub bytes_written: u64,
}

/// Final result of a finished recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecordingSummary {
    pub final_path: PathBuf,
    pub container: ContainerFormat,
    pub codec: VideoCodec,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub duration_secs: f64,
    pub frames_written: u64,
    pub frames_dropped: u64,
    pub bytes_written: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}
