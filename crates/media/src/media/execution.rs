use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender, TryRecvError},
};

use super::{
    operation::PreparedMediaOperation,
    output::{MediaOutput, MediaOutputDisposition, MediaOutputError},
    process::{
        MediaProcess, MediaProcessCommand, MediaProcessEvent, MediaProcessFailure,
        MediaProcessStartError, MediaProcessState, MediaProcessWake,
    },
    progress::{MediaProgress, progress_fraction},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaExecutionFailure {
    Process {
        reason: MediaProcessFailure,
        diagnostic: String,
    },
    Output {
        reason: MediaOutputError,
        diagnostic: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaExecutionState {
    Idle,
    Starting { output: PathBuf },
    Running { output: PathBuf },
    Finalizing { output: PathBuf },
    Completed { output: PathBuf },
    Failed(MediaExecutionFailure),
    Cancelled,
}

impl MediaExecutionState {
    pub fn is_running(&self) -> bool {
        matches!(
            self,
            Self::Starting { .. } | Self::Running { .. } | Self::Finalizing { .. }
        )
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::Completed { .. } | Self::Failed(_) | Self::Cancelled
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaExecutionStartError {
    AlreadyRunning,
    Process(MediaProcessStartError),
    Output(MediaOutputError),
}

pub struct MediaExecution {
    state: MediaExecutionState,
    operation: Option<RunningMediaOperation>,
    settlement: Option<Settlement>,
    progress: Option<MediaProgress>,
}

impl Default for MediaExecution {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaExecution {
    pub fn new() -> Self {
        Self {
            state: MediaExecutionState::Idle,
            operation: None,
            settlement: None,
            progress: None,
        }
    }

    pub fn state(&self) -> &MediaExecutionState {
        &self.state
    }

    pub fn progress(&self) -> Option<&MediaProgress> {
        self.progress.as_ref()
    }

    pub fn reset(&mut self) -> bool {
        if self.operation.is_some() || self.settlement.is_some() {
            return false;
        }
        self.state = MediaExecutionState::Idle;
        self.progress = None;
        true
    }

    pub fn cancel(&self) -> bool {
        self.operation
            .as_ref()
            .is_some_and(|operation| operation.process.cancel())
    }

    pub fn poll(&mut self) -> &MediaExecutionState {
        if let Some(operation) = self.operation.as_mut() {
            let process_state = operation.process.state();
            if let Some(mut progress) = operation.process.take_progress() {
                progress.total = operation.duration;
                progress.fraction = progress_fraction(progress.processed, operation.duration);
                self.progress = Some(progress);
            }
            if process_state.is_terminal() {
                let operation = self.operation.take().expect("terminal operation exists");
                self.state = MediaExecutionState::Finalizing {
                    output: operation.output.final_path().to_path_buf(),
                };
                self.settlement
                    .as_ref()
                    .expect("active settlement worker")
                    .dispatch(SettlementWork::Settle(operation, process_state));
            } else if process_state == MediaProcessState::Running
                && let MediaExecutionState::Starting { output } = &self.state
            {
                self.state = MediaExecutionState::Running {
                    output: output.clone(),
                };
            }
        } else if let Some(settlement) = &self.settlement {
            match settlement.result.try_recv() {
                Ok(state) => self.state = state,
                Err(TryRecvError::Empty) => return &self.state,
                Err(TryRecvError::Disconnected) => self.state = settlement_stopped(),
            }
            self.settlement = None;
        }
        &self.state
    }

    pub fn start_prepared_with_launcher<F, P>(
        &mut self,
        operation: PreparedMediaOperation,
        wake: MediaProcessWake,
        launcher: F,
    ) -> Result<(), MediaExecutionStartError>
    where
        F: FnOnce(MediaProcessCommand, MediaProcessWake) -> Result<P, MediaProcessStartError>,
        P: ProcessControl + 'static,
    {
        if self.operation.is_some() || self.settlement.is_some() {
            return Err(MediaExecutionStartError::AlreadyRunning);
        }

        let (output, command, duration) = operation.into_parts();
        // Allocate the one-shot worker on the preparation thread, before a child can
        // start. Dispatch and retirement on the foreground never create or join a thread.
        let settlement = match Settlement::start(wake.clone()) {
            Ok(settlement) => settlement,
            Err(error) => {
                let mut output = output;
                output
                    .settle(&MediaProcessState::Cancelled)
                    .map_err(MediaExecutionStartError::Output)?;
                return Err(MediaExecutionStartError::Output(
                    MediaOutputError::SettlementWorkerLaunch(error.kind()),
                ));
            }
        };
        let process_wake = MediaProcessWake::new(move |event| {
            // Child exit is not job completion. Keep the wake generation alive until
            // output disposition has been published by the settlement worker.
            wake.notify(match event {
                MediaProcessEvent::Terminal => MediaProcessEvent::Exited,
                event => event,
            });
        });
        let process = match launcher(command, process_wake) {
            Ok(process) => process,
            Err(error) => {
                let mut output = output;
                output
                    .settle(&MediaProcessState::Cancelled)
                    .map_err(MediaExecutionStartError::Output)?;
                return Err(MediaExecutionStartError::Process(error));
            }
        };
        let destination = output.final_path().to_path_buf();
        self.state = if matches!(
            process.state(),
            MediaProcessState::Starting | MediaProcessState::Failed(MediaProcessFailure::Start(_))
        ) {
            MediaExecutionState::Starting {
                output: destination,
            }
        } else {
            MediaExecutionState::Running {
                output: destination,
            }
        };
        self.operation = Some(RunningMediaOperation {
            process: Box::new(process),
            output,
            duration: duration.filter(|duration| !duration.is_zero()),
        });
        self.settlement = Some(settlement);
        self.progress = None;
        Ok(())
    }
}

fn terminal_state(
    process_state: MediaProcessState,
    disposition: MediaOutputDisposition,
    process: &dyn ProcessControl,
) -> MediaExecutionState {
    match (process_state, disposition) {
        (MediaProcessState::Completed, MediaOutputDisposition::Published(output)) => {
            MediaExecutionState::Completed { output }
        }
        (MediaProcessState::Failed(reason), MediaOutputDisposition::Discarded) => {
            MediaExecutionState::Failed(MediaExecutionFailure::Process {
                reason,
                diagnostic: process.diagnostic_stderr(),
            })
        }
        (MediaProcessState::Cancelled, MediaOutputDisposition::Discarded) => {
            MediaExecutionState::Cancelled
        }
        (MediaProcessState::Starting | MediaProcessState::Running, _) => {
            unreachable!("running media output cannot be settled")
        }
        (MediaProcessState::Completed, MediaOutputDisposition::Discarded)
        | (
            MediaProcessState::Failed(_) | MediaProcessState::Cancelled,
            MediaOutputDisposition::Published(_),
        ) => unreachable!("media output disposition does not match terminal process state"),
    }
}

struct RunningMediaOperation {
    process: Box<dyn ProcessControl>,
    output: MediaOutput,
    duration: Option<std::time::Duration>,
}

impl Drop for MediaExecution {
    fn drop(&mut self) {
        if let Some(operation) = self.operation.take() {
            // Unexpected retirement still stops the child before discarding staging.
            operation.process.cancel();
            self.settlement
                .as_ref()
                .expect("active settlement worker")
                .dispatch(SettlementWork::Abandon(operation));
        }
    }
}

enum SettlementWork {
    Settle(RunningMediaOperation, MediaProcessState),
    Abandon(RunningMediaOperation),
}

struct Settlement {
    work: Sender<SettlementWork>,
    result: Receiver<MediaExecutionState>,
}

impl Settlement {
    fn start(wake: MediaProcessWake) -> std::io::Result<Self> {
        let (work, pending) = mpsc::channel();
        let (completed, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("apollo-settle".into())
            .spawn(move || {
                let Ok(work) = pending.recv() else {
                    return;
                };
                let state = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let (mut operation, process_state) = match work {
                        SettlementWork::Settle(operation, state) => (operation, state),
                        SettlementWork::Abandon(operation) => {
                            (operation, MediaProcessState::Cancelled)
                        }
                    };
                    operation.process.stop_and_wait();
                    match operation.output.settle(&process_state) {
                        Err(reason) => MediaExecutionState::Failed(MediaExecutionFailure::Output {
                            reason,
                            diagnostic: operation.process.diagnostic_stderr(),
                        }),
                        Ok(disposition) => {
                            terminal_state(process_state, disposition, &*operation.process)
                        }
                    }
                }))
                .unwrap_or_else(|_| settlement_stopped());
                // All operation-owned resources have been disposed before result visibility.
                let _ = completed.send(state);
                wake.notify(MediaProcessEvent::Terminal);
            })?;
        Ok(Self { work, result })
    }

    fn dispatch(&self, work: SettlementWork) {
        // The prestarted worker waits for exactly one message and cannot exit before
        // dispatch while its sender is retained by the execution.
        assert!(
            self.work.send(work).is_ok(),
            "settlement worker must retain its slot"
        );
    }
}

fn settlement_stopped() -> MediaExecutionState {
    MediaExecutionState::Failed(MediaExecutionFailure::Output {
        reason: MediaOutputError::SettlementWorkerStopped,
        diagnostic: String::new(),
    })
}

impl Drop for RunningMediaOperation {
    fn drop(&mut self) {
        if !self.process.state().is_terminal() {
            self.process.stop_and_wait();
        }
        // MediaOutput drops only after the child has stopped writing.
    }
}

pub trait ProcessControl: Send {
    fn state(&self) -> MediaProcessState;
    fn cancel(&self) -> bool;
    fn diagnostic_stderr(&self) -> String;
    fn take_progress(&self) -> Option<MediaProgress>;
    // Simulated processes settle synchronously on cancellation. The real owner joins its worker.
    fn stop_and_wait(&mut self) {
        self.cancel();
    }
}

impl ProcessControl for MediaProcess {
    fn state(&self) -> MediaProcessState {
        MediaProcess::state(self)
    }

    fn cancel(&self) -> bool {
        MediaProcess::cancel(self)
    }

    fn diagnostic_stderr(&self) -> String {
        MediaProcess::diagnostic_stderr(self)
    }

    fn take_progress(&self) -> Option<MediaProgress> {
        MediaProcess::take_progress(self)
    }

    fn stop_and_wait(&mut self) {
        MediaProcess::stop_and_wait(self);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{
        process::{MediaProcessEvent, MediaProcessWake},
        tools::MediaTools,
    };
    use std::{ffi::OsString, fs, sync::mpsc, time::Duration};

    #[test]
    #[ignore = "requires FFmpeg/FFprobe with libx264 on PATH"]
    fn real_operations_publish_complete_progress_reports() {
        use crate::{
            audio_extract::{
                execution::prepare_audio_extract_operation,
                model::{AudioExtractFormat, AudioExtractRequest},
            },
            audio_mix::{
                execution::prepare_audio_mix_operation,
                model::{
                    AudioMixRequest, LoudnessNormalization, OutputContainer, SelectedAudioTrack,
                },
            },
            frame_capture::{
                execution::prepare_frame_capture_operation,
                model::{FrameCaptureFormat, FrameCaptureRequest, FrameTimestamp},
            },
            media::{container::MediaContainer, output::OutputCollisionPolicy, probe::probe_media},
            remux::{execution::prepare_remux_operation, model::RemuxRequest},
            upscale::{
                execution::prepare_upscale_operation,
                model::{
                    UpscaleEncoderSettings, UpscaleRequest, UpscaleTarget, VideoCodec,
                    VideoEncoderSelection,
                },
            },
        };
        use std::process::Command;

        let dir = tempfile::tempdir().unwrap();
        let tools = MediaTools::new("ffmpeg", "ffprobe");
        let policy = OutputCollisionPolicy::Exact;
        for seconds in [2, 12] {
            let case = dir.path().join(seconds.to_string());
            fs::create_dir(&case).unwrap();
            let input = case.join("source.mp4");
            let video = format!("testsrc2=size=320x180:rate=12:duration={seconds}");
            let audio = format!("sine=frequency=880:duration={seconds}");
            let generated = Command::new(&tools.ffmpeg)
                .args([
                    "-v",
                    "error",
                    "-nostdin",
                    "-n",
                    "-f",
                    "lavfi",
                    "-i",
                    &video,
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=frequency=440:duration=1",
                    "-f",
                    "lavfi",
                    "-i",
                    &audio,
                    "-map",
                    "0:v",
                    "-map",
                    "1:a",
                    "-map",
                    "2:a",
                    "-c:v",
                    "libx264",
                    "-threads:v",
                    "2",
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "aac",
                ])
                .arg(&input)
                .output()
                .unwrap();
            assert!(
                generated.status.success(),
                "{}",
                String::from_utf8_lossy(&generated.stderr)
            );
            let media = probe_media(&tools, &input).unwrap();
            let original = fs::read(&input).unwrap();
            let mut encoder_settings = UpscaleEncoderSettings::default();
            encoder_settings.set_selection(VideoEncoderSelection::Cpu);
            let operations = [
                (
                    "remux",
                    prepare_remux_operation(
                        &tools,
                        &media,
                        &RemuxRequest {
                            input: input.clone(),
                            output: case.join("remux.mkv"),
                            container: MediaContainer::Matroska,
                        },
                        policy,
                    )
                    .unwrap(),
                ),
                (
                    "extract",
                    prepare_audio_extract_operation(
                        &tools,
                        &media,
                        &AudioExtractRequest {
                            input: input.clone(),
                            output: case.join("extract.m4a"),
                            audio_stream_index: media.audio_streams[0].stream_index,
                            format: AudioExtractFormat::Aac,
                        },
                        policy,
                    )
                    .unwrap(),
                ),
                (
                    "mix",
                    prepare_audio_mix_operation(
                        &tools,
                        &media,
                        &AudioMixRequest {
                            input: input.clone(),
                            output: case.join("mix.mp4"),
                            selected_tracks: media
                                .audio_streams
                                .iter()
                                .map(|stream| {
                                    SelectedAudioTrack::with_default_gain(stream.stream_index)
                                })
                                .collect(),
                            normalization: LoudnessNormalization::Off,
                            container: OutputContainer::Mp4,
                        },
                        policy,
                    )
                    .unwrap(),
                ),
                (
                    "upscale",
                    prepare_upscale_operation(
                        &tools,
                        &media,
                        &UpscaleRequest {
                            input: input.clone(),
                            output: case.join("upscale.mp4"),
                            target: UpscaleTarget::Custom {
                                max_width: 640,
                                max_height: 360,
                            },
                            codec: VideoCodec::H264,
                            encoder_settings,
                            nvenc_capability:
                                crate::media::tools::VideoEncoderCapability::EncoderNotCompiled,
                        },
                        policy,
                    )
                    .unwrap(),
                ),
                (
                    "capture",
                    prepare_frame_capture_operation(
                        &tools,
                        &media,
                        &FrameCaptureRequest {
                            input: input.clone(),
                            output: case.join("capture.png"),
                            position: FrameTimestamp::from_milliseconds(100).into(),
                            format: FrameCaptureFormat::Png,
                        },
                        policy,
                    )
                    .unwrap(),
                ),
            ];

            for (name, prepared) in operations {
                let (mut output, command, duration) = prepared.into_parts();
                let (tx, rx) = mpsc::channel();
                let launched_at = std::time::Instant::now();
                let process = MediaProcess::launch_with_wake(
                    command,
                    MediaProcessWake::new(move |event| {
                        let _ = tx.send((event, launched_at.elapsed()));
                    }),
                )
                .unwrap();
                let accepted = launched_at.elapsed();
                // Deliberately do not consume reports while the child runs.
                // A fast pipe reader can publish progress before the startup wake.
                let mut started = None;
                let mut saw_progress = false;
                loop {
                    let (event, elapsed) = rx.recv_timeout(Duration::from_secs(60)).unwrap();
                    match event {
                        MediaProcessEvent::Started => {
                            assert!(started.replace(elapsed).is_none(), "{name}")
                        }
                        MediaProcessEvent::Progress => {
                            assert!(!saw_progress, "{name}");
                            saw_progress = true;
                        }
                        MediaProcessEvent::Terminal => break,
                        MediaProcessEvent::Exited => {
                            unreachable!("raw process has no settlement wake")
                        }
                    }
                }
                assert!(started.is_some() && saw_progress, "{name}");
                assert_eq!(
                    process.state(),
                    MediaProcessState::Completed,
                    "{name}: {}",
                    process.diagnostic_stderr()
                );
                let report = process.take_progress().expect("last complete report");
                if name == "capture" {
                    assert_eq!(duration, None);
                    assert_eq!(report.frame, Some(1));
                } else {
                    let total = duration.expect("fixture duration");
                    if name == "extract" {
                        assert!(total < Duration::from_secs(seconds));
                    }
                    assert!(report.processed.unwrap() > Duration::ZERO);
                    assert!(progress_fraction(report.processed, duration).is_some());
                }
                assert!(process.take_progress().is_none());
                assert!(!output.final_path().exists());
                let published = output.final_path().to_path_buf();
                assert_eq!(
                    output.settle(&process.state()).unwrap(),
                    MediaOutputDisposition::Published(published.clone())
                );
                assert!(fs::metadata(published).unwrap().len() > 0);
                println!(
                    "{seconds}s {name}: {:?}, duration={duration:?}, one unread report wake; acceptance={accepted:?}, startup={:?}",
                    report.processed,
                    started.unwrap()
                );
            }
            assert_eq!(fs::read(input).unwrap(), original);
        }
    }

    #[test]
    fn dropping_active_file_execution_releases_child_before_staging_cleanup() {
        let directory =
            std::env::temp_dir().join(format!("apollo-execution-drop-{}", std::process::id()));
        // This test owns a unique directory for its process; refuse to reuse an existing one.
        fs::create_dir(&directory).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(directory.clone());
        let destination = directory.join("result.mp4");
        fs::write(&destination, b"existing").unwrap();
        let output = MediaOutput::prepare(&destination).unwrap();
        let temporary = output.temporary_path().to_path_buf();
        let staging = temporary.parent().unwrap().to_path_buf();
        fs::write(&temporary, b"partial").unwrap();
        #[cfg(windows)]
        let (program, args) = (
            "cmd.exe",
            vec![
                "/D",
                "/S",
                "/C",
                "echo out_time_us=1000000&echo progress=continue& for /L %i in (1,1,2147483647) do @rem",
            ],
        );
        #[cfg(not(windows))]
        let (program, args) = (
            "sh",
            vec![
                "-c",
                "printf 'out_time_us=1000000\\nprogress=continue\\n'; exec sleep 60",
            ],
        );
        let tools = MediaTools::new(program, program);
        let operation = PreparedMediaOperation::new(
            output,
            &tools,
            args.into_iter().map(OsString::from).collect(),
            None,
        );
        let (tx, rx) = mpsc::channel();
        let staged = temporary.clone();
        let wake = MediaProcessWake::new(move |event| {
            let _ = tx.send((event, staged.exists()));
        });
        let mut execution = MediaExecution::new();
        execution
            .start_prepared_with_launcher(operation, wake, |command, wake| {
                MediaProcess::start_with_wake(command, wake)
            })
            .unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap().0,
            MediaProcessEvent::Progress
        );
        drop(execution);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            (MediaProcessEvent::Exited, true)
        );
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(10)).unwrap(),
            (MediaProcessEvent::Terminal, false)
        );
        assert!(!staging.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"existing");
        assert!(!directory.join("result (1).mp4").exists());
    }
}
