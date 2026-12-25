//! Media worker: watermark compositing, preview publication, snapshots and
//! recorder lifecycle.
//!
//! Every frame goes through the compositor first, so the preview, snapshots
//! and recordings all share the exact same pixels. Recording submits frames
//! without blocking; if FFmpeg falls behind, frames are dropped and counted by
//! [`camera_media::Recorder`].

use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use camera_core::{
    FfmpegInfo, Frame, OutputSpec, RecordingSpec, RecordingSummary, VideoFormat, WatermarkSpec,
};
use camera_media::{
    expand_file_name_template, reserve_recording_paths, save_snapshot_atomic, MediaError,
    OverlayCompositor, Recorder, RecorderEvent, RecorderNotify,
};
use chrono::Local;
use crossbeam_channel::{bounded, unbounded, Receiver, RecvError, RecvTimeoutError, Sender};

use crate::events::{AppEvent, EventBus, MediaCommand, PreviewMailbox};

/// How long the media worker waits for FFmpeg on shutdown before giving up.
const SHUTDOWN_RECORDING_WAIT: Duration = Duration::from_secs(10);
/// Media errors (e.g. compositor failures) are reported at most this often.
const MEDIA_ERROR_THROTTLE: Duration = Duration::from_secs(5);

/// Spawns the media worker thread.
pub fn spawn_media_worker(
    commands: Receiver<MediaCommand>,
    frames: Receiver<Arc<Frame>>,
    bus: EventBus,
    preview: PreviewMailbox,
    ffmpeg: Option<FfmpegInfo>,
    initial_watermark: WatermarkSpec,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("camera-media".into())
        .spawn(move || {
            // The worker keeps `finished_tx` for its whole life, so the
            // receiver below never disconnects while the worker is running.
            // Each recorder closure receives a clone.
            let (finished_tx, finished_rx) = unbounded::<Result<RecordingSummary, MediaError>>();
            let worker = MediaWorker {
                bus,
                preview,
                ffmpeg,
                compositor: OverlayCompositor::new(initial_watermark, ""),
                latest: None,
                latest_raw: None,
                active: None,
                finished_tx,
                last_media_error: None,
                frame_keepalive: None,
            };
            worker.run(commands, frames, finished_rx);
        })
        .expect("failed to spawn camera-media thread")
}

struct ActiveRecording {
    recorder: Recorder,
    stopping: bool,
}

enum Incoming {
    Command(Result<MediaCommand, RecvError>),
    Frame(Result<Arc<Frame>, RecvError>),
    Finished(Result<Result<RecordingSummary, MediaError>, RecvError>),
}

struct MediaWorker {
    bus: EventBus,
    preview: PreviewMailbox,
    ffmpeg: Option<FfmpegInfo>,
    compositor: OverlayCompositor,
    /// Latest composited frame (preview source and snapshot source).
    latest: Option<Arc<Frame>>,
    /// Latest raw frame, kept so a watermark change can be applied
    /// immediately without waiting for the next camera frame.
    latest_raw: Option<Arc<Frame>>,
    active: Option<ActiveRecording>,
    /// Cloned into each recorder's notification closure.
    finished_tx: Sender<Result<RecordingSummary, MediaError>>,
    last_media_error: Option<Instant>,
    /// Keeps the replacement "never ready" frame receiver alive after the
    /// capture channel has been closed.
    frame_keepalive: Option<Sender<Arc<Frame>>>,
}

impl MediaWorker {
    fn run(
        mut self,
        commands: Receiver<MediaCommand>,
        mut frames: Receiver<Arc<Frame>>,
        finished_rx: Receiver<Result<RecordingSummary, MediaError>>,
    ) {
        loop {
            // The compiler cannot prove `frames` is always valid after a
            // disconnect, so the receive arms are kept in a helper select.
            let incoming = crossbeam_channel::select! {
                recv(commands) -> msg => Incoming::Command(msg),
                recv(finished_rx) -> msg => Incoming::Finished(msg),
                recv(frames) -> msg => Incoming::Frame(msg),
            };

            match incoming {
                Incoming::Command(Ok(MediaCommand::Shutdown)) | Incoming::Command(Err(_)) => {
                    self.finish_on_shutdown(&finished_rx);
                    break;
                }
                Incoming::Command(Ok(command)) => self.handle_command(command),
                Incoming::Finished(Ok(result)) => self.finish_recording(result),
                Incoming::Finished(Err(_)) => {
                    // Unreachable while `self.finished_tx` is alive, but avoid
                    // busy-looping if it ever happens: finish what is active.
                    if let Some(active) = self.active.take() {
                        let mut active = active;
                        if !active.recorder.input_closed() {
                            active.recorder.close_input();
                        }
                        if active.recorder.join().is_ok() {
                            self.bus.emit(AppEvent::RecordingFinished(Err(
                                MediaError::RecorderThread("录制结果通道已断开".into()),
                            )));
                        }
                    }
                    break;
                }
                Incoming::Frame(Ok(frame)) => self.process_frame(frame),
                Incoming::Frame(Err(_)) => {
                    // The capture side is gone. Swap in a receiver that never
                    // becomes ready (its sender is kept alive in `self`) so the
                    // worker can still serve snapshots and finalize recordings.
                    let (tx, rx) = bounded::<Arc<Frame>>(0);
                    self.frame_keepalive = Some(tx);
                    frames = rx;
                }
            }
        }
    }

    fn handle_command(&mut self, command: MediaCommand) {
        match command {
            MediaCommand::SetWatermark { spec, camera_name } => {
                self.compositor.set_camera_name(camera_name);
                match self.compositor.set_spec(spec) {
                    Ok(()) => {
                        // Re-composite the frame already on screen so the
                        // preview (and an immediate snapshot) reflect the new
                        // watermark even if the camera is between frames.
                        if let Some(raw) = self.latest_raw.clone() {
                            let composed = self.composited(&raw);
                            self.publish_composed(composed);
                        }
                    }
                    Err(err) => {
                        self.bus
                            .emit(AppEvent::WatermarkApplyFailed(err.to_string()));
                    }
                }
            }
            MediaCommand::StartRecording {
                camera_name,
                format,
                output,
            } => {
                if let Err(err) = self.start_recording(camera_name, format, output) {
                    self.bus
                        .emit(AppEvent::RecordingStartFailed(err.to_string()));
                }
            }
            MediaCommand::StopRecording => {
                if let Some(active) = self.active.as_mut() {
                    if !active.stopping {
                        active.stopping = true;
                        // Closing stdin lets FFmpeg flush and finalize; the
                        // writer thread reports Finished afterwards.
                        active.recorder.close_input();
                    }
                }
            }
            MediaCommand::Snapshot {
                camera_name,
                output,
            } => self.handle_snapshot(camera_name, output),
            MediaCommand::ClearFrame => {
                self.latest = None;
                self.latest_raw = None;
                self.preview.clear();
            }
            MediaCommand::Shutdown => {}
        }
    }

    fn start_recording(
        &mut self,
        camera_name: String,
        format: VideoFormat,
        output: OutputSpec,
    ) -> Result<(), MediaError> {
        if self.active.is_some() {
            return Err(MediaError::FfmpegStart("已有录制正在进行".into()));
        }
        let Some(ffmpeg) = self.ffmpeg.as_ref() else {
            return Err(MediaError::FfmpegUnavailable(
                "未找到 FFmpeg，请安装 FFmpeg 或设置 CAMERA_STUDIO_FFMPEG".into(),
            ));
        };
        if !ffmpeg.supports(output.video_codec) {
            return Err(MediaError::FfmpegUnavailable(format!(
                "当前 FFmpeg 不支持 {} 编码",
                output.video_codec.label()
            )));
        }
        if format.width == 0 || format.height == 0 || format.fps == 0 {
            return Err(MediaError::FfmpegStart(format!(
                "无效的画面格式：{}",
                format.label()
            )));
        }

        let output = output.normalized();
        let now = Local::now();
        let stem = expand_file_name_template(&output.file_name_template, &camera_name, &now);
        // Reserves `{final}.part` atomically and picks the next free suffix.
        let paths =
            reserve_recording_paths(&output.output_dir, &stem, output.container.extension())?;

        let spec = RecordingSpec {
            final_path: paths.final_path.clone(),
            temp_path: paths.temp_path.clone(),
            container: output.container,
            codec: output.video_codec,
            quality: output.quality,
            width: format.width,
            height: format.height,
            fps: format.fps,
        };

        let bus = self.bus.clone();
        let finished_tx = self.finished_tx.clone();
        let notify: RecorderNotify = Box::new(move |event| match event {
            RecorderEvent::Progress(stats) => bus.emit(AppEvent::RecordingProgress(stats)),
            RecorderEvent::Finished(result) => {
                let _ = finished_tx.send(result);
            }
        });

        let recorder = Recorder::start(spec, &ffmpeg.path, notify)?;
        self.active = Some(ActiveRecording {
            recorder,
            stopping: false,
        });
        self.bus.emit(AppEvent::RecordingStarted {
            path: paths.final_path,
            temp_path: paths.temp_path,
        });
        Ok(())
    }

    fn finish_recording(&mut self, result: Result<RecordingSummary, MediaError>) {
        let Some(mut active) = self.active.take() else {
            return;
        };
        if !active.recorder.input_closed() {
            active.recorder.close_input();
        }
        let join_result = active.recorder.join();
        let final_result = match (result, join_result) {
            (Ok(summary), Ok(())) => Ok(summary),
            (Ok(_), Err(err)) => Err(err),
            (Err(err), _) => Err(err),
        };
        self.bus.emit(AppEvent::RecordingFinished(final_result));
    }

    /// Last-resort cleanup when the worker is told to shut down: finalize any
    /// still-active recording (bounded wait) so no `.part` file is left behind.
    fn finish_on_shutdown(&mut self, finished_rx: &Receiver<Result<RecordingSummary, MediaError>>) {
        let Some(mut active) = self.active.take() else {
            return;
        };
        if !active.recorder.input_closed() {
            active.recorder.close_input();
        }
        match finished_rx.recv_timeout(SHUTDOWN_RECORDING_WAIT) {
            Ok(result) => {
                let join_result = active.recorder.join();
                let final_result = match (result, join_result) {
                    (Ok(summary), Ok(())) => Ok(summary),
                    (Ok(_), Err(err)) => Err(err),
                    (Err(err), _) => Err(err),
                };
                self.bus.emit(AppEvent::RecordingFinished(final_result));
            }
            Err(RecvTimeoutError::Timeout) => {
                tracing::warn!("关闭时等待 FFmpeg 收尾超时，录制线程将随进程退出");
                drop(active);
            }
            Err(RecvTimeoutError::Disconnected) => {
                tracing::warn!("录制结果通道已断开，无法确认录制收尾");
                drop(active);
            }
        }
    }

    fn handle_snapshot(&mut self, camera_name: String, output: OutputSpec) {
        let Some(frame) = self.latest.clone() else {
            self.bus.emit(AppEvent::SnapshotFailed(
                "画面尚未就绪：请先打开摄像头并等待第一帧到达".into(),
            ));
            return;
        };
        let output = output.normalized();
        let stem =
            expand_file_name_template(&output.file_name_template, &camera_name, &Local::now());
        match save_snapshot_atomic(
            &frame,
            &output.output_dir,
            &stem,
            output.snapshot_format,
            output.jpeg_quality,
        ) {
            Ok(path) => self.bus.emit(AppEvent::SnapshotSaved { path }),
            Err(err) => self.bus.emit(AppEvent::SnapshotFailed(err.to_string())),
        }
    }

    fn composited(&mut self, frame: &Arc<Frame>) -> Arc<Frame> {
        let now = Local::now();
        match self.compositor.process(frame, &now) {
            Ok(composed) => composed,
            Err(err) => {
                self.report_media_error(format!("水印合成失败：{err}"));
                Arc::clone(frame)
            }
        }
    }

    fn publish_composed(&mut self, composed: Arc<Frame>) {
        self.latest = Some(composed.clone());
        self.preview.publish(composed);
        // Wake the UI so it can pick up the new preview frame promptly.
        self.bus.wake();
    }

    fn process_frame(&mut self, frame: Arc<Frame>) {
        self.latest_raw = Some(frame.clone());
        let composed = self.composited(&frame);
        self.publish_composed(composed.clone());

        if let Some(active) = self.active.as_ref() {
            if !active.stopping {
                let _ = active.recorder.try_submit(composed);
            }
        }
    }

    fn report_media_error(&mut self, message: String) {
        let now = Instant::now();
        let report = self
            .last_media_error
            .is_none_or(|last| now.duration_since(last) >= MEDIA_ERROR_THROTTLE);
        if report {
            self.last_media_error = Some(now);
            self.bus.emit(AppEvent::MediaError(message));
        } else {
            tracing::debug!(%message, "水印合成错误（已节流）");
        }
    }
}
