//! Persistent settings: where they live, how they are loaded safely and how
//! they are written atomically.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use camera_core::Settings;
use directories::{ProjectDirs, UserDirs};

const APP_QUALIFIER: &str = "";
const APP_ORGANIZATION: &str = "";
const APP_NAME: &str = "camera-studio";
const SETTINGS_FILE: &str = "settings.json";

/// Outcome of [`SettingsStore::load`].
#[derive(Debug, Clone, PartialEq)]
pub enum SettingsLoadOutcome {
    /// The file was read and parsed.
    Loaded(Settings),
    /// No file exists yet; defaults apply.
    Missing,
    /// The file was unreadable JSON. It was moved to `.bak` when possible and
    /// defaults are returned.
    Recovered {
        settings: Settings,
        backup_path: Option<PathBuf>,
        error: String,
    },
    /// The file exists but could not be read (permissions, I/O). Defaults are
    /// returned and the file is left untouched.
    ReadFailed { error: String },
}

/// Reads and writes `settings.json` at a fixed path.
#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
}

impl SettingsStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Loads settings. Corrupted JSON is backed up next to the original file
    /// as `settings.json.bak`; an existing backup is replaced.
    pub fn load(&self) -> SettingsLoadOutcome {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return SettingsLoadOutcome::Missing;
            }
            Err(err) => {
                return SettingsLoadOutcome::ReadFailed {
                    error: format!("无法读取配置文件 {}：{err}", self.path.display()),
                };
            }
        };
        match serde_json::from_str::<Settings>(&text) {
            Ok(settings) => SettingsLoadOutcome::Loaded(settings),
            Err(err) => {
                let backup_path = self.backup_corrupt_file();
                SettingsLoadOutcome::Recovered {
                    settings: Settings::default(),
                    backup_path,
                    error: format!("配置文件已损坏（{err}）"),
                }
            }
        }
    }

    fn backup_corrupt_file(&self) -> Option<PathBuf> {
        let backup = backup_path(&self.path);
        // Windows' rename does not replace an existing target reliably across
        // filesystems; removing the old backup first keeps the latest corrupt
        // copy around.
        let _ = fs::remove_file(&backup);
        if fs::rename(&self.path, &backup).is_ok() {
            return Some(backup);
        }
        // Fall back to copy + remove when rename is not possible.
        if fs::copy(&self.path, &backup).is_ok() {
            let _ = fs::remove_file(&self.path);
            return Some(backup);
        }
        None
    }

    /// Saves atomically: write `settings.json.tmp`, fsync, then rename over
    /// the real file. Never leaves a partially written `settings.json`.
    pub fn save(&self, settings: &Settings) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)
                    .map_err(|err| format!("无法创建配置目录 {}：{err}", parent.display()))?;
            }
        }
        let mut json = serde_json::to_string_pretty(settings)
            .map_err(|err| format!("无法序列化配置：{err}"))?;
        json.push('\n');

        let tmp = temp_path(&self.path);
        let write_result = (|| -> io::Result<()> {
            let mut file = File::create(&tmp)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            Ok(())
        })();
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(format!("写入临时配置文件失败：{err}"));
        }
        if let Err(err) = fs::rename(&tmp, &self.path) {
            let _ = fs::remove_file(&tmp);
            return Err(format!("替换配置文件失败：{err}"));
        }
        Ok(())
    }
}

fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".bak");
    PathBuf::from(name)
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".tmp");
    PathBuf::from(name)
}

/// Standard per-user settings path:
/// `~/.config/camera-studio/settings.json` on Linux,
/// `~/Library/Application Support/camera-studio/settings.json` on macOS and
/// `%APPDATA%\camera-studio\settings.json` on Windows.
pub fn default_settings_path() -> PathBuf {
    match ProjectDirs::from(APP_QUALIFIER, APP_ORGANIZATION, APP_NAME) {
        Some(dirs) => dirs.config_dir().join(SETTINGS_FILE),
        None => PathBuf::from(SETTINGS_FILE),
    }
}

/// Default output directory: `Videos/CameraStudio`, falling back to
/// `<config>/recordings` and finally `./CameraStudio`.
pub fn default_output_dir() -> PathBuf {
    if let Some(videos) = UserDirs::new().and_then(|dirs| dirs.video_dir().map(Path::to_path_buf)) {
        return videos.join("CameraStudio");
    }
    if let Some(dirs) = ProjectDirs::from(APP_QUALIFIER, APP_ORGANIZATION, APP_NAME) {
        return dirs.data_dir().join("recordings");
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("CameraStudio")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_file_yields_missing() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("settings.json"));
        assert_eq!(store.load(), SettingsLoadOutcome::Missing);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let store = SettingsStore::new(dir.path().join("nested").join("settings.json"));
        let mut settings = Settings::default();
        settings.output.file_name_template = "take_{camera}".into();
        settings.last_device_id = Some("nokhwa:0".into());
        store.save(&settings).unwrap();
        assert_eq!(store.load(), SettingsLoadOutcome::Loaded(settings));
        assert!(!dir.path().join("nested").join("settings.json.tmp").exists());
    }

    #[test]
    fn corrupt_file_is_backed_up_and_defaults_returned() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{ not json").unwrap();
        let store = SettingsStore::new(&path);
        match store.load() {
            SettingsLoadOutcome::Recovered {
                settings,
                backup_path,
                error,
            } => {
                assert_eq!(settings, Settings::default());
                let backup = backup_path.expect("backup path");
                assert_eq!(backup, dir.path().join("settings.json.bak"));
                assert_eq!(fs::read_to_string(&backup).unwrap(), "{ not json");
                assert!(error.contains("损坏"));
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(!path.exists());
    }

    #[test]
    fn unknown_fields_are_ignored_and_missing_fields_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(
            &path,
            r#"{"version":1,"futureField":true,"output":{"container":"mkv"}}"#,
        )
        .unwrap();
        let store = SettingsStore::new(&path);
        match store.load() {
            SettingsLoadOutcome::Loaded(settings) => {
                assert_eq!(settings.output.container, camera_core::ContainerFormat::Mkv);
                assert_eq!(
                    settings.output.file_name_template,
                    camera_core::OutputSpec::default().file_name_template
                );
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
    }
}
