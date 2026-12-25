//! Media pipeline: watermark compositing, snapshots, naming and FFmpeg recording.
//!
//! Nothing in this crate knows about cameras or the user interface. It takes
//! decoded RGBA frames from `camera-core` and produces files.

pub mod error;
pub mod ffmpeg;
pub mod naming;
pub mod snapshot;
pub mod watermark;

pub use error::MediaError;
pub use ffmpeg::{
    build_ffmpeg_args, find_ffmpeg, probe_ffmpeg, Recorder, RecorderEvent, RecorderNotify,
};
pub use naming::{
    default_file_stem, expand_file_name_template, open_output_dir, reserve_recording_paths,
    sanitize_file_stem, unique_final_path, RecordingPaths,
};
pub use snapshot::{encode_snapshot, save_snapshot_atomic, write_snapshot_atomic};
pub use watermark::{
    expand_overlay_text, load_logo_image, validate_watermark_spec, OverlayCompositor,
};
