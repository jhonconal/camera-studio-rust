//! Capture worker: the only thread that touches the camera session.
//!
//! It owns the session for its whole lifetime, processes pending commands
//! before every frame read (so control changes wait at most one frame), and
//! never blocks on the frame queue: when the bounded queue is full the newest
//! frame is dropped and counted.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use camera_core::{CameraBackend, CameraSession, ControlDescriptor, CoreError, Frame, VideoFormat};
use crossbeam_channel::{Receiver, Sender, TryRecvError, TrySendError};

use crate::events::{AppEvent, CaptureCommand, EventBus};

/// Consecutive `next_frame` failures treated as a disconnected camera.
pub const MAX_CONSECUTIVE_FRAME_FAILURES: u32 = 5;
const FAILURE_BACKOFF: Duration = Duration::from_millis(20);

/// Spawns the capture worker thread.
pub fn spawn_capture_worker(
    backend: Arc<dyn CameraBackend>,
    commands: Receiver<CaptureCommand>,
    frames: Sender<Arc<Frame>>,
    bus: EventBus,
    frame_counter: Arc<AtomicU64>,
    drop_counter: Arc<AtomicU64>,
) -> JoinHandle<()> {
    thread::Builder::new()
        .name("camera-capture".into())
        .spawn(move || {
            let mut worker = CaptureWorker {
                backend,
                bus,
                frames,
                session: None,
                frame_counter,
                drop_counter,
                consecutive_failures: 0,
            };
            worker.run(commands);
        })
        .expect("failed to spawn camera-capture thread")
}

enum FormatOutcome {
    Changed {
        format: VideoFormat,
        controls: Vec<ControlDescriptor>,
    },
    Restored {
        requested: VideoFormat,
        format: VideoFormat,
        error: CoreError,
        controls: Vec<ControlDescriptor>,
    },
    Broken {
        message: String,
    },
}

struct CaptureWorker {
    backend: Arc<dyn CameraBackend>,
    bus: EventBus,
    frames: Sender<Arc<Frame>>,
    session: Option<Box<dyn CameraSession>>,
    frame_counter: Arc<AtomicU64>,
    drop_counter: Arc<AtomicU64>,
    consecutive_failures: u32,
}

impl CaptureWorker {
    fn run(&mut self, commands: Receiver<CaptureCommand>) {
        loop {
            // 1. Handle every pending command before reading another frame.
            let mut stop = false;
            loop {
                match commands.try_recv() {
                    Ok(command) => {
                        if !self.handle_command(command) {
                            stop = true;
                            break;
                        }
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        stop = true;
                        break;
                    }
                }
            }
            if stop {
                self.session = None;
                return;
            }

            // 2. Without an open camera there is nothing to read: sleep until
            //    the next command arrives.
            if self.session.is_none() {
                match commands.recv() {
                    Ok(command) => {
                        if !self.handle_command(command) {
                            self.session = None;
                            return;
                        }
                    }
                    Err(_) => return,
                }
                continue;
            }

            // 3. Read one frame from the session.
            let mut interrupt: Option<CoreError> = None;
            if let Some(session) = self.session.as_mut() {
                match session.next_frame() {
                    Ok(frame) => {
                        self.consecutive_failures = 0;
                        self.frame_counter.fetch_add(1, Ordering::Relaxed);
                        match self.frames.try_send(Arc::new(frame)) {
                            Ok(()) => {}
                            Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                                self.drop_counter.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                    Err(error) => {
                        self.consecutive_failures += 1;
                        if self.consecutive_failures >= MAX_CONSECUTIVE_FRAME_FAILURES {
                            interrupt = Some(error);
                        } else {
                            thread::sleep(FAILURE_BACKOFF);
                        }
                    }
                }
            }

            if let Some(error) = interrupt {
                // Drop the session first so the device is released before the
                // controller learns about the interruption.
                self.session = None;
                self.consecutive_failures = 0;
                self.bus.emit(AppEvent::CameraInterrupted(error));
            }
        }
    }

    /// Returns `false` when the worker should exit.
    fn handle_command(&mut self, command: CaptureCommand) -> bool {
        match command {
            CaptureCommand::RefreshDevices => {
                match self.backend.list_devices() {
                    Ok(devices) => self.bus.emit(AppEvent::DevicesLoaded(devices)),
                    Err(error) => self.bus.emit(AppEvent::DeviceListFailed(error.to_string())),
                }
                true
            }
            CaptureCommand::Open { id } => {
                // Opening another camera replaces any current session.
                self.session = None;
                self.consecutive_failures = 0;
                match self.backend.open(&id, None) {
                    Ok(session) => {
                        let info = session.info();
                        self.session = Some(session);
                        self.bus.emit(AppEvent::CameraOpened(info));
                    }
                    Err(error) => {
                        self.bus
                            .emit(AppEvent::CameraOpenFailed { device: id, error });
                    }
                }
                true
            }
            CaptureCommand::Close => {
                self.session = None;
                self.consecutive_failures = 0;
                self.bus.emit(AppEvent::CameraClosed);
                true
            }
            CaptureCommand::SetFormat { format } => {
                self.apply_format(format);
                true
            }
            CaptureCommand::SetControl { id, value } => {
                let Some(session) = self.session.as_mut() else {
                    return true;
                };
                match session.set_control(&id, value) {
                    Ok(controls) => self.bus.emit(AppEvent::ControlsUpdated(controls)),
                    Err(error) => {
                        self.bus.emit(AppEvent::ControlFailed {
                            id,
                            error: error.clone(),
                        });
                        // Re-publish the authoritative values so any optimistic
                        // UI draft rolls back to the device state.
                        let controls = session.controls().to_vec();
                        self.bus.emit(AppEvent::ControlsUpdated(controls));
                    }
                }
                true
            }
            CaptureCommand::Shutdown => false,
        }
    }

    fn apply_format(&mut self, requested: VideoFormat) {
        let outcome = {
            let Some(session) = self.session.as_mut() else {
                return;
            };
            let previous = session.format();
            match session.set_format(&requested) {
                Ok(controls) => FormatOutcome::Changed {
                    format: session.format(),
                    controls,
                },
                Err(error) => {
                    // The adapter normally restores the previous format
                    // itself. If the stream still works we move on; otherwise
                    // try to restore it explicitly.
                    match session.set_format(&previous) {
                        Ok(controls) => FormatOutcome::Restored {
                            requested,
                            format: session.format(),
                            error,
                            controls,
                        },
                        Err(restore_error) => FormatOutcome::Broken {
                            message: format!(
                                "切换到 {} 失败：{error}；恢复原格式也失败：{restore_error}",
                                requested.label()
                            ),
                        },
                    }
                }
            }
        };

        match outcome {
            FormatOutcome::Changed { format, controls } => {
                self.consecutive_failures = 0;
                self.bus.emit(AppEvent::FormatChanged { format, controls });
            }
            FormatOutcome::Restored {
                requested,
                format,
                error,
                controls,
            } => {
                self.consecutive_failures = 0;
                self.bus.emit(AppEvent::FormatChangeFailed {
                    requested,
                    format,
                    error,
                    controls,
                });
            }
            FormatOutcome::Broken { message } => {
                self.session = None;
                self.consecutive_failures = 0;
                self.bus
                    .emit(AppEvent::CameraInterrupted(CoreError::Capture(message)));
            }
        }
    }
}
