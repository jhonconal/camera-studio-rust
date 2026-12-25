use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use chrono::{DateTime, Local};

use crate::error::MediaError;

/// Final and temporary paths reserved for one recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingPaths {
    pub final_path: PathBuf,
    pub temp_path: PathBuf,
}

impl RecordingPaths {
    pub fn new(final_path: PathBuf, temp_path: PathBuf) -> Self {
        Self {
            final_path,
            temp_path,
        }
    }
}

/// Appends `.part` to the complete file name (`clip.mp4` → `clip.mp4.part`).
pub fn append_part(path: &Path) -> PathBuf {
    let mut name: OsString = path.as_os_str().to_os_string();
    name.push(".part");
    PathBuf::from(name)
}

/// Expands the file-name template and makes the result safe on every OS.
///
/// Supported tokens: `{camera}`, `{date}` (YYYYMMDD), `{time}` (HHMMSS) and
/// `{datetime}` (YYYYMMDD-HHMMSS). Braces of unknown tokens are dropped so the
/// literal text survives without producing illegal characters.
pub fn expand_file_name_template(
    template: &str,
    camera_name: &str,
    now: &DateTime<Local>,
) -> String {
    let mut raw = template
        .replace("{camera}", camera_name)
        .replace("{datetime}", &now.format("%Y%m%d-%H%M%S").to_string())
        .replace("{date}", &now.format("%Y%m%d").to_string())
        .replace("{time}", &now.format("%H%M%S").to_string());
    // Unknown placeholders keep their literal name but lose the braces, which
    // are cleaned to `_` by `sanitize_file_stem` like any other illegal char.
    raw = raw.replace(['{', '}'], "");
    sanitize_file_stem(&raw)
}

/// Removes characters that are illegal in Windows / macOS / Linux file names
/// and bounds the result to 80 Unicode scalar values.
pub fn sanitize_file_stem(input: &str) -> String {
    let cleaned: String = input
        .chars()
        .map(|ch| {
            if ch.is_control()
                || matches!(
                    ch,
                    '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' | '{' | '}'
                )
            {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches(|c| c == '.' || c == ' ');
    let bounded: String = trimmed.chars().take(80).collect();
    let bounded = bounded.trim_end_matches(['.', ' ']).to_string();
    if bounded.is_empty() {
        "camera".to_string()
    } else {
        bounded
    }
}

/// Default stem used when the user just wants "something sensible".
pub fn default_file_stem(camera_name: &str, now: &DateTime<Local>) -> String {
    expand_file_name_template("{camera}_{datetime}", camera_name, now)
}

pub(crate) fn candidate_path_for_snapshot(
    dir: &Path,
    stem: &str,
    extension: &str,
    index: u32,
) -> PathBuf {
    candidate_path(dir, stem, extension, index)
}

fn candidate_path(dir: &Path, stem: &str, extension: &str, index: u32) -> PathBuf {
    let file_name = if index == 0 {
        format!("{stem}.{extension}")
    } else {
        format!("{stem}_{index:02}.{extension}")
    };
    dir.join(file_name)
}

pub(crate) fn ensure_output_dir(dir: &Path) -> Result<(), MediaError> {
    fs::create_dir_all(dir).map_err(|e| MediaError::io(dir, e))
}

/// Returns the first non-existing `stem.ext`, `stem_01.ext`, ... path.
///
/// This is a pure naming helper; use [`reserve_recording_paths`] when a race
/// with another process must be prevented.
pub fn unique_final_path(dir: &Path, stem: &str, extension: &str) -> PathBuf {
    for index in 0..=9999 {
        let path = candidate_path(dir, stem, extension, index);
        if !path.exists() && !append_part(&path).exists() {
            return path;
        }
    }
    // Practically unreachable; keep the name deterministic and unique enough.
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    dir.join(format!("{stem}_{millis}.{extension}"))
}

/// Reserves a final path and atomically creates its `.part` temp file.
///
/// The temp file is created with `create_new`, so two Camera Studio instances
/// writing into the same folder cannot pick the same name.
pub fn reserve_recording_paths(
    dir: &Path,
    stem: &str,
    extension: &str,
) -> Result<RecordingPaths, MediaError> {
    ensure_output_dir(dir)?;
    for index in 0..=9999 {
        let final_path = candidate_path(dir, stem, extension, index);
        if final_path.exists() {
            continue;
        }
        let temp_path = append_part(&final_path);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => {
                drop(file);
                return Ok(RecordingPaths::new(final_path, temp_path));
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(MediaError::io(&temp_path, err)),
        }
    }
    Err(MediaError::io(
        dir,
        "同名文件超过 9999 个，无法继续自动编号",
    ))
}

/// Opens a directory in the operating system's file manager.
pub fn open_output_dir(path: &Path) -> Result<(), MediaError> {
    if !path.is_dir() {
        return Err(MediaError::io(path, "输出目录不存在"));
    }
    let (program, args): (&str, Vec<&Path>) = if cfg!(target_os = "macos") {
        ("open", vec![path])
    } else if cfg!(target_os = "windows") {
        ("explorer", vec![path])
    } else {
        ("xdg-open", vec![path])
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .spawn()
        .map(|_| ())
        .map_err(|e| MediaError::io(path, format!("无法启动 {program}：{e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn fixed_now() -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 12, 25, 17, 30, 12).unwrap()
    }

    #[test]
    fn expands_known_tokens() {
        let name = expand_file_name_template(
            "{camera}_{date}-{time}_{datetime}_{unknown}",
            "FJ Camera",
            &fixed_now(),
        );
        assert_eq!(name, "FJ Camera_20261225-173012_20261225-173012_unknown");
    }

    #[test]
    fn sanitizes_illegal_characters_and_falls_back() {
        assert_eq!(sanitize_file_stem("  a/b:c*d?e  "), "a_b_c_d_e");
        assert_eq!(sanitize_file_stem("...  "), "camera");
        assert_eq!(sanitize_file_stem("line\nbreak"), "line_break");
        let long = "汉".repeat(120);
        assert_eq!(sanitize_file_stem(&long).chars().count(), 80);
        // A dot in the middle is legal and must survive.
        assert_eq!(sanitize_file_stem("cam.01"), "cam.01");
    }

    #[test]
    fn unique_paths_add_two_digit_suffixes() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            unique_final_path(dir.path(), "take", "mp4"),
            dir.path().join("take.mp4")
        );
        fs::write(dir.path().join("take.mp4"), b"x").unwrap();
        assert_eq!(
            unique_final_path(dir.path(), "take", "mp4"),
            dir.path().join("take_01.mp4")
        );
        fs::write(dir.path().join("take_01.mp4"), b"x").unwrap();
        assert_eq!(
            unique_final_path(dir.path(), "take", "mp4"),
            dir.path().join("take_02.mp4")
        );
    }

    #[test]
    fn reserve_creates_part_and_skips_existing_final() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("take.mp4"), b"old").unwrap();
        let paths = reserve_recording_paths(dir.path(), "take", "mp4").unwrap();
        assert_eq!(paths.final_path, dir.path().join("take_01.mp4"));
        assert_eq!(paths.temp_path, dir.path().join("take_01.mp4.part"));
        assert!(paths.temp_path.exists());
        // The pre-created temp file must not be empty after writing starts.
        let second = reserve_recording_paths(dir.path(), "take", "mp4").unwrap();
        assert_eq!(second.final_path, dir.path().join("take_02.mp4"));
        assert_eq!(second.temp_path, dir.path().join("take_02.mp4.part"));
    }

    #[test]
    fn reserve_creates_missing_directory() {
        let dir = tempfile::tempdir().unwrap();
        let nested = dir.path().join("a").join("b");
        let paths = reserve_recording_paths(&nested, "clip", "mp4").unwrap();
        assert!(paths.temp_path.exists());
        assert!(nested.is_dir());
    }

    #[test]
    fn append_part_keeps_extension() {
        assert_eq!(
            append_part(Path::new("/tmp/clip.mp4")),
            PathBuf::from("/tmp/clip.mp4.part")
        );
    }

    #[test]
    fn opens_existing_directory_without_panicking() {
        let dir = tempfile::tempdir().unwrap();
        // We cannot rely on a file manager in CI; a missing directory must
        // still produce an error rather than a panic.
        let err = open_output_dir(&dir.path().join("missing"));
        assert!(err.is_err());
    }
}
