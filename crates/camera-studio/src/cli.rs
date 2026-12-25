//! Command-line interface.
//!
//! Every subcommand drives the same [`AppController`] as the desktop UI, so
//! device handling, the recording lock rules, watermark compositing and file
//! naming behave identically in both front ends. The CLI never modifies the
//! stored settings file; it only reads it as the source of defaults.

use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use camera_app::{
    AppController, CameraFailure, CameraPhase, RecordingPhase, SettingsLoadOutcome, SettingsStore,
    ToastKind,
};
use camera_capture::NokhwaBackend;
use camera_core::{
    Anchor, ContainerFormat, ControlDescriptor, ControlGroup, ControlKind, DeviceId, DeviceInfo,
    FfmpegInfo, OutputSpec, QualityPreset, Settings, SnapshotFormat, VideoCodec, VideoFormat,
    WatermarkSpec,
};
use clap::{Args, Parser, Subcommand, ValueEnum};

const DEVICE_LIST_TIMEOUT: Duration = Duration::from_secs(10);
const OPEN_TIMEOUT: Duration = Duration::from_secs(15);
const FORMAT_TIMEOUT: Duration = Duration::from_secs(15);
const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(10);
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(20);
const RECORD_START_TIMEOUT: Duration = Duration::from_secs(15);
const RECORD_STOP_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(15);
const POLL_INTERVAL: Duration = Duration::from_millis(5);

/// Camera Studio · 摄像头工作站
#[derive(Parser, Debug)]
#[command(
    name = "camera-studio",
    version,
    about = "Camera Studio · 摄像头工作站（不带子命令时启动图形界面）",
    long_about = "Camera Studio 是一款本地优先的单摄像头工作站：实时预览、抓拍、带水印的 FFmpeg 录制。\n不带子命令时启动图形界面；带子命令时以命令行方式运行，不修改已保存的界面设置。"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// 列出摄像头采集设备
    Devices(DevicesArgs),
    /// 查看摄像头能力：格式列表与控制项
    Probe(ProbeArgs),
    /// 抓拍当前画面并保存为 PNG / JPEG
    Snapshot(SnapshotArgs),
    /// 录制视频（MP4 / MKV，H.264 / H.265）
    Record(RecordArgs),
}

#[derive(Args, Debug)]
pub struct DevicesArgs {
    /// 以 JSON 输出
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ProbeArgs {
    /// 设备 ID 或名称（默认第一台设备）
    #[arg(short, long, value_name = "ID")]
    pub device: Option<String>,
    /// 打开后切换到指定格式（WxH 或 WxH@FPS）
    #[arg(long, value_name = "WxH[@FPS]")]
    pub format: Option<String>,
    /// 以 JSON 输出
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct SnapshotArgs {
    /// 设备 ID 或名称（默认第一台设备）
    #[arg(short, long, value_name = "ID")]
    pub device: Option<String>,
    /// 输出文件路径：父目录为输出目录，文件主名为文件名模板，扩展名决定格式
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,
    /// 打开后切换到指定格式（WxH 或 WxH@FPS）
    #[arg(long, value_name = "WxH[@FPS]")]
    pub format: Option<String>,
    #[command(flatten)]
    pub watermark: WatermarkArgs,
    /// 以 JSON 输出结果
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct RecordArgs {
    /// 设备 ID 或名称（默认第一台设备）
    #[arg(short, long, value_name = "ID")]
    pub device: Option<String>,
    /// 输出文件路径：父目录为输出目录，文件主名为文件名模板，扩展名决定容器
    #[arg(short, long, value_name = "PATH")]
    pub output: Option<PathBuf>,
    /// 录制时长（秒）
    #[arg(long, value_name = "SECS", value_parser = parse_positive_secs)]
    pub duration: f64,
    /// 打开后切换到指定格式（WxH 或 WxH@FPS）
    #[arg(long, value_name = "WxH[@FPS]")]
    pub format: Option<String>,
    /// 视频编码器
    #[arg(long, value_enum, value_name = "CODEC")]
    pub codec: Option<CodecArg>,
    /// 封装容器
    #[arg(long, value_enum, value_name = "CONTAINER")]
    pub container: Option<ContainerArg>,
    /// 质量档位
    #[arg(long, value_enum, value_name = "QUALITY")]
    pub quality: Option<QualityArg>,
    #[command(flatten)]
    pub watermark: WatermarkArgs,
    /// 以 JSON 输出录制摘要
    #[arg(long)]
    pub json: bool,
}

#[derive(Args, Debug, Clone)]
pub struct WatermarkArgs {
    /// 启用水印并指定文本；可用占位符：{camera} {date} {time} {datetime}
    #[arg(long, value_name = "TEXT")]
    pub watermark: Option<String>,
    /// 水印位置：top-left|top-center|top-right|middle-left|center|middle-right|bottom-left|bottom-center|bottom-right
    #[arg(long, value_name = "POSITION", value_parser = parse_anchor)]
    pub anchor: Option<Anchor>,
    /// 不绘制半透明底板
    #[arg(long)]
    pub no_plate: bool,
    /// 水印字号（画面宽度百分比，1–8，默认 2.6）
    #[arg(long, value_name = "PERCENT")]
    pub size: Option<f32>,
    /// 水印不透明度（10–100，默认 85）
    #[arg(long, value_name = "PERCENT")]
    pub opacity: Option<f32>,
    /// 水印 Logo 图片（PNG / JPEG）
    #[arg(long, value_name = "PATH")]
    pub logo: Option<PathBuf>,
}

impl WatermarkArgs {
    fn any_modifier(&self) -> bool {
        self.anchor.is_some()
            || self.no_plate
            || self.size.is_some()
            || self.opacity.is_some()
            || self.logo.is_some()
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum CodecArg {
    #[value(name = "h264", alias = "avc")]
    H264,
    #[value(name = "h265", alias = "hevc")]
    H265,
}

impl CodecArg {
    fn to_core(self) -> VideoCodec {
        match self {
            CodecArg::H264 => VideoCodec::H264,
            CodecArg::H265 => VideoCodec::H265,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum ContainerArg {
    Mp4,
    Mkv,
}

impl ContainerArg {
    fn to_core(self) -> ContainerFormat {
        match self {
            ContainerArg::Mp4 => ContainerFormat::Mp4,
            ContainerArg::Mkv => ContainerFormat::Mkv,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub enum QualityArg {
    High,
    Standard,
    Light,
}

impl QualityArg {
    fn to_core(self) -> QualityPreset {
        match self {
            QualityArg::High => QualityPreset::High,
            QualityArg::Standard => QualityPreset::Standard,
            QualityArg::Light => QualityPreset::Light,
        }
    }
}

fn parse_positive_secs(input: &str) -> std::result::Result<f64, String> {
    let value: f64 = input
        .parse()
        .map_err(|_| format!("不是有效的秒数：{input}"))?;
    if !value.is_finite() || value <= 0.0 {
        return Err("录制时长必须大于 0 秒".into());
    }
    if value > 24.0 * 3600.0 {
        return Err("录制时长不能超过 24 小时".into());
    }
    Ok(value)
}

fn parse_anchor(input: &str) -> std::result::Result<Anchor, String> {
    Anchor::parse(input).ok_or_else(|| {
        format!(
            "无效的水印位置“{input}”；可选：top-left|top-center|top-right|middle-left|center|middle-right|bottom-left|bottom-center|bottom-right"
        )
    })
}

/// Executes a CLI subcommand. Errors are reported by `main` on stderr with a
/// non-zero exit code.
pub fn run(command: Commands) -> Result<()> {
    match command {
        Commands::Devices(args) => run_devices(args),
        Commands::Probe(args) => run_probe(args),
        Commands::Snapshot(args) => run_snapshot(args),
        Commands::Record(args) => run_record(args),
    }
}

// ---------------------------------------------------------------------------
// Subcommands
// ---------------------------------------------------------------------------

fn run_devices(args: DevicesArgs) -> Result<()> {
    let mut controller = spawn_controller(load_cli_settings());
    print_startup_warnings(&controller);
    let devices = load_devices(&mut controller)?;
    if args.json {
        println!("{}", serde_json::to_string_pretty(&devices)?);
    } else if devices.is_empty() {
        println!("未发现摄像头。");
    } else {
        for (index, device) in devices.iter().enumerate() {
            println!("{}. {}", index + 1, device.name);
            println!("   ID：{}", device.id);
            println!("   后端：{}", device.backend);
            if let Some(detail) = &device.detail {
                println!("   详情：{detail}");
            }
        }
    }
    shutdown(&mut controller);
    Ok(())
}

fn run_probe(args: ProbeArgs) -> Result<()> {
    let mut controller = spawn_controller(load_cli_settings());
    print_startup_warnings(&controller);
    load_devices(&mut controller)?;
    let device_id = resolve_device(&controller, args.device.as_deref())?;
    let format_request = args
        .format
        .as_deref()
        .map(parse_format_request)
        .transpose()?;
    open_and_configure(&mut controller, &device_id, format_request.as_ref())?;

    let info = controller
        .camera_view()
        .ok_or_else(|| anyhow!("摄像头未处于预览状态"))?
        .info
        .clone();

    if args.json {
        println!("{}", serde_json::to_string_pretty(&info)?);
    } else {
        print_probe(&info, controller.ffmpeg());
    }
    shutdown(&mut controller);
    Ok(())
}

fn run_snapshot(args: SnapshotArgs) -> Result<()> {
    let mut controller = spawn_controller(load_cli_settings());
    print_startup_warnings(&controller);
    let format_request = args
        .format
        .as_deref()
        .map(parse_format_request)
        .transpose()?;
    let device_id = {
        load_devices(&mut controller)?;
        resolve_device(&controller, args.device.as_deref())?
    };

    let mut settings = controller.settings().clone();
    apply_output_override(
        &mut settings.output,
        args.output.as_deref(),
        OutputKind::Snapshot,
        None,
    )?;
    apply_watermark_args(&mut settings.watermark, &args.watermark)?;
    if let Err(err) = controller.update_output(settings.output.clone()) {
        bail!("{err}");
    }
    if let Err(err) = controller.update_watermark(settings.watermark.clone()) {
        bail!("{err}");
    }

    open_and_configure(&mut controller, &device_id, format_request.as_ref())?;
    wait_first_frame(&mut controller)?;

    if let Err(err) = controller.snapshot() {
        bail!("{err}");
    }
    let ok = wait_events(&mut controller, SNAPSHOT_TIMEOUT, |c| {
        c.last_snapshot().is_some() || last_error_toast(c).is_some()
    });
    let Some(path) = controller.last_snapshot().map(Path::to_path_buf) else {
        let reason = last_error_toast(&controller).unwrap_or_else(|| {
            if ok {
                "未生成抓拍文件".into()
            } else {
                "等待抓拍保存超时".into()
            }
        });
        shutdown(&mut controller);
        bail!("{reason}");
    };

    if args.json {
        let value = serde_json::json!({
            "path": path,
            "format": controller.settings().output.snapshot_format,
            "watermark": controller.settings().watermark.enabled,
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        println!("已保存抓拍：{}", path.display());
    }
    shutdown(&mut controller);
    Ok(())
}

fn run_record(args: RecordArgs) -> Result<()> {
    let mut controller = spawn_controller(load_cli_settings());
    print_startup_warnings(&controller);
    let format_request = args
        .format
        .as_deref()
        .map(parse_format_request)
        .transpose()?;
    let device_id = {
        load_devices(&mut controller)?;
        resolve_device(&controller, args.device.as_deref())?
    };

    // Resolve every output preference before touching the camera.
    let explicit_container = args.container.map(ContainerArg::to_core);
    let mut settings = controller.settings().clone();
    if let Some(codec) = args.codec {
        settings.output.video_codec = codec.to_core();
    }
    if let Some(container) = explicit_container {
        settings.output.container = container;
    }
    if let Some(quality) = args.quality {
        settings.output.quality = quality.to_core();
    }
    apply_output_override(
        &mut settings.output,
        args.output.as_deref(),
        OutputKind::Recording,
        explicit_container,
    )?;
    apply_watermark_args(&mut settings.watermark, &args.watermark)?;

    // Fail fast on a missing FFmpeg / codec before opening the camera.
    let codec = settings.output.video_codec;
    match controller.ffmpeg() {
        None => bail!("未找到 FFmpeg，无法录制：请安装 FFmpeg 或设置 CAMERA_STUDIO_FFMPEG"),
        Some(ffmpeg) if !ffmpeg.supports(codec) => bail!(
            "当前 FFmpeg（{}）不支持 {} 编码（libx264 / libx265 均需 FFmpeg 构建时启用）",
            ffmpeg.path.display(),
            codec.label()
        ),
        Some(_) => {}
    }
    if let Err(err) = controller.update_output(settings.output.clone()) {
        bail!("{err}");
    }
    if let Err(err) = controller.update_watermark(settings.watermark.clone()) {
        bail!("{err}");
    }

    open_and_configure(&mut controller, &device_id, format_request.as_ref())?;
    wait_first_frame(&mut controller)?;

    if let Err(err) = controller.start_recording() {
        shutdown(&mut controller);
        bail!("{err}");
    }
    let started = wait_events(&mut controller, RECORD_START_TIMEOUT, |c| {
        matches!(c.recording_phase(), RecordingPhase::Recording { .. })
            || c.recording_phase().is_idle()
    });
    let recording_started_at = match controller.recording_phase() {
        RecordingPhase::Recording { started_at, .. } => *started_at,
        RecordingPhase::Idle => {
            let reason = last_error_toast(&controller).unwrap_or_else(|| "录制启动失败".into());
            shutdown(&mut controller);
            bail!("{reason}");
        }
        _ => {
            shutdown(&mut controller);
            bail!(
                "{}",
                if started {
                    "录制未能启动".to_string()
                } else {
                    "等待录制启动超时".to_string()
                }
            );
        }
    };

    let target = Duration::from_secs_f64(args.duration);
    let stderr = std::io::stderr();
    let interactive = stderr.is_terminal();
    let mut last_progress = Instant::now();
    let mut early_finish: Option<String> = None;
    loop {
        controller.poll();
        match controller.recording_phase() {
            RecordingPhase::Recording { .. } => {}
            RecordingPhase::Idle => {
                early_finish =
                    Some(last_error_toast(&controller).unwrap_or_else(|| "录制意外结束".into()));
                break;
            }
            RecordingPhase::Stopping { .. } => {}
            RecordingPhase::Starting { .. } => {}
        }
        let elapsed = recording_started_at.elapsed();
        if elapsed >= target {
            break;
        }
        if interactive && last_progress.elapsed() >= Duration::from_millis(100) {
            let stats = controller.recording_phase().stats();
            let mut handle = stderr.lock();
            let _ = write!(
                handle,
                "\r录制中 {:>5.1}s / {:.1}s  已写入 {} 帧  丢弃 {} 帧   ",
                elapsed.as_secs_f64(),
                args.duration,
                stats.map(|s| s.frames_written).unwrap_or(0),
                stats.map(|s| s.frames_dropped).unwrap_or(0),
            );
            let _ = handle.flush();
            last_progress = Instant::now();
        }
        std::thread::sleep(POLL_INTERVAL);
    }
    if interactive {
        eprintln!();
    }
    if let Some(reason) = early_finish {
        shutdown(&mut controller);
        bail!("录制提前结束：{reason}");
    }

    if let Err(err) = controller.stop_recording() {
        // The recording may have finished on its own in the meantime; give the
        // finished event a chance to arrive before treating it as an error.
        tracing::debug!(%err, "停止录制请求被拒绝");
    }
    let finished = wait_events(&mut controller, RECORD_STOP_TIMEOUT, |c| {
        c.recording_phase().is_idle()
    });
    if !finished {
        shutdown(&mut controller);
        bail!("等待录制收尾超时；请检查 FFmpeg 是否仍在运行");
    }

    let Some(summary) = controller.last_recording_summary().cloned() else {
        let reason = last_error_toast(&controller).unwrap_or_else(|| "录制失败".into());
        shutdown(&mut controller);
        bail!("{reason}");
    };

    if let Some(warning) = &summary.warning {
        eprintln!("警告：{warning}");
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&summary)?);
    } else {
        println!("录制已保存：{}", summary.final_path.display());
        println!(
            "  规格：{} · {} · {}×{} · {} fps · 时长 {:.2} 秒",
            summary.container.label(),
            summary.codec.label(),
            summary.width,
            summary.height,
            summary.fps,
            summary.duration_secs
        );
        println!(
            "  统计：{} 帧，丢弃 {} 帧，{}",
            summary.frames_written,
            summary.frames_dropped,
            format_bytes(summary.bytes_written)
        );
    }
    shutdown(&mut controller);
    Ok(())
}

// ---------------------------------------------------------------------------
// Settings preparation
// ---------------------------------------------------------------------------

/// Reads the stored preferences without ever writing them back.
fn load_cli_settings() -> Settings {
    let store = SettingsStore::new(camera_app::default_settings_path());
    let mut settings = match store.load() {
        SettingsLoadOutcome::Loaded(settings) => settings.normalized(),
        SettingsLoadOutcome::Missing => Settings::default(),
        SettingsLoadOutcome::Recovered {
            settings,
            backup_path,
            error,
        } => {
            match backup_path {
                Some(path) => {
                    eprintln!("提示：{error}，已备份为 {} 并恢复默认设置", path.display())
                }
                None => eprintln!("提示：{error}，已恢复默认设置"),
            }
            settings.normalized()
        }
        SettingsLoadOutcome::ReadFailed { error } => {
            eprintln!("提示：{error}，本次使用默认设置");
            Settings::default()
        }
    };
    if settings.output.output_dir.as_os_str().is_empty() {
        settings.output.output_dir = camera_app::default_output_dir();
    }
    settings.normalized()
}

fn spawn_controller(settings: Settings) -> AppController {
    let backend = Arc::new(NokhwaBackend::new());
    let ffmpeg = camera_media::probe_ffmpeg();
    AppController::with_memory_settings(backend, settings, ffmpeg)
}

fn print_startup_warnings(controller: &AppController) {
    for toast in controller.toasts() {
        if matches!(toast.kind, ToastKind::Warning | ToastKind::Error) {
            eprintln!("提示：{}", toast.message);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputKind {
    Snapshot,
    Recording,
}

/// Applies `-o PATH`: the parent directory becomes the output directory, the
/// file stem becomes the name template and the extension selects the format.
fn apply_output_override(
    output: &mut OutputSpec,
    path: Option<&Path>,
    kind: OutputKind,
    explicit_container: Option<ContainerFormat>,
) -> Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    // An existing directory means "use my naming template in this folder".
    if path.is_dir() {
        output.output_dir = path.to_path_buf();
        return Ok(());
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| anyhow!("无效的输出路径：{}", path.display()))?;
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    let (stem, recognised) = match &extension {
        Some(ext) => {
            let suffix = format!(".{ext}");
            let stem = file_name
                .strip_suffix(&suffix)
                .or_else(|| {
                    // Case-insensitive match on the extension (e.g. `.PNG`).
                    let lower = file_name.to_ascii_lowercase();
                    lower
                        .strip_suffix(&suffix)
                        .map(|_| &file_name[..file_name.len() - suffix.len()])
                })
                .unwrap_or(file_name);
            (stem.to_string(), true)
        }
        None => (file_name.to_string(), false),
    };

    match kind {
        OutputKind::Snapshot => {
            if recognised {
                match extension.as_deref() {
                    Some("png") => output.snapshot_format = SnapshotFormat::Png,
                    Some("jpg") | Some("jpeg") => output.snapshot_format = SnapshotFormat::Jpeg,
                    Some(other) => bail!(
                        "抓拍仅支持 .png / .jpg / .jpeg 扩展名，收到 .{other}（路径：{}）",
                        path.display()
                    ),
                    None => unreachable!(),
                }
            }
        }
        OutputKind::Recording => {
            if recognised {
                let from_ext = match extension.as_deref() {
                    Some("mp4") => Some(ContainerFormat::Mp4),
                    Some("mkv") => Some(ContainerFormat::Mkv),
                    Some(other) => bail!(
                        "录制仅支持 .mp4 / .mkv 扩展名，收到 .{other}（路径：{}）",
                        path.display()
                    ),
                    None => unreachable!(),
                };
                if let (Some(ext_container), Some(cli_container)) = (from_ext, explicit_container) {
                    if ext_container != cli_container {
                        bail!(
                            "输出文件扩展名（.{}）与 --container {} 不一致",
                            extension.as_deref().unwrap_or(""),
                            cli_container.label()
                        );
                    }
                }
                if let Some(container) = from_ext {
                    output.container = container;
                    // Keep the extension consistent with the resolved container
                    // (both are driven by the extension here).
                }
            }
        }
    }

    if stem.trim().is_empty() {
        bail!("输出文件名不能为空：{}", path.display());
    }
    output.output_dir = parent;
    output.file_name_template = stem;
    Ok(())
}

/// Applies the watermark flags. Without `--watermark` the watermark is
/// disabled for this run, regardless of what is stored in the settings file.
fn apply_watermark_args(spec: &mut WatermarkSpec, args: &WatermarkArgs) -> Result<()> {
    if args.watermark.is_none() {
        if args.any_modifier() {
            bail!(
                "--anchor / --no-plate / --size / --opacity / --logo 需要与 --watermark 一起使用"
            );
        }
        spec.enabled = false;
        return Ok(());
    }
    let text = args.watermark.clone().unwrap_or_default();
    if text.trim().is_empty() {
        bail!("--watermark 的文本不能为空");
    }
    if let Some(size) = args.size {
        if !(1.0..=8.0).contains(&size) {
            bail!("--size 必须在 1–8 之间（画面宽度百分比）");
        }
        spec.size_pct = size;
    }
    if let Some(opacity) = args.opacity {
        if !(10.0..=100.0).contains(&opacity) {
            bail!("--opacity 必须在 10–100 之间（百分比）");
        }
        spec.opacity = opacity / 100.0;
    }
    if let Some(logo) = &args.logo {
        if !logo.is_file() {
            bail!("水印 Logo 文件不存在：{}", logo.display());
        }
        camera_media::load_logo_image(logo).map_err(|err| anyhow!("{err}"))?;
        spec.image_path = Some(logo.clone());
    }
    if let Some(anchor) = args.anchor {
        spec.anchor = anchor;
    }
    if args.no_plate {
        spec.plate = false;
    }
    spec.text = text;
    *spec = spec.normalized();
    // `normalized()` disables a watermark with empty text and no logo; the
    // text was validated as non-empty above, so re-assert the user's intent.
    spec.enabled = true;
    Ok(())
}

// ---------------------------------------------------------------------------
// Controller driving helpers
// ---------------------------------------------------------------------------

fn wait_events(
    controller: &mut AppController,
    timeout: Duration,
    mut condition: impl FnMut(&AppController) -> bool,
) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        controller.poll();
        if condition(controller) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            controller.poll();
            return condition(controller);
        }
        std::thread::sleep(POLL_INTERVAL.min(deadline - now));
    }
}

fn last_error_toast(controller: &AppController) -> Option<String> {
    controller
        .toasts()
        .iter()
        .rev()
        .find(|toast| toast.kind == ToastKind::Error)
        .map(|toast| toast.message.clone())
}

fn load_devices(controller: &mut AppController) -> Result<Vec<DeviceInfo>> {
    if let Err(err) = controller.refresh_devices() {
        bail!("{err}");
    }
    let loaded = wait_events(controller, DEVICE_LIST_TIMEOUT, |c| {
        c.devices_loaded_once() && !c.devices_loading()
    });
    if !loaded {
        bail!("读取摄像头列表超时");
    }
    let devices = controller.devices().to_vec();
    if devices.is_empty() {
        if let Some(message) = last_error_toast(controller) {
            bail!("{message}");
        }
    }
    Ok(devices)
}

fn resolve_device(controller: &AppController, requested: Option<&str>) -> Result<DeviceId> {
    let devices = controller.devices();
    let Some(requested) = requested else {
        return devices
            .first()
            .map(|device| device.id.clone())
            .ok_or_else(|| anyhow!("未发现摄像头。请确认摄像头已连接，并检查系统相机权限后重试"));
    };
    if let Some(device) = devices.iter().find(|d| d.id.as_str() == requested) {
        return Ok(device.id.clone());
    }
    if let Some(device) = devices.iter().find(|d| d.name == requested) {
        return Ok(device.id.clone());
    }
    let available = if devices.is_empty() {
        "（无）".to_string()
    } else {
        devices
            .iter()
            .map(|d| format!("{} ({})", d.id, d.name))
            .collect::<Vec<_>>()
            .join("、")
    };
    bail!("未找到设备“{requested}”；可用设备：{available}")
}

fn open_and_configure(
    controller: &mut AppController,
    device_id: &DeviceId,
    format: Option<&FormatRequest>,
) -> Result<()> {
    if let Err(err) = controller.open_device(device_id) {
        bail!("{err}");
    }
    let settled = wait_events(controller, OPEN_TIMEOUT, |c| {
        c.camera_phase().is_streaming() || matches!(c.camera_phase(), CameraPhase::Closed)
    });
    if let Some(failure) = controller.camera_error() {
        bail!("{}", describe_camera_failure(failure));
    }
    if !settled {
        bail!("打开摄像头超时");
    }
    let Some(request) = format else {
        return Ok(());
    };
    let view = controller
        .camera_view()
        .ok_or_else(|| anyhow!("摄像头未处于预览状态"))?;
    let target = resolve_format(&view.info.capabilities.formats, request)?;
    if view.format == target {
        return Ok(());
    }
    if let Err(err) = controller.set_format(&target) {
        bail!("{err}");
    }
    let settled = wait_events(controller, FORMAT_TIMEOUT, |c| {
        !c.camera_phase().is_switching_format()
    });
    if let Some(failure) = controller.camera_error() {
        bail!("{}", describe_camera_failure(failure));
    }
    if !settled {
        bail!("切换格式超时");
    }
    match controller.camera_view() {
        Some(view) if view.format == target => Ok(()),
        Some(view) => bail!(
            "无法切换到 {}；当前格式为 {}",
            target.label(),
            view.format.label()
        ),
        None => bail!(
            "{}",
            last_error_toast(controller).unwrap_or_else(|| "切换格式失败".into())
        ),
    }
}

fn wait_first_frame(controller: &mut AppController) -> Result<()> {
    let ready = wait_events(controller, FIRST_FRAME_TIMEOUT, |c| {
        c.preview_slot().latest().is_some() && c.camera_phase().is_streaming()
    });
    if !ready {
        bail!(
            "{}",
            last_error_toast(controller).unwrap_or_else(|| {
                "等待第一帧画面超时：摄像头未输出画面，请检查设备是否被占用".into()
            })
        );
    }
    Ok(())
}

fn shutdown(controller: &mut AppController) {
    let report = controller.shutdown_blocking(SHUTDOWN_TIMEOUT);
    if report.timed_out {
        eprintln!("提示：关闭时等待后台任务超时，部分资源可能未及时释放");
    }
}

fn describe_camera_failure(failure: &CameraFailure) -> String {
    let mut message = format!("无法打开摄像头：{}", failure.error);
    if let Some(hint) = failure.error.hint() {
        message.push_str(&format!("\n提示：{hint}"));
    }
    message
}

// ---------------------------------------------------------------------------
// Format selection
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct FormatRequest {
    width: u32,
    height: u32,
    fps: Option<u32>,
}

impl FormatRequest {
    fn describe(&self) -> String {
        match self.fps {
            Some(fps) => format!("{}x{}@{}", self.width, self.height, fps),
            None => format!("{}x{}", self.width, self.height),
        }
    }
}

fn parse_format_request(input: &str) -> Result<FormatRequest> {
    let normalised = input.trim().to_ascii_lowercase().replace(['×', '*'], "x");
    let (resolution, fps) = match normalised.split_once('@') {
        Some((resolution, fps)) => (resolution, Some(fps)),
        None => (normalised.as_str(), None),
    };
    let (width, height) = resolution
        .split_once('x')
        .ok_or_else(|| anyhow!("格式应为 WxH 或 WxH@FPS（例如 1920x1080@30），收到“{input}”"))?;
    let width: u32 = width
        .trim()
        .parse()
        .with_context(|| format!("无效的宽度：{input}"))?;
    let height: u32 = height
        .trim()
        .parse()
        .with_context(|| format!("无效的高度：{input}"))?;
    let fps = match fps {
        Some(raw) => {
            let fps: u32 = raw
                .trim()
                .parse()
                .with_context(|| format!("无效的帧率：{input}"))?;
            if fps == 0 {
                bail!("帧率必须大于 0：{input}");
            }
            Some(fps)
        }
        None => None,
    };
    if width == 0 || height == 0 {
        bail!("分辨率必须大于 0：{input}");
    }
    Ok(FormatRequest { width, height, fps })
}

fn resolve_format(formats: &[VideoFormat], request: &FormatRequest) -> Result<VideoFormat> {
    let resolution_matches: Vec<&VideoFormat> = formats
        .iter()
        .filter(|f| f.width == request.width && f.height == request.height)
        .collect();
    if resolution_matches.is_empty() {
        let mut available: Vec<String> = formats
            .iter()
            .map(|f| f.resolution_label())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect();
        available.sort_by_key(|label| {
            formats
                .iter()
                .find(|f| &f.resolution_label() == label)
                .map(|f| std::cmp::Reverse(f.pixels()))
                .unwrap_or(std::cmp::Reverse(0))
        });
        bail!(
            "设备不支持分辨率 {}×{}；可用分辨率：{}",
            request.width,
            request.height,
            if available.is_empty() {
                "（无）".to_string()
            } else {
                available.join("、")
            }
        );
    }
    let candidates: Vec<&VideoFormat> = match request.fps {
        Some(fps) => resolution_matches
            .iter()
            .copied()
            .filter(|f| f.fps == fps)
            .collect(),
        None => resolution_matches.clone(),
    };
    if candidates.is_empty() {
        let mut available: Vec<u32> = resolution_matches.iter().map(|f| f.fps).collect();
        available.sort_unstable_by(|a, b| b.cmp(a));
        available.dedup();
        bail!(
            "分辨率 {}×{} 不支持 {} fps；可用帧率：{}",
            request.width,
            request.height,
            request.fps.unwrap_or(0),
            available
                .iter()
                .map(|fps| fps.to_string())
                .collect::<Vec<_>>()
                .join("、")
        );
    }
    candidates
        .into_iter()
        .min_by(|a, b| {
            a.pixel_format
                .preference_rank()
                .cmp(&b.pixel_format.preference_rank())
                .then_with(|| b.fps.cmp(&a.fps))
        })
        .cloned()
        .ok_or_else(|| anyhow!("没有可用格式：{}", request.describe()))
}

// ---------------------------------------------------------------------------
// Human-readable output
// ---------------------------------------------------------------------------

fn print_probe(info: &camera_core::CameraInfo, ffmpeg: Option<&FfmpegInfo>) {
    println!("设备：{}", info.device.name);
    println!("  ID：{}", info.device.id);
    println!("  后端：{}", info.device.backend);
    if let Some(detail) = &info.device.detail {
        println!("  详情：{detail}");
    }
    println!("当前格式：{}", info.format.label());
    match ffmpeg {
        Some(ffmpeg) => println!(
            "FFmpeg：{}（{}；可用编码：{}）",
            ffmpeg.version,
            ffmpeg.path.display(),
            if ffmpeg.codecs.is_empty() {
                "无".to_string()
            } else {
                ffmpeg
                    .codecs
                    .iter()
                    .map(|codec| codec.label())
                    .collect::<Vec<_>>()
                    .join(" / ")
            }
        ),
        None => println!("FFmpeg：未找到（录制不可用）"),
    }

    let formats = &info.capabilities.formats;
    println!("\n可用格式（{}）：", formats.len());
    for format in formats {
        let marker = if *format == info.format { "*" } else { " " };
        println!(
            " {marker} {:<10} {:>3} fps  {}",
            format.resolution_label(),
            format.fps,
            format.pixel_format.label()
        );
    }

    let controls = &info.capabilities.controls;
    println!("\n控制项（{}）：", controls.len());
    let mut groups: Vec<ControlGroup> = controls.iter().map(|c| c.group).collect();
    groups.sort_by_key(|g| g.order());
    groups.dedup();
    if groups.is_empty() {
        println!("  （此摄像头没有可调节的控制项）");
    }
    for group in groups {
        println!("  [{}]", group.label());
        for control in controls.iter().filter(|c| c.group == group) {
            println!("    {}  —  {}", control.label, describe_control(control));
        }
    }
}

fn describe_control(control: &ControlDescriptor) -> String {
    let mut parts: Vec<String> = Vec::new();
    match &control.kind {
        ControlKind::Toggle { value } => {
            parts.push(format!("开关 · 当前：{}", if *value { "开" } else { "关" }));
        }
        ControlKind::Slider {
            value,
            min,
            max,
            step,
            unit,
            ..
        } => {
            let unit_suffix = if unit.is_empty() {
                String::new()
            } else {
                format!(" {unit}")
            };
            parts.push(format!(
                "滑杆 · 当前：{value}{unit_suffix} · 范围 {min}–{max} · 步进 {}",
                step.max(&1)
            ));
        }
        ControlKind::Choice { value, options, .. } => {
            let current = options
                .iter()
                .find(|o| o.value == *value)
                .map(|o| o.label.clone())
                .unwrap_or_else(|| value.to_string());
            let all = options
                .iter()
                .map(|o| format!("{}={}", o.value, o.label))
                .collect::<Vec<_>>()
                .join(" / ");
            parts.push(format!("枚举 · 当前：{current} · 选项：[{all}]"));
        }
    }
    if control.inactive {
        parts.push("当前自动模式下不可用".into());
    }
    if control.read_only {
        parts.push("只读".into());
    }
    parts.push(format!("驱动名：{}", control.raw_name));
    parts.push(format!("ID：{}", control.id));
    parts.join(" · ")
}

fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use camera_core::PixelFormat;

    #[test]
    fn parses_format_requests() {
        let req = parse_format_request("1920x1080@30").unwrap();
        assert_eq!((req.width, req.height, req.fps), (1920, 1080, Some(30)));
        let req = parse_format_request("1280×720").unwrap();
        assert_eq!((req.width, req.height, req.fps), (1280, 720, None));
        assert!(parse_format_request("1280").is_err());
        assert!(parse_format_request("1280x720@0").is_err());
        assert!(parse_format_request("0x720").is_err());
    }

    #[test]
    fn resolves_formats_by_priority_and_fps() {
        let formats = vec![
            VideoFormat::new(PixelFormat::Yuyv, 1280, 720, 30),
            VideoFormat::new(PixelFormat::Mjpeg, 1920, 1080, 30),
            VideoFormat::new(PixelFormat::Mjpeg, 1280, 720, 30),
            VideoFormat::new(PixelFormat::Mjpeg, 1280, 720, 15),
        ];
        let req = parse_format_request("1280x720").unwrap();
        let chosen = resolve_format(&formats, &req).unwrap();
        assert_eq!(chosen, VideoFormat::new(PixelFormat::Mjpeg, 1280, 720, 30));
        let req = parse_format_request("1280x720@15").unwrap();
        let chosen = resolve_format(&formats, &req).unwrap();
        assert_eq!(chosen, VideoFormat::new(PixelFormat::Mjpeg, 1280, 720, 15));
        let req = parse_format_request("1280x720@60").unwrap();
        let err = resolve_format(&formats, &req).unwrap_err().to_string();
        assert!(err.contains("可用帧率：30、15"), "{err}");
        let req = parse_format_request("640x480").unwrap();
        assert!(resolve_format(&formats, &req).is_err());
    }

    #[test]
    fn output_override_splits_dir_stem_and_extension() {
        let mut output = OutputSpec::default();
        apply_output_override(
            &mut output,
            Some(Path::new("/tmp/clips/cam_{camera}.mkv")),
            OutputKind::Recording,
            None,
        )
        .unwrap();
        assert_eq!(output.output_dir, PathBuf::from("/tmp/clips"));
        assert_eq!(output.file_name_template, "cam_{camera}");
        assert_eq!(output.container, ContainerFormat::Mkv);

        let mut output = OutputSpec::default();
        apply_output_override(
            &mut output,
            Some(Path::new("shot.JPG")),
            OutputKind::Snapshot,
            None,
        )
        .unwrap();
        assert_eq!(output.output_dir, PathBuf::from("."));
        assert_eq!(output.file_name_template, "shot");
        assert_eq!(output.snapshot_format, SnapshotFormat::Jpeg);

        let mut output = OutputSpec::default();
        let err = apply_output_override(
            &mut output,
            Some(Path::new("/tmp/x.avi")),
            OutputKind::Recording,
            None,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains(".mp4"), "{err}");

        let mut output = OutputSpec {
            container: ContainerFormat::Mkv,
            ..OutputSpec::default()
        };
        let err = apply_output_override(
            &mut output,
            Some(Path::new("/tmp/x.mp4")),
            OutputKind::Recording,
            Some(ContainerFormat::Mkv),
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("不一致"), "{err}");
    }

    #[test]
    fn watermark_flags_require_text() {
        let mut spec = WatermarkSpec::default();
        let args = WatermarkArgs {
            watermark: None,
            anchor: None,
            no_plate: false,
            size: None,
            opacity: None,
            logo: None,
        };
        apply_watermark_args(&mut spec, &args).unwrap();
        assert!(!spec.enabled);

        let args = WatermarkArgs {
            watermark: None,
            anchor: Some(Anchor::TopLeft),
            no_plate: false,
            size: None,
            opacity: None,
            logo: None,
        };
        assert!(apply_watermark_args(&mut spec, &args).is_err());

        let args = WatermarkArgs {
            watermark: Some("CAM {camera}".into()),
            anchor: Some(Anchor::TopLeft),
            no_plate: true,
            size: Some(4.0),
            opacity: Some(50.0),
            logo: None,
        };
        apply_watermark_args(&mut spec, &args).unwrap();
        assert!(spec.enabled);
        assert_eq!(spec.anchor, Anchor::TopLeft);
        assert!(!spec.plate);
        assert_eq!(spec.size_pct, 4.0);
        assert!((spec.opacity - 0.5).abs() < 1e-6);
    }
}
