use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use camera_core::{
    ContainerFormat, FfmpegInfo, Frame, RecordingSpec, RecordingStats, RecordingSummary, VideoCodec,
};
use crossbeam_channel::{bounded, Receiver, Sender, TrySendError};

use crate::error::MediaError;

/// Name of the FFmpeg executable on the current platform.
pub fn ffmpeg_exe_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    }
}

fn command_for(program: &Path) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: never flash a console window for child processes.
        command.creation_flags(0x0800_0000);
    }
    command
}

fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

/// Finds FFmpeg in the documented order:
/// 1. `CAMERA_STUDIO_FFMPEG` (explicit override);
/// 2. a sidecar next to the Camera Studio executable (including `.app`
///    resource folders on macOS);
/// 3. `PATH`;
/// 4. common macOS package-manager directories (GUI `.app` launches do not
///    inherit the user's shell `PATH`).
pub fn find_ffmpeg() -> Option<PathBuf> {
    if let Some(configured) = std::env::var_os("CAMERA_STUDIO_FFMPEG") {
        if !configured.is_empty() {
            let path = PathBuf::from(configured);
            if is_executable_file(&path) {
                return Some(path);
            }
            #[cfg(target_os = "windows")]
            {
                let with_ext = path.with_extension("exe");
                if is_executable_file(&with_ext) {
                    return Some(with_ext);
                }
            }
        }
    }

    if let Ok(current) = std::env::current_exe() {
        if let Some(exe_dir) = current.parent() {
            let sidecar = exe_dir.join(ffmpeg_exe_name());
            if is_executable_file(&sidecar) {
                return Some(sidecar);
            }
            #[cfg(target_os = "macos")]
            {
                // .../Camera Studio.app/Contents/MacOS/camera-studio
                if let Some(contents) = exe_dir.parent() {
                    let resource = contents.join("Resources").join(ffmpeg_exe_name());
                    if is_executable_file(&resource) {
                        return Some(resource);
                    }
                }
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(ffmpeg_exe_name());
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/opt/local/bin"] {
            let candidate = Path::new(dir).join(ffmpeg_exe_name());
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Runs `ffmpeg -version` and `ffmpeg -encoders` and caches the result.
/// Returns `None` when FFmpeg is missing or cannot be executed.
pub fn probe_ffmpeg() -> Option<FfmpegInfo> {
    let path = find_ffmpeg()?;
    let version_output = command_for(&path).arg("-version").output().ok()?;
    if !version_output.status.success() {
        return None;
    }
    let version_stdout = String::from_utf8_lossy(&version_output.stdout);
    let version = version_stdout
        .lines()
        .next()
        .unwrap_or("ffmpeg")
        .trim()
        .to_string();

    let encoders_output = command_for(&path)
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()?;
    if !encoders_output.status.success() {
        return Some(FfmpegInfo {
            path,
            version,
            codecs: Vec::new(),
        });
    }
    let encoders_text = String::from_utf8_lossy(&encoders_output.stdout);
    let has_encoder = |encoder: &str| {
        encoders_text
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(encoder))
    };
    let mut codecs = Vec::new();
    if has_encoder(VideoCodec::H264.ffmpeg_encoder()) {
        codecs.push(VideoCodec::H264);
    }
    if has_encoder(VideoCodec::H265.ffmpeg_encoder()) {
        codecs.push(VideoCodec::H265);
    }
    Some(FfmpegInfo {
        path,
        version,
        codecs,
    })
}

/// Builds the FFmpeg argument vector (without the executable name).
///
/// The input is raw RGBA frames on stdin at the camera's negotiated frame
/// rate; output is silent H.264 / H.265 in MP4 or MKV.
pub fn build_ffmpeg_args(spec: &RecordingSpec) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    let mut push = |value: &str| args.push(OsString::from(value));

    push("-hide_banner");
    push("-loglevel");
    push("error");
    push("-y");
    push("-f");
    push("rawvideo");
    push("-pixel_format");
    push("rgba");
    push("-video_size");
    push(&format!("{}x{}", spec.width, spec.height));
    push("-framerate");
    push(&spec.fps.max(1).to_string());
    push("-i");
    push("pipe:0");
    push("-an");
    push("-c:v");
    push(spec.codec.ffmpeg_encoder());
    push("-preset");
    push(spec.quality.preset());
    push("-crf");
    push(&spec.quality.crf().to_string());
    if spec.width % 2 != 0 || spec.height % 2 != 0 {
        push("-vf");
        push("scale=trunc(iw/2)*2:trunc(ih/2)*2");
    }
    push("-pix_fmt");
    push("yuv420p");
    if spec.codec == VideoCodec::H265 && spec.container == ContainerFormat::Mp4 {
        push("-tag:v");
        push("hvc1");
    }
    if spec.container == ContainerFormat::Mp4 {
        push("-movflags");
        push("+faststart");
    }
    push("-f");
    push(spec.container.ffmpeg_muxer());
    args.push(spec.temp_path.as_os_str().to_os_string());
    args
}

/// Notifications emitted by the recorder thread.
#[derive(Debug)]
pub enum RecorderEvent {
    Progress(RecordingStats),
    Finished(Result<RecordingSummary, MediaError>),
}

/// Callback invoked from the recorder thread. It must not block for long.
pub type RecorderNotify = Box<dyn Fn(RecorderEvent) + Send + 'static>;

/// Handle to a running recorder. The actual encoding happens in FFmpeg and the
/// pipe writer runs on its own thread.
pub struct Recorder {
    frames: Option<Sender<Arc<Frame>>>,
    dropped: Arc<AtomicU64>,
    join: Option<JoinHandle<()>>,
}

impl Recorder {
    /// Spawns FFmpeg and the frame-writing thread.
    ///
    /// `spec.temp_path` is overwritten by FFmpeg (`-y`); callers normally
    /// reserve it first with `reserve_recording_paths`.
    pub fn start(
        spec: RecordingSpec,
        ffmpeg: &Path,
        notify: RecorderNotify,
    ) -> Result<Self, MediaError> {
        if spec.width == 0 || spec.height == 0 {
            return Err(MediaError::FfmpegStart("画面尺寸为 0，无法录制".into()));
        }
        if spec.final_path == spec.temp_path {
            return Err(MediaError::FfmpegStart("临时文件与最终文件不能相同".into()));
        }
        if let Some(parent) = spec.temp_path.parent() {
            fs::create_dir_all(parent).map_err(|e| MediaError::io(parent, e))?;
        }

        let args = build_ffmpeg_args(&spec);
        let mut child = command_for(ffmpeg)
            .args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| {
                let _ = fs::remove_file(&spec.temp_path);
                MediaError::FfmpegStart(format!("无法启动 {}：{e}", ffmpeg.display()))
            })?;

        let stdin = child.stdin.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&spec.temp_path);
            MediaError::FfmpegStart("无法打开 FFmpeg 的标准输入".into())
        })?;
        let stderr = child.stderr.take();
        let stderr_reader = stderr.map(spawn_stderr_reader);

        let (tx, rx) = bounded::<Arc<Frame>>(8);
        let dropped = Arc::new(AtomicU64::new(0));
        let thread_dropped = Arc::clone(&dropped);
        let thread_spec = spec.clone();
        let spawn_cleanup_path = spec.temp_path.clone();
        let join = thread::Builder::new()
            .name("camera-recorder".into())
            .spawn(move || {
                run_writer(
                    thread_spec,
                    child,
                    stdin,
                    stderr_reader,
                    rx,
                    thread_dropped,
                    notify,
                );
            })
            .map_err(|e| {
                let _ = fs::remove_file(&spawn_cleanup_path);
                MediaError::RecorderThread(e.to_string())
            })?;

        Ok(Self {
            frames: Some(tx),
            dropped,
            join: Some(join),
        })
    }

    /// Non-blocking frame submission. Returns `false` when the bounded queue
    /// was full (the frame is counted as dropped) or the recorder is closing.
    pub fn try_submit(&self, frame: Arc<Frame>) -> bool {
        let Some(tx) = &self.frames else {
            return false;
        };
        match tx.try_send(frame) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Closes stdin so FFmpeg flushes and finalizes the file. Non-blocking;
    /// the `Finished` notification arrives on the recorder thread afterwards.
    pub fn close_input(&mut self) {
        self.frames.take();
    }

    pub fn input_closed(&self) -> bool {
        self.frames.is_none()
    }

    pub fn dropped_frames(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    /// Waits for the writer thread. Call after `close_input` and/or after the
    /// `Finished` notification has been observed.
    pub fn join(&mut self) -> Result<(), MediaError> {
        if let Some(handle) = self.join.take() {
            handle
                .join()
                .map_err(|_| MediaError::RecorderThread("录制写入线程异常退出".into()))?;
        }
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // Dropping the sender closes FFmpeg's stdin. The writer thread may keep
        // running detached and still emits its Finished notification; this is a
        // safety net for unexpected drops, normal paths call join() explicitly.
        self.frames.take();
    }
}

fn spawn_stderr_reader(mut stderr: ChildStderr) -> JoinHandle<String> {
    thread::spawn(move || {
        const MAX_CAPTURED: usize = 16 * 1024;
        let mut captured: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 1024];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if captured.len() < MAX_CAPTURED {
                        let remaining = MAX_CAPTURED - captured.len();
                        captured.extend_from_slice(&chunk[..n.min(remaining)]);
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&captured).trim().to_string()
    })
}

fn file_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn emit_progress(
    notify: &RecorderNotify,
    started_at: Instant,
    frames_written: u64,
    dropped: &AtomicU64,
    temp_path: &Path,
) {
    notify(RecorderEvent::Progress(RecordingStats {
        elapsed_secs: started_at.elapsed().as_secs_f64(),
        frames_written,
        frames_dropped: dropped.load(Ordering::Relaxed),
        bytes_written: file_size(temp_path),
    }));
}

fn cleanup_temp(path: &Path) {
    match fs::remove_file(path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => tracing::warn!(path = %path.display(), %err, "无法清理录制临时文件"),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_writer(
    spec: RecordingSpec,
    mut child: Child,
    mut stdin: impl Write,
    stderr_reader: Option<JoinHandle<String>>,
    rx: Receiver<Arc<Frame>>,
    dropped: Arc<AtomicU64>,
    notify: RecorderNotify,
) {
    let started_at = Instant::now();
    let mut frames_written: u64 = 0;
    let mut last_emit = Instant::now();
    let mut write_error: Option<String> = None;
    let fps = spec.fps.max(1) as f64;

    loop {
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(frame) => {
                let expected = spec.width as usize * spec.height as usize * 4;
                if frame.pixels.len() != expected {
                    write_error = Some(format!(
                        "帧尺寸与录制规格不一致：期望 {expected} 字节，实际 {} 字节",
                        frame.pixels.len()
                    ));
                    break;
                }
                if let Err(err) = stdin.write_all(&frame.pixels) {
                    write_error = Some(format!("写入 FFmpeg 失败：{err}"));
                    break;
                }
                frames_written += 1;
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
        if last_emit.elapsed() >= Duration::from_millis(500) {
            emit_progress(
                &notify,
                started_at,
                frames_written,
                &dropped,
                &spec.temp_path,
            );
            last_emit = Instant::now();
        }
    }

    // Closing stdin tells FFmpeg that no more frames will arrive.
    drop(stdin);

    let status = child.wait();
    let stderr_text = stderr_reader
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();

    let finish_error = |message: String| {
        cleanup_temp(&spec.temp_path);
        let _ = fs::remove_file(&spec.final_path);
        notify(RecorderEvent::Finished(Err(MediaError::FfmpegFailed(
            message,
        ))));
    };

    match (status, write_error) {
        (_, Some(err)) => {
            let _ = child.kill();
            let _ = child.wait();
            let detail = if stderr_text.is_empty() {
                err
            } else {
                format!("{err}；FFmpeg：{stderr_text}")
            };
            finish_error(detail);
        }
        (Err(err), None) => {
            let _ = child.kill();
            finish_error(format!("等待 FFmpeg 退出失败：{err}"));
        }
        (Ok(status), None) if !status.success() => {
            let detail = if stderr_text.is_empty() {
                format!("FFmpeg 退出状态：{status}")
            } else {
                format!("FFmpeg 退出状态 {status}：{stderr_text}")
            };
            finish_error(detail);
        }
        (Ok(_), None) => {
            if frames_written == 0 {
                finish_error("未写入任何视频帧，录制文件为空".into());
                return;
            }
            if let Err(err) = fs::rename(&spec.temp_path, &spec.final_path) {
                finish_error(format!(
                    "无法保存录制文件 {}：{err}",
                    spec.final_path.display()
                ));
                return;
            }
            let bytes_written = file_size(&spec.final_path);
            if bytes_written == 0 {
                let _ = fs::remove_file(&spec.final_path);
                finish_error("FFmpeg 生成的录制文件为空".into());
                return;
            }
            let frames_dropped = dropped.load(Ordering::Relaxed);
            let elapsed_secs = started_at.elapsed().as_secs_f64();
            let warning = shortfall_warning(
                frames_written,
                frames_dropped,
                spec.fps.max(1),
                elapsed_secs,
            );
            emit_progress(
                &notify,
                started_at,
                frames_written,
                &dropped,
                &spec.final_path,
            );
            let summary = RecordingSummary {
                final_path: spec.final_path.clone(),
                container: spec.container,
                codec: spec.codec,
                width: spec.width,
                height: spec.height,
                fps: spec.fps,
                duration_secs: frames_written as f64 / fps,
                frames_written,
                frames_dropped,
                bytes_written,
                warning,
            };
            notify(RecorderEvent::Finished(Ok(summary)));
        }
    }
}

/// Describes any gap between the frames that reached FFmpeg and what the
/// negotiated constant frame rate would have produced in the elapsed wall time.
///
/// Two causes are reported: frames dropped because the recorder queue was full
/// (FFmpeg could not keep up), and a camera that delivered fewer frames than
/// the frame rate its format promises. In both cases the fixed-rate output is
/// shorter than the real recording; the summary says so instead of pretending
/// the video covers the full duration.
fn shortfall_warning(
    frames_written: u64,
    frames_dropped: u64,
    fps: u32,
    elapsed_secs: f64,
) -> Option<String> {
    let fps_f = f64::from(fps.max(1));
    let expected = (elapsed_secs * fps_f).round() as u64;
    let accounted = frames_written.saturating_add(frames_dropped);
    // Allow a quarter of a second of start/stop slack before calling it short.
    let tolerance = (fps_f * 0.25).ceil() as u64;
    let deficit = expected.saturating_sub(accounted);
    let mut parts: Vec<String> = Vec::new();
    if frames_dropped > 0 {
        parts.push(format!(
            "录制期间丢弃 {frames_dropped} 帧，成片时长可能短于实际时长"
        ));
    }
    if expected > 0 && deficit > tolerance {
        let actual_fps = if elapsed_secs > 0.0 {
            accounted as f64 / elapsed_secs
        } else {
            0.0
        };
        parts.push(format!(
            "摄像头实际输出约 {actual_fps:.1} fps，低于协商的 {fps} fps；成片时长 {:.1} 秒短于实际录制 {:.1} 秒",
            frames_written as f64 / fps_f,
            elapsed_secs
        ));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("；"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camera_core::QualityPreset;

    fn spec(container: ContainerFormat, codec: VideoCodec, w: u32, h: u32) -> RecordingSpec {
        RecordingSpec {
            final_path: PathBuf::from("/tmp/out/clip.mp4"),
            temp_path: PathBuf::from("/tmp/out/clip.mp4.part"),
            container,
            codec,
            quality: QualityPreset::Standard,
            width: w,
            height: h,
            fps: 30,
        }
    }

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn h264_mp4_default_args() {
        let args = strings(&build_ffmpeg_args(&spec(
            ContainerFormat::Mp4,
            VideoCodec::H264,
            1920,
            1080,
        )));
        let joined = args.join(" ");
        assert!(joined.contains(
            "-f rawvideo -pixel_format rgba -video_size 1920x1080 -framerate 30 -i pipe:0"
        ));
        assert!(joined.contains("-an -c:v libx264 -preset veryfast -crf 21 -pix_fmt yuv420p"));
        assert!(joined.contains("-movflags +faststart -f mp4 /tmp/out/clip.mp4.part"));
        assert!(!joined.contains("-tag:v"));
        assert!(!joined.contains("-vf"));
    }

    #[test]
    fn h265_mkv_uses_matroska_and_no_mp4_flags() {
        let mut s = spec(ContainerFormat::Mkv, VideoCodec::H265, 1280, 720);
        s.quality = QualityPreset::High;
        let joined = strings(&build_ffmpeg_args(&s)).join(" ");
        assert!(joined.contains("-c:v libx265 -preset medium -crf 18"));
        assert!(joined.contains("-f matroska"));
        assert!(!joined.contains("-movflags"));
        assert!(!joined.contains("-tag:v"));
    }

    #[test]
    fn h265_mp4_gets_hvc1_tag() {
        let joined = strings(&build_ffmpeg_args(&spec(
            ContainerFormat::Mp4,
            VideoCodec::H265,
            1280,
            720,
        )))
        .join(" ");
        assert!(joined.contains("-tag:v hvc1"));
        assert!(joined.contains("-movflags +faststart"));
    }

    #[test]
    fn odd_dimensions_add_even_scale_filter() {
        let joined = strings(&build_ffmpeg_args(&spec(
            ContainerFormat::Mp4,
            VideoCodec::H264,
            641,
            361,
        )))
        .join(" ");
        assert!(joined.contains("-vf scale=trunc(iw/2)*2:trunc(ih/2)*2"));
        let even = strings(&build_ffmpeg_args(&spec(
            ContainerFormat::Mp4,
            VideoCodec::H264,
            640,
            360,
        )))
        .join(" ");
        assert!(!even.contains("-vf"));
    }

    #[test]
    fn shortfall_warning_distinguishes_drops_underdelivery_and_normal() {
        // 1.2 s at 30 fps with 36 frames: within the 0.25 s tolerance.
        assert!(shortfall_warning(36, 0, 30, 1.25).is_none());
        // Queue drops are always reported.
        let warning = shortfall_warning(36, 3, 30, 1.3).unwrap();
        assert!(warning.contains("丢弃 3 帧"), "{warning}");
        assert!(!warning.contains("实际输出"), "{warning}");
        // Camera delivering ~10 fps while advertising 30 fps.
        let warning = shortfall_warning(40, 0, 30, 4.3).unwrap();
        assert!(warning.contains("实际输出约 9.3 fps"), "{warning}");
        assert!(warning.contains("低于协商的 30 fps"), "{warning}");
        assert!(
            warning.contains("成片时长 1.3 秒短于实际录制 4.3 秒"),
            "{warning}"
        );
        // Both problems at once.
        let warning = shortfall_warning(30, 4, 30, 4.0).unwrap();
        assert!(warning.contains("丢弃 4 帧"), "{warning}");
        assert!(warning.contains("实际输出约"), "{warning}");
        // Tiny recordings are not judged.
        assert!(shortfall_warning(2, 0, 30, 0.2).is_none());
    }

    #[test]
    fn light_quality_uses_crf_27_and_veryfast() {
        let mut s = spec(ContainerFormat::Mp4, VideoCodec::H264, 640, 480);
        s.quality = QualityPreset::Light;
        let joined = strings(&build_ffmpeg_args(&s)).join(" ");
        assert!(joined.contains("-preset veryfast -crf 27"));
    }
}
