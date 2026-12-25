//! End-to-end tests of the application layer against a fake camera backend.
//!
//! Recording tests exercise the real FFmpeg binary when it is installed and
//! skip (with a printed note) otherwise.

mod common;

use std::time::{Duration, Instant};

use camera_app::{
    AppController, CameraPhase, RecordingPhase, SettingsLoadOutcome, SettingsStore, ToastKind,
};
use camera_core::{
    Anchor, ContainerFormat, ControlValue, CoreError, FfmpegInfo, QualityPreset, SnapshotFormat,
    VideoCodec, VideoFormat, WatermarkSpec,
};
use camera_media::probe_ffmpeg;
use common::*;

fn ffmpeg_or_skip() -> Option<FfmpegInfo> {
    let ffmpeg = probe_ffmpeg();
    if ffmpeg.is_none() {
        eprintln!("跳过：系统未找到 FFmpeg 或 ffprobe 依赖缺失");
    }
    ffmpeg
}

fn control_value(controller: &AppController, id: &str) -> ControlValue {
    controller
        .camera_view()
        .expect("camera view")
        .controls
        .iter()
        .find(|control| control.id == id)
        .unwrap_or_else(|| panic!("missing control {id}"))
        .kind
        .value()
}

fn is_control_inactive(controller: &AppController, id: &str) -> bool {
    controller
        .camera_view()
        .expect("camera view")
        .controls
        .iter()
        .find(|control| control.id == id)
        .map(|control| control.inactive)
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// 1. Discovery, opening, switching and closing
// ---------------------------------------------------------------------------

#[test]
fn discovery_open_close_and_device_switch() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);

    assert!(controller.devices().is_empty());
    controller.refresh_devices().unwrap();
    assert!(controller.devices_loading());
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.devices_loaded_once() && !c.devices_loading()
    }));
    assert_eq!(controller.devices().len(), 2);
    assert_eq!(controller.selected_device(), Some(&backend.device_id(0)));
    assert_eq!(
        controller.settings().last_device_id.as_deref(),
        Some("fake:0")
    );

    // Selecting while closed only changes the selection.
    let second = backend.device_id(1);
    controller.select_device(&second).unwrap();
    assert_eq!(controller.selected_device(), Some(&second));
    assert!(matches!(controller.camera_phase(), CameraPhase::Closed));
    assert!(controller
        .select_device(&camera_core::DeviceId::new("fake:404"))
        .is_err());

    controller.open_device(&second).unwrap();
    assert!(matches!(
        controller.camera_phase(),
        CameraPhase::Opening { .. }
    ));
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming()
    }));
    let view = controller.camera_view().unwrap();
    assert_eq!(view.info.device.id, second);
    assert_eq!(view.format, hd_format());
    assert_eq!(view.info.capabilities.formats, default_formats());
    assert_eq!(view.controls.len(), 5);
    assert_eq!(view.controls[0].label, "亮度");
    assert_eq!(controller.selected_device(), Some(&second));

    // Frames flow into the preview mailbox.
    let mut frame = None;
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        if frame.is_none() {
            frame = c.preview_slot().take();
        }
        frame.is_some()
    }));
    let frame = frame.unwrap();
    assert_eq!((frame.width, frame.height), (640, 360));
    assert_eq!(frame.pixels.len(), 640 * 360 * 4);

    // Selecting another device while streaming switches immediately.
    let first = backend.device_id(0);
    controller.select_device(&first).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.camera_phase(), CameraPhase::Streaming(view) if view.info.device.id == first)
    }));
    assert_eq!(controller.selected_device(), Some(&first));
    // The previous session must be released.
    assert!(wait_until(&mut controller, Duration::from_secs(3), |_| {
        backend.sessions_closed() >= 1
    }));
    assert_eq!(backend.open_calls(), vec![second.clone(), first.clone()]);

    // Selecting the already-open device is a no-op.
    controller.select_device(&first).unwrap();
    assert_eq!(backend.open_calls().len(), 2);

    // Manual close releases the device and clears the preview.
    let closed_before = backend.sessions_closed();
    controller.close_camera().unwrap();
    assert!(controller.is_closing_camera());
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.camera_phase(), CameraPhase::Closed) && !c.is_closing_camera()
    }));
    assert!(wait_until(&mut controller, Duration::from_secs(3), |_| {
        backend.sessions_closed() == closed_before + 1
    }));
    controller.poll();
    assert!(controller.take_preview().is_none());

    // Closing again is harmless.
    controller.close_camera().unwrap();
    let report = controller.shutdown_blocking(Duration::from_secs(5));
    assert!(report.clean && !report.timed_out);
}

#[test]
fn open_failure_and_retry() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);
    controller.refresh_devices().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.devices_loaded_once() && !c.devices_loading()
    }));

    backend.set_open_error(Some(CoreError::PermissionDenied("无访问权限".into())));
    let id = backend.device_id(0);
    controller.open_device(&id).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.camera_phase(), CameraPhase::Closed) && c.camera_error().is_some()
    }));
    let failure = controller.camera_error().unwrap();
    assert!(matches!(failure.error, CoreError::PermissionDenied(_)));
    assert_eq!(failure.device_id, id);
    assert!(failure.error.hint().unwrap().contains("video"));
    assert!(controller
        .toasts()
        .iter()
        .any(|t| t.kind == ToastKind::Error && t.message.contains("无法打开摄像头")));

    // Retrying with the fault cleared succeeds and clears the error state.
    backend.set_open_error(None);
    controller
        .open_device(&controller.camera_error().unwrap().device_id.clone())
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming()
    }));
    assert!(controller.camera_error().is_none());
}

// ---------------------------------------------------------------------------
// 2. Controls
// ---------------------------------------------------------------------------

#[test]
fn controls_write_readback_and_inactive_coupling() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);
    open_first(&mut controller);

    controller
        .set_control(BRIGHTNESS, ControlValue::Integer(10))
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        control_value(c, BRIGHTNESS) == ControlValue::Integer(10)
    }));

    // Manual white balance controls are inactive while auto mode is on.
    assert!(is_control_inactive(&controller, TEMPERATURE));
    let err = controller
        .set_control(TEMPERATURE, ControlValue::Integer(5000))
        .unwrap_err();
    assert!(err.contains("自动模式"), "{err}");

    controller
        .set_control(AUTO_WB, ControlValue::Toggle(false))
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        !is_control_inactive(c, TEMPERATURE)
    }));
    controller
        .set_control(TEMPERATURE, ControlValue::Integer(5000))
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        control_value(c, TEMPERATURE) == ControlValue::Integer(5000)
    }));

    // Enum control.
    controller
        .set_control(POWER_LINE, ControlValue::Integer(2))
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        control_value(c, POWER_LINE) == ControlValue::Integer(2)
    }));
    // Turning auto mode back on makes temperature inactive again.
    controller
        .set_control(AUTO_WB, ControlValue::Toggle(true))
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        is_control_inactive(c, TEMPERATURE)
    }));
    assert!(controller
        .set_control(TEMPERATURE, ControlValue::Integer(4000))
        .is_err());

    // Invalid values are rejected locally and never reach the backend.
    let writes_before = backend.control_writes().len();
    assert!(controller
        .set_control(BRIGHTNESS, ControlValue::Integer(999))
        .is_err());
    assert!(controller
        .set_control(BRIGHTNESS, ControlValue::Toggle(true))
        .is_err());
    assert!(controller
        .set_control(POWER_LINE, ControlValue::Integer(9))
        .is_err());
    assert!(controller
        .set_control("no-such-control", ControlValue::Integer(1))
        .is_err());
    assert_eq!(backend.control_writes().len(), writes_before);

    // Backend failure produces an error toast and re-publishes device values.
    backend.fail_control(BRIGHTNESS);
    controller
        .set_control(BRIGHTNESS, ControlValue::Integer(200))
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.toasts()
            .iter()
            .any(|t| t.kind == ToastKind::Error && t.message.contains("亮度"))
    }));
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        control_value(c, BRIGHTNESS) == ControlValue::Integer(10)
    }));

    let writes = backend.control_writes();
    assert!(writes.contains(&(BRIGHTNESS.to_string(), ControlValue::Integer(10))));
    assert!(writes.contains(&(AUTO_WB.to_string(), ControlValue::Toggle(false))));
    assert!(writes.contains(&(TEMPERATURE.to_string(), ControlValue::Integer(5000))));
    assert!(writes.contains(&(POWER_LINE.to_string(), ControlValue::Integer(2))));
}

// ---------------------------------------------------------------------------
// 3. Missing FFmpeg still allows preview and snapshots
// ---------------------------------------------------------------------------

#[test]
fn ffmpeg_missing_disables_recording_but_snapshot_works() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);
    let out = dir.path().join("out");
    controller.update_output(output_to(&out, "shot")).unwrap();
    open_first(&mut controller);
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.preview_slot().latest().is_some()
    }));

    let err = controller.start_recording().unwrap_err();
    assert!(err.contains("FFmpeg"), "{err}");
    assert!(controller.recording_phase().is_idle());

    controller.snapshot().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.last_snapshot().is_some()
    }));
    let path = controller.last_snapshot().unwrap().to_path_buf();
    assert_eq!(path, out.join("shot.png"));
    let image = image::open(&path).unwrap();
    assert_eq!((image.width(), image.height()), (640, 360));
}

#[test]
fn unsupported_codec_is_rejected_before_starting() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let ffmpeg = FfmpegInfo {
        path: "/nonexistent/ffmpeg".into(),
        version: "test".into(),
        codecs: vec![VideoCodec::H264],
    };
    let mut controller = new_controller(&backend, dir.path(), Some(ffmpeg));
    let out = dir.path().join("out");
    let mut output = output_to(&out, "take");
    output.video_codec = VideoCodec::H265;
    controller.update_output(output).unwrap();
    open_first(&mut controller);
    let err = controller.start_recording().unwrap_err();
    assert!(err.contains("H.265"), "{err}");
    assert!(controller.recording_phase().is_idle());
}

// ---------------------------------------------------------------------------
// 4. Snapshots and watermark consistency
// ---------------------------------------------------------------------------

#[test]
fn snapshots_and_preview_share_the_same_watermark() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);
    let out = dir.path().join("out");
    controller.update_output(output_to(&out, "shot")).unwrap();
    open_first(&mut controller);
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.preview_slot().latest().is_some()
    }));

    // 1. Snapshot without a watermark.
    controller.snapshot().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.last_snapshot().is_some()
    }));
    let plain_path = controller.last_snapshot().unwrap().to_path_buf();
    assert_eq!(plain_path, out.join("shot.png"));

    // 2. Enable a Chinese watermark in the bottom-right corner.
    controller
        .update_watermark(WatermarkSpec {
            enabled: true,
            text: "工作站 · 测试水印".into(),
            anchor: Anchor::BottomRight,
            margin_pct: 2.0,
            size_pct: 4.0,
            opacity: 1.0,
            plate: true,
            ..Default::default()
        })
        .unwrap();
    controller.snapshot().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.last_snapshot()
            .is_some_and(|path| path != plain_path.as_path())
    }));
    let marked_path = controller.last_snapshot().unwrap().to_path_buf();
    assert_eq!(marked_path, out.join("shot_01.png"));

    let plain = image::open(&plain_path).unwrap().to_rgba8();
    let marked = image::open(&marked_path).unwrap().to_rgba8();
    assert_eq!((plain.width(), plain.height()), (640, 360));
    let mut diff_inside = 0usize;
    let mut bright_text_pixels = 0usize;
    for y in 0..360u32 {
        for x in 0..640u32 {
            let index = ((y * 640 + x) * 4) as usize;
            let before = &plain.as_raw()[index..index + 4];
            let after = &marked.as_raw()[index..index + 4];
            if x >= 320 && y >= 180 {
                if before != after {
                    diff_inside += 1;
                }
                // The background's blue channel is 96; only the white glyphs
                // push all channels near 255.
                if after[0] > 220 && after[1] > 220 && after[2] > 220 {
                    bright_text_pixels += 1;
                }
            } else {
                assert_eq!(
                    before, after,
                    "pixel ({x},{y}) outside the watermark changed"
                );
            }
        }
    }
    assert!(
        diff_inside > 500,
        "watermark changed too few pixels: {diff_inside}"
    );
    assert!(
        bright_text_pixels > 100,
        "expected rasterized white glyphs, got {bright_text_pixels} pixels"
    );

    // 3. The preview frame is pixel-identical to the watermarked snapshot.
    pump_for(&mut controller, Duration::from_millis(40));
    let preview = loop {
        if let Some(frame) = controller.take_preview() {
            break frame;
        }
        pump_for(&mut controller, Duration::from_millis(10));
    };
    assert_eq!((preview.width, preview.height), (640, 360));
    assert_eq!(preview.pixels.as_ref(), marked.as_raw().as_slice());

    // 4. Disabling the watermark returns to the original pixels.
    let mut disabled = controller.settings().watermark.clone();
    disabled.enabled = false;
    controller.update_watermark(disabled).unwrap();
    controller.snapshot().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.last_snapshot()
            .is_some_and(|path| path != marked_path.as_path())
    }));
    let plain_again_path = controller.last_snapshot().unwrap().to_path_buf();
    let plain_again = image::open(&plain_again_path).unwrap().to_rgba8();
    assert_eq!(plain_again.as_raw(), plain.as_raw());

    // 5. JPEG snapshots work and use the .jpg extension.
    let mut output = controller.settings().output.clone();
    output.file_name_template = "jpegshot".into();
    output.snapshot_format = SnapshotFormat::Jpeg;
    output.jpeg_quality = 88;
    controller.update_output(output).unwrap();
    controller.snapshot().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.last_snapshot()
            .is_some_and(|path| path != plain_again_path.as_path())
    }));
    let jpg_path = controller.last_snapshot().unwrap().to_path_buf();
    assert_eq!(
        jpg_path.extension().and_then(|ext| ext.to_str()),
        Some("jpg")
    );
    let jpg = image::open(&jpg_path).unwrap();
    assert_eq!((jpg.width(), jpg.height()), (640, 360));
}

#[test]
fn snapshot_requires_a_frame_and_rejects_bad_watermark_logo() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);
    let out = dir.path().join("out");
    controller.update_output(output_to(&out, "shot")).unwrap();

    // Not open yet.
    assert!(controller.snapshot().unwrap_err().contains("尚未打开"));

    controller.refresh_devices().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.devices_loaded_once() && !c.devices_loading()
    }));
    let id = backend.device_id(0);
    controller.open_device(&id).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming()
    }));

    // Invalid logo is rejected and the previous watermark is kept.
    let before = controller.settings().watermark.clone();
    let broken_logo = dir.path().join("broken.png");
    std::fs::write(&broken_logo, b"not an image").unwrap();
    let err = controller
        .update_watermark(WatermarkSpec {
            enabled: true,
            text: "logo".into(),
            image_path: Some(broken_logo),
            ..Default::default()
        })
        .unwrap_err();
    assert!(err.contains("水印图片"), "{err}");
    assert_eq!(controller.settings().watermark, before.normalized());
}

// ---------------------------------------------------------------------------
// 5. Format switching
// ---------------------------------------------------------------------------

#[test]
fn format_switch_failure_restores_previous_format_and_hard_failure_closes() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);
    let id = open_first(&mut controller);
    assert_eq!(controller.camera_view().unwrap().format, hd_format());

    // Soft failure: adapter restores the old format, stream keeps running.
    backend.fail_format(sd_format());
    controller.set_format(&sd_format()).unwrap();
    assert!(controller.camera_phase().is_switching_format());
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming()
    }));
    assert_eq!(controller.camera_view().unwrap().format, hd_format());
    assert_eq!(controller.camera_view().unwrap().info.format, hd_format());
    assert_eq!(backend.sessions_closed(), 0);
    assert!(
        controller
            .toasts()
            .iter()
            .any(|t| t.kind == ToastKind::Error && t.message.contains("已恢复原格式")),
        "toasts: {:?}",
        controller
            .toasts()
            .iter()
            .map(|t| t.message.clone())
            .collect::<Vec<_>>()
    );
    let frames_before = controller.capture_frames();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.capture_frames() >= frames_before + 3
    }));

    // Unsupported format and same-format requests never reach the worker.
    let unsupported = VideoFormat::new(camera_core::PixelFormat::Mjpeg, 4096, 2160, 60);
    assert!(controller
        .set_format(&unsupported)
        .unwrap_err()
        .contains("不支持"));
    let calls_before = {
        let shared = backend.shared();
        let guard = shared.lock().unwrap();
        guard.set_format_calls.len()
    };
    controller.set_format(&hd_format()).unwrap();
    assert!(controller.camera_phase().is_streaming());
    assert_eq!(
        backend.shared().lock().unwrap().set_format_calls.len(),
        calls_before
    );

    // Successful switch: frames change size.
    backend.clear_format_failures();
    controller.set_format(&sd_format()).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming() && c.camera_view().unwrap().format == sd_format()
    }));
    pump_for(&mut controller, Duration::from_millis(50));
    let preview = loop {
        if let Some(frame) = controller.take_preview() {
            break frame;
        }
        pump_for(&mut controller, Duration::from_millis(10));
    };
    assert_eq!((preview.width, preview.height), (320, 180));

    // Hard failure: restoring fails too, the session is dropped and the
    // controller reports CameraClosed + error state.
    backend.set_fail_all_formats(true);
    controller.set_format(&hd_format()).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.camera_phase(), CameraPhase::Closed) && c.camera_error().is_some()
    }));
    let failure = controller.camera_error().unwrap();
    assert!(
        failure.error.to_string().contains("恢复原格式也失败"),
        "{}",
        failure.error
    );
    assert!(wait_until(&mut controller, Duration::from_secs(3), |_| {
        backend.sessions_closed() >= 1
    }));
    controller.poll();
    assert!(controller.take_preview().is_none());

    // Reopening after clearing the fault works.
    backend.clear_format_failures();
    controller.open_device(&id).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming() && c.camera_view().unwrap().format == hd_format()
    }));
    assert!(controller.camera_error().is_none());
}

// ---------------------------------------------------------------------------
// 6. Recording end-to-end (needs FFmpeg)
// ---------------------------------------------------------------------------

#[test]
fn recording_end_to_end_produces_playable_mp4_and_unique_names() {
    let _ffmpeg_guard = lock_ffmpeg_test();
    let Some(ffmpeg) = ffmpeg_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    // 33 ms per frame ≈ the 30 fps the fake format advertises, so the CFR
    // video duration matches wall-clock time.
    backend.set_frame_delay(Duration::from_millis(33));
    let mut controller = new_controller(&backend, dir.path(), Some(ffmpeg));
    let out = dir.path().join("recordings");
    controller.update_output(output_to(&out, "take")).unwrap();
    open_first(&mut controller);
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.capture_frames() >= 2
    }));

    controller.start_recording().unwrap();
    assert!(matches!(
        controller.recording_phase(),
        RecordingPhase::Starting { .. }
    ));
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.recording_phase(), RecordingPhase::Recording { .. })
    }));
    let started = Instant::now();
    pump_for(&mut controller, Duration::from_millis(1200));
    let wall = started.elapsed().as_secs_f64();

    controller.stop_recording().unwrap();
    assert!(matches!(
        controller.recording_phase(),
        RecordingPhase::Stopping { .. }
    ));
    assert!(
        wait_until(&mut controller, Duration::from_secs(8), |c| {
            c.recording_phase().is_idle()
        }),
        "recording did not finish; toasts: {:?}",
        controller
            .toasts()
            .iter()
            .map(|t| t.message.clone())
            .collect::<Vec<_>>()
    );
    let summary = controller
        .last_recording_summary()
        .cloned()
        .expect("recording summary");
    assert_eq!(summary.final_path, out.join("take.mp4"));
    assert!(summary.final_path.exists());
    assert_eq!(summary.container, ContainerFormat::Mp4);
    assert_eq!(summary.codec, VideoCodec::H264);
    assert_eq!((summary.width, summary.height, summary.fps), (640, 360, 30));
    assert_eq!(summary.frames_dropped, 0, "unexpected dropped frames");
    assert!(
        summary.frames_written >= 20,
        "only {} frames written",
        summary.frames_written
    );
    assert!(summary.bytes_written > 1000);
    assert!(summary.warning.is_none());
    assert!(
        (summary.duration_secs - wall).abs() < 0.5,
        "summary duration {} vs wall {wall}",
        summary.duration_secs
    );
    assert!(
        summary.duration_secs > 0.8 && summary.duration_secs < 2.0,
        "duration {}",
        summary.duration_secs
    );
    assert!(
        part_files(&out).is_empty(),
        "leftover temp files: {:?}",
        part_files(&out)
    );
    assert!(!out.join("take.mp4.part").exists());
    assert!(controller
        .toasts()
        .iter()
        .any(|t| t.kind == ToastKind::Success && t.message.contains("录制已保存")));

    // ffprobe validation of the produced file.
    match ffprobe(&summary.final_path) {
        Some(probe) => {
            let stream = &probe["streams"][0];
            assert_eq!(stream["codec_name"], "h264");
            assert_eq!(stream["width"], 640);
            assert_eq!(stream["height"], 360);
            assert_eq!(stream["pix_fmt"], "yuv420p");
            assert_eq!(stream["r_frame_rate"], "30/1");
            assert_eq!(stream["avg_frame_rate"], "30/1");
            let format_name = probe["format"]["format_name"].as_str().unwrap_or("");
            assert!(format_name.contains("mp4"), "format_name = {format_name}");
            let duration: f64 = probe["format"]["duration"]
                .as_str()
                .expect("duration")
                .parse()
                .unwrap();
            assert!(
                (duration - summary.duration_secs).abs() < 0.2,
                "ffprobe duration {duration} vs summary {}",
                summary.duration_secs
            );
            assert!(
                (duration - wall).abs() < 0.5,
                "ffprobe duration {duration} vs wall {wall}"
            );
        }
        None => eprintln!("ffprobe 不可用，跳过容器/编码字段核对"),
    }

    // Second recording gets the next free suffix; the first file is untouched.
    controller.start_recording().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.recording_phase(), RecordingPhase::Recording { .. })
    }));
    pump_for(&mut controller, Duration::from_millis(450));
    controller.stop_recording().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(8), |c| {
        c.recording_phase().is_idle()
    }));
    let second = controller
        .last_recording_summary()
        .cloned()
        .expect("second summary");
    assert_eq!(second.final_path, out.join("take_01.mp4"));
    assert!(second.final_path.exists());
    assert!(summary.final_path.exists());
    assert!(part_files(&out).is_empty());

    let report = controller.shutdown_blocking(Duration::from_secs(5));
    assert!(report.clean && report.recording_finished && !report.timed_out);
}

#[test]
fn recording_mkv_h265_when_supported() {
    let _ffmpeg_guard = lock_ffmpeg_test();
    let Some(ffmpeg) = ffmpeg_or_skip() else {
        return;
    };
    if !ffmpeg.supports(VideoCodec::H265) {
        eprintln!("跳过：FFmpeg 未提供 libx265");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    backend.set_frame_delay(Duration::from_millis(10));
    let mut controller = new_controller(&backend, dir.path(), Some(ffmpeg));
    let out = dir.path().join("matroska");
    let mut output = output_to(&out, "clip");
    output.container = ContainerFormat::Mkv;
    output.video_codec = VideoCodec::H265;
    output.quality = QualityPreset::Light;
    controller.update_output(output).unwrap();
    open_first(&mut controller);
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.capture_frames() >= 2
    }));
    controller.start_recording().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.recording_phase(), RecordingPhase::Recording { .. })
    }));
    pump_for(&mut controller, Duration::from_millis(500));
    controller.stop_recording().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(10), |c| {
        c.recording_phase().is_idle()
    }));
    let summary = controller
        .last_recording_summary()
        .cloned()
        .unwrap_or_else(|| {
            panic!(
                "mkv recording failed: {:?}",
                controller
                    .toasts()
                    .iter()
                    .map(|t| t.message.clone())
                    .collect::<Vec<_>>()
            )
        });
    assert_eq!(summary.final_path, out.join("clip.mkv"));
    assert_eq!(summary.container, ContainerFormat::Mkv);
    assert_eq!(summary.codec, VideoCodec::H265);
    assert!(summary.final_path.exists());
    assert!(part_files(&out).is_empty());
    if let Some(probe) = ffprobe(&summary.final_path) {
        let stream = &probe["streams"][0];
        assert_eq!(stream["codec_name"], "hevc");
        assert_eq!(stream["pix_fmt"], "yuv420p");
        let format_name = probe["format"]["format_name"].as_str().unwrap_or("");
        assert!(
            format_name.contains("matroska"),
            "format_name = {format_name}"
        );
    }
}

// ---------------------------------------------------------------------------
// 7. Recording locks, controls and snapshots while recording, stopping state
// ---------------------------------------------------------------------------

#[test]
fn recording_locks_device_format_watermark_and_output() {
    let _ffmpeg_guard = lock_ffmpeg_test();
    let Some(ffmpeg) = ffmpeg_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    backend.set_frame_delay(Duration::from_millis(20));
    let mut controller = new_controller(&backend, dir.path(), Some(ffmpeg));
    let out = dir.path().join("rec");
    controller.update_output(output_to(&out, "lock")).unwrap();
    let first = open_first(&mut controller);
    let second = backend.device_id(1);
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.preview_slot().latest().is_some()
    }));

    controller.start_recording().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.recording_phase(), RecordingPhase::Recording { .. })
    }));

    // Locked operations fail fast and leave state untouched.
    assert!(controller
        .open_device(&second)
        .unwrap_err()
        .contains("录制"));
    assert!(controller
        .select_device(&second)
        .unwrap_err()
        .contains("录制"));
    assert!(controller.close_camera().unwrap_err().contains("录制"));
    assert!(controller
        .set_format(&sd_format())
        .unwrap_err()
        .contains("录制"));
    assert!(controller
        .update_watermark(WatermarkSpec {
            enabled: true,
            text: "x".into(),
            ..Default::default()
        })
        .unwrap_err()
        .contains("锁定"));
    let mut changed_output = output_to(&out, "other");
    changed_output.quality = QualityPreset::High;
    assert!(controller
        .update_output(changed_output)
        .unwrap_err()
        .contains("锁定"));
    assert!(controller.refresh_devices().unwrap_err().contains("录制"));
    assert!(controller
        .start_recording()
        .unwrap_err()
        .contains("已经在录制"));

    assert!(controller.camera_phase().is_streaming());
    assert_eq!(controller.camera_view().unwrap().info.device.id, first);
    assert_eq!(controller.settings().output.file_name_template, "lock");
    assert!(!controller.settings().watermark.enabled);

    // Controls and snapshots remain available while recording.
    controller
        .set_control(BRIGHTNESS, ControlValue::Integer(10))
        .unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        control_value(c, BRIGHTNESS) == ControlValue::Integer(10)
    }));
    controller.snapshot().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.last_snapshot().is_some()
    }));
    let shot = controller.last_snapshot().unwrap().to_path_buf();
    assert!(shot.exists());

    // Stopping window: cannot start a new recording or change locked settings.
    controller.stop_recording().unwrap();
    assert!(matches!(
        controller.recording_phase(),
        RecordingPhase::Stopping { .. }
    ));
    assert!(controller.start_recording().unwrap_err().contains("保存"));
    assert!(controller.stop_recording().unwrap_err().contains("保存"));
    assert!(controller
        .update_watermark(WatermarkSpec {
            enabled: true,
            text: "x".into(),
            ..Default::default()
        })
        .unwrap_err()
        .contains("锁定"));
    assert!(controller.close_camera().unwrap_err().contains("录制"));

    assert!(wait_until(&mut controller, Duration::from_secs(8), |c| {
        c.recording_phase().is_idle()
    }));
    let summary = controller.last_recording_summary().cloned().unwrap();
    assert!(summary.final_path.exists());
    assert!(shot.exists());
    assert!(part_files(&out).is_empty());

    // Everything is unlocked again after the recording finishes.
    controller
        .update_watermark(WatermarkSpec {
            enabled: true,
            text: "解锁".into(),
            ..Default::default()
        })
        .unwrap();
    controller.set_format(&sd_format()).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming() && c.camera_view().unwrap().format == sd_format()
    }));
}

// ---------------------------------------------------------------------------
// 8. Camera interruption
// ---------------------------------------------------------------------------

#[test]
fn capture_interruption_without_recording_closes_camera_and_allows_retry() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    backend.set_fail_after_frames(Some(5));
    let mut controller = new_controller(&backend, dir.path(), None);
    let id = open_first(&mut controller);

    assert!(
        wait_until(&mut controller, Duration::from_secs(3), |c| {
            matches!(c.camera_phase(), CameraPhase::Closed) && c.camera_error().is_some()
        }),
        "camera was not marked interrupted"
    );
    assert!(controller
        .camera_error()
        .unwrap()
        .error
        .to_string()
        .contains("模拟摄像头断开"));
    assert!(controller
        .toasts()
        .iter()
        .any(|t| t.kind == ToastKind::Error && t.message.contains("摄像头已断开")));
    assert!(wait_until(&mut controller, Duration::from_secs(2), |_| {
        backend.sessions_closed() >= 1
    }));
    controller.poll();
    assert!(controller.take_preview().is_none());

    backend.set_fail_after_frames(None);
    controller.open_device(&id).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming() && c.camera_error().is_none()
    }));
    let frames_before = controller.capture_frames();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.capture_frames() >= frames_before + 3
    }));
}

#[test]
fn capture_interruption_while_recording_finalizes_the_file() {
    let _ffmpeg_guard = lock_ffmpeg_test();
    let Some(ffmpeg) = ffmpeg_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    backend.set_frame_delay(Duration::from_millis(10));
    backend.set_fail_after_frames(Some(40));
    let mut controller = new_controller(&backend, dir.path(), Some(ffmpeg));
    let out = dir.path().join("interrupt");
    controller.update_output(output_to(&out, "cut")).unwrap();
    let id = open_first(&mut controller);
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.capture_frames() >= 2
    }));

    controller.start_recording().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.recording_phase(), RecordingPhase::Recording { .. })
    }));

    // The fake camera starts failing after 40 frames (~0.4 s).
    assert!(
        wait_until(&mut controller, Duration::from_secs(5), |c| {
            matches!(c.camera_phase(), CameraPhase::Closed) && c.camera_error().is_some()
        }),
        "camera interruption was not detected"
    );
    // Recording must have been switched to Stopping (or already finished).
    assert!(wait_until(&mut controller, Duration::from_secs(8), |c| {
        c.recording_phase().is_idle()
    }));
    assert!(
        controller
            .toasts()
            .iter()
            .any(|t| t.kind == ToastKind::Error && t.message.contains("摄像头已断开")),
        "toasts: {:?}",
        controller
            .toasts()
            .iter()
            .map(|t| t.message.clone())
            .collect::<Vec<_>>()
    );
    let summary = controller
        .last_recording_summary()
        .cloned()
        .expect("recording should be finalized with the frames captured before the fault");
    assert_eq!(summary.final_path, out.join("cut.mp4"));
    assert!(summary.final_path.exists());
    assert!(summary.frames_written > 0);
    assert!(part_files(&out).is_empty(), "{:?}", part_files(&out));

    // The device can be reopened once the fault is gone.
    backend.set_fail_after_frames(None);
    controller.open_device(&id).unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.camera_phase().is_streaming()
    }));
}

// ---------------------------------------------------------------------------
// 9. Graceful shutdown
// ---------------------------------------------------------------------------

#[test]
fn graceful_shutdown_waits_for_recording_and_persists_settings() {
    let _ffmpeg_guard = lock_ffmpeg_test();
    let Some(ffmpeg) = ffmpeg_or_skip() else {
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    let backend = FakeBackend::new();
    backend.set_frame_delay(Duration::from_millis(20));
    let mut controller = new_controller(&backend, &config_dir, Some(ffmpeg));
    let out = dir.path().join("final");
    let mut output = output_to(&out, "quit_{camera}");
    output.snapshot_format = SnapshotFormat::Jpeg;
    output.jpeg_quality = 80;
    controller.update_output(output.clone()).unwrap();
    open_first(&mut controller);
    assert!(wait_until(&mut controller, Duration::from_secs(2), |c| {
        c.capture_frames() >= 2
    }));

    // With no recording, shutdown is immediately ready.
    // (Begin only once recording has actually started below.)

    controller.start_recording().unwrap();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        matches!(c.recording_phase(), RecordingPhase::Recording { .. })
    }));
    pump_for(&mut controller, Duration::from_millis(700));

    // The window-close path: begin_shutdown returns false while recording.
    assert!(!controller.begin_shutdown());
    assert!(controller.is_shutting_down());
    assert!(!controller.shutdown_ready());
    assert!(controller.shutdown_pending());
    assert!(matches!(
        controller.recording_phase(),
        RecordingPhase::Stopping { .. }
    ));
    assert!(controller.start_recording().is_err());
    assert!(controller.open_device(&backend.device_id(1)).is_err());

    assert!(
        wait_until(&mut controller, Duration::from_secs(10), |c| {
            c.shutdown_ready()
        }),
        "shutdown did not become ready; phase = {:?}",
        controller.recording_phase()
    );
    assert!(controller.recording_phase().is_idle());
    assert!(!controller.shutdown_pending());
    let summary = controller
        .last_recording_summary()
        .cloned()
        .expect("recording finished during shutdown");
    assert!(summary.final_path.exists());
    assert!(part_files(&out).is_empty());
    assert!(controller
        .toasts()
        .iter()
        .any(|t| t.message.contains("录制已保存")));

    let report = controller.shutdown_blocking(Duration::from_secs(5));
    assert!(report.clean && report.recording_finished && !report.timed_out);
    // Idempotent second call.
    let again = controller.shutdown_blocking(Duration::from_secs(1));
    assert!(again.clean && !again.timed_out);

    // Settings were flushed on shutdown and can be loaded by a fresh instance.
    let store = SettingsStore::new(config_dir.join("settings.json"));
    match store.load() {
        SettingsLoadOutcome::Loaded(settings) => {
            assert_eq!(settings.output.output_dir, out);
            assert_eq!(settings.output.file_name_template, "quit_{camera}");
            assert_eq!(settings.output.snapshot_format, SnapshotFormat::Jpeg);
            assert_eq!(settings.output.jpeg_quality, 80);
            assert_eq!(settings.last_device_id.as_deref(), Some("fake:0"));
        }
        other => panic!("unexpected load outcome: {other:?}"),
    }

    let mut second = new_controller(&backend, &config_dir, None);
    assert_eq!(second.settings().output, output.normalized());
    // Idle shutdown is immediately ready.
    assert!(second.begin_shutdown());
    assert!(second.shutdown_ready());
    second.shutdown_blocking(Duration::from_secs(2));
}

// ---------------------------------------------------------------------------
// 10. Settings persistence, corruption recovery and debounce
// ---------------------------------------------------------------------------

#[test]
fn corrupt_settings_are_backed_up_and_defaults_are_used() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let path = config_dir.join("settings.json");
    std::fs::write(&path, "{ definitely not json").unwrap();

    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, &config_dir, None);
    assert!(!controller
        .settings()
        .output
        .output_dir
        .as_os_str()
        .is_empty());
    assert_eq!(
        controller.settings().output.output_dir,
        camera_app::default_output_dir()
    );
    assert!(
        controller
            .settings()
            .output
            .output_dir
            .ends_with("CameraStudio")
            || controller
                .settings()
                .output
                .output_dir
                .ends_with("recordings")
    );
    assert!(controller
        .toasts()
        .iter()
        .any(|t| { t.kind == ToastKind::Warning && t.message.contains("恢复默认设置") }));
    let backup = config_dir.join("settings.json.bak");
    assert_eq!(
        std::fs::read_to_string(&backup).unwrap(),
        "{ definitely not json"
    );
    assert!(!path.exists());
    controller.shutdown_blocking(Duration::from_secs(2));
}

#[test]
fn stored_bad_logo_is_dropped_at_startup_with_a_warning() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    std::fs::create_dir_all(&config_dir).unwrap();
    let path = config_dir.join("settings.json");
    let missing_logo = dir.path().join("gone.png");
    let mut stored = camera_core::Settings::default();
    stored.watermark.enabled = true;
    stored.watermark.text = "keep text".into();
    stored.watermark.image_path = Some(missing_logo);
    std::fs::write(&path, serde_json::to_string(&stored).unwrap()).unwrap();

    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, &config_dir, None);
    let watermark = &controller.settings().watermark;
    assert_eq!(watermark.image_path, None);
    assert!(watermark.enabled, "text-only watermark stays enabled");
    assert_eq!(watermark.text, "keep text");
    assert!(controller
        .toasts()
        .iter()
        .any(|t| t.kind == ToastKind::Warning && t.message.contains("水印 Logo")));
    controller.shutdown_blocking(Duration::from_secs(2));
}

#[test]
fn settings_changes_are_debounced_before_saving() {
    let dir = tempfile::tempdir().unwrap();
    let config_dir = dir.path().join("config");
    let path = config_dir.join("settings.json");
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, &config_dir, None);
    assert!(!path.exists());

    let out = dir.path().join("debounce_out");
    controller.update_output(output_to(&out, "deb")).unwrap();
    // Let the debounce window pass partly, then change again: the timer resets.
    pump_for(&mut controller, Duration::from_millis(300));
    assert!(!path.exists(), "settings saved before debounce elapsed");
    controller
        .update_watermark(WatermarkSpec {
            enabled: true,
            text: "水印".into(),
            ..Default::default()
        })
        .unwrap();
    pump_for(&mut controller, Duration::from_millis(250));
    assert!(
        !path.exists(),
        "second change should have restarted the debounce timer"
    );
    assert!(wait_until(&mut controller, Duration::from_secs(2), |_| {
        path.exists()
    }));
    match SettingsStore::new(&path).load() {
        SettingsLoadOutcome::Loaded(settings) => {
            assert_eq!(settings.output.output_dir, out);
            assert_eq!(settings.output.file_name_template, "deb");
            assert!(settings.watermark.enabled);
            assert_eq!(settings.watermark.text, "水印");
        }
        other => panic!("unexpected load outcome: {other:?}"),
    }
    assert!(!config_dir.join("settings.json.tmp").exists());
    controller.shutdown_blocking(Duration::from_secs(2));
}

// ---------------------------------------------------------------------------
// 11. Preview frame statistics (capture queue drop counter is exposed)
// ---------------------------------------------------------------------------

#[test]
fn capture_counters_are_exposed() {
    let dir = tempfile::tempdir().unwrap();
    let backend = FakeBackend::new();
    let mut controller = new_controller(&backend, dir.path(), None);
    open_first(&mut controller);
    let before = controller.capture_frames();
    assert!(wait_until(&mut controller, Duration::from_secs(3), |c| {
        c.capture_frames() >= before + 5
    }));
    assert_eq!(controller.capture_dropped(), 0);
    assert!(backend.frames_produced() >= 5);
    assert_eq!(controller.backend_name(), "fake");
}
