//! Operation acceptance for the pair extracted from an actual release artifact.
//! Called only by the isolated no-PATH subprocess in WindowsRelease.Smoke.ps1.
use std::{
    env, fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use ::media::{
    audio_extract::model::{AudioExtractFormat, AudioExtractRequest},
    audio_mix::model::{
        AudioMixRequest, LoudnessNormalization, LoudnessTargets, OutputContainer,
        SelectedAudioTrack, TrackGain,
    },
    frame_capture::model::{FrameCaptureFormat, FrameCaptureRequest, FrameTimestamp},
    media::{
        container::MediaContainer,
        intake::{MediaIntake, MediaLoadStart, SourceIdentity},
        model::MediaFile,
        probe::probe_media,
        process::{MediaProcess, MediaProcessCommand, MediaProcessState, MediaProcessWake},
        tools::{MediaTools, VideoEncoderCapabilities, VideoEncoderCapability},
    },
    remux::model::RemuxRequest,
    upscale::model::{
        EncoderQuality, NvencQuality, UpscaleEncoderSettings, UpscaleRequest, UpscaleTarget,
        VideoCodec, VideoEncoderBackend, VideoEncoderSelection,
    },
};
use app_core::queue::{MediaQueue, QueueJobState, QueuedOperation};

pub fn run(tools: &MediaTools, capabilities: &VideoEncoderCapabilities, mode: &str) {
    assert_eq!(env::var_os("PATH").unwrap_or_default(), "");
    let mut tools = tools.clone();
    tools.video_encoders = capabilities.clone();
    let tools = &tools;
    let output =
        env::var_os("APOLLO_RELEASE_OUTPUT_DIRECTORY").expect("acceptance output directory");
    let directory = Path::new(&output);
    fs::create_dir(directory).unwrap();
    let input = directory.join("source.mp4");
    generate_fixture(tools, &input);
    let mut intake = MediaIntake::default();
    let MediaLoadStart::Probe(probe) = intake.begin_load(&input).unwrap() else {
        panic!("fresh intake must probe the source");
    };
    intake
        .complete_probe(probe, probe_media(tools, &input))
        .unwrap();
    let (identity, media) = intake.current_with_identity().unwrap();
    assert_video(media, "h264", 320, 180);
    assert_eq!(media.audio_streams.len(), 2);
    assert!(
        media
            .audio_streams
            .iter()
            .all(|stream| stream.codec.as_deref() == Some("aac"))
    );
    println!("PASS probe: one H.264 video and two AAC tracks");

    match mode {
        "cpu" => {
            audio_mix(tools, identity, media, directory);
            remux(tools, identity, media, directory);
            audio_extract(tools, identity, media, directory);
            frame_capture(tools, identity, media, directory);
            mixed_batch(tools, identity, media, directory);
            upscale(
                tools,
                identity,
                media,
                directory,
                capabilities,
                VideoEncoderSelection::Cpu,
            );
        }
        "nvenc" => {
            assert_eq!(capabilities.h264_nvenc, VideoEncoderCapability::Available);
            assert_eq!(capabilities.h265_nvenc, VideoEncoderCapability::Available);
            upscale(
                tools,
                identity,
                media,
                directory,
                capabilities,
                VideoEncoderSelection::NvidiaNvenc,
            );
            upscale(
                tools,
                identity,
                media,
                directory,
                capabilities,
                VideoEncoderSelection::Auto,
            );
        }
        "unavailable" => {
            assert_eq!(env::var("CUDA_VISIBLE_DEVICES").unwrap(), "-1");
            for capability in [&capabilities.h264_nvenc, &capabilities.h265_nvenc] {
                let VideoEncoderCapability::RuntimeUnavailable { reason } = capability else {
                    panic!("expected real NVENC probe failure, got {capability:?}");
                };
                assert!(!reason.trim().is_empty());
                println!("Retained real NVENC failure: {reason}");
            }
            upscale(
                tools,
                identity,
                media,
                directory,
                capabilities,
                VideoEncoderSelection::Auto,
            );
        }
        _ => panic!("unknown acceptance mode: {mode}"),
    }
    println!("PASS release acceptance: {mode}");
}

fn generate_fixture(tools: &MediaTools, input: &Path) {
    // Only source synthesis is test-owned. Every user operation below uses its production execution path.
    let process = MediaProcess::start(
        MediaProcessCommand::new(&tools.ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-nostdin",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x180:rate=12:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=880:duration=1",
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-t",
                "1",
            ])
            .arg(input),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    while !process.state().is_terminal() && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(5));
    }
    if !process.state().is_terminal() {
        process.cancel();
        panic!("fixture generation timed out");
    }
    assert_eq!(
        process.state(),
        MediaProcessState::Completed,
        "{}",
        process.diagnostic_stderr()
    );
}

fn settle_queued(
    tools: &MediaTools,
    identity: &SourceIdentity,
    media: &MediaFile,
    operation: QueuedOperation,
) {
    let output = operation.output().to_path_buf();
    let mut queue = MediaQueue::new();
    let job_id = queue.enqueue(identity, media, operation).unwrap();
    assert!(queue.start(tools, true, |_| MediaProcessWake::default()));
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        queue.poll(Some(tools), true, |_| MediaProcessWake::default());
        let job = &queue.jobs()[0];
        assert_eq!(job.id(), job_id);
        match job.state() {
            QueueJobState::Waiting
            | QueueJobState::Preparing
            | QueueJobState::Starting { .. }
            | QueueJobState::Running { .. }
            | QueueJobState::Finalizing { .. } => {}
            state => {
                assert_eq!(
                    state,
                    &QueueJobState::Completed {
                        output: output.clone()
                    }
                );
                assert!(fs::metadata(&output).unwrap().len() > 0);
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "queued operation timed out: {}",
            output.display()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

/// Verify that one admission settles distinct typed jobs from multiple inspected sources in FIFO order.
fn mixed_batch(tools: &MediaTools, identity: &SourceIdentity, media: &MediaFile, directory: &Path) {
    let second_path = directory.join("batch-source.mp4");
    fs::copy(&media.path, &second_path).unwrap();
    let mut intake = MediaIntake::default();
    let MediaLoadStart::Probe(probe) = intake.begin_load(&second_path).unwrap() else {
        panic!("fresh batch source must be probed");
    };
    intake
        .complete_probe(probe, probe_media(tools, &second_path))
        .unwrap();
    let (second_identity, second) = intake.current_with_identity().unwrap();
    let remux = QueuedOperation::Remux(RemuxRequest {
        input: media.path.clone(),
        output: directory.join("batch-remux.mkv"),
        container: MediaContainer::Matroska,
    });
    let extract = QueuedOperation::AudioExtract(AudioExtractRequest {
        input: second.path.clone(),
        output: directory.join("batch-audio.flac"),
        audio_stream_index: second.audio_streams[1].stream_index,
        format: AudioExtractFormat::Flac,
    });
    let frame = QueuedOperation::FrameCapture(FrameCaptureRequest {
        input: second.path.clone(),
        output: directory.join("batch-frame.png"),
        position: FrameTimestamp::from_milliseconds(500).into(),
        format: FrameCaptureFormat::Png,
    });
    let mut queue = MediaQueue::new();
    let candidates = [
        (identity, media, &remux),
        (second_identity, second, &extract),
        (second_identity, second, &frame),
    ];
    let ids = queue.enqueue_batch(&candidates).unwrap();
    assert_eq!(queue.pending_count(), 3);
    assert!(!queue.is_started());
    assert!(queue.start(tools, true, |_| MediaProcessWake::default()));
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut previous = 0;
    while queue.is_started() {
        if let Some(active) = queue.active_job() {
            let index = ids.iter().position(|id| *id == active).unwrap();
            assert!(index >= previous);
            assert!(
                queue.jobs()[..index]
                    .iter()
                    .all(|job| matches!(job.state(), QueueJobState::Completed { .. }))
            );
            previous = index;
        }
        queue.poll(Some(tools), true, |_| MediaProcessWake::default());
        assert!(Instant::now() < deadline, "mixed batch did not settle");
        thread::sleep(Duration::from_millis(5));
    }
    for ((job, id), (_, _, request)) in queue.jobs().iter().zip(ids).zip(candidates) {
        assert_eq!(job.id(), id);
        assert_eq!(
            job.state(),
            &QueueJobState::Completed {
                output: request.output().to_path_buf()
            }
        );
    }
    let remuxed = probe_media(tools, remux.output()).unwrap();
    assert_video(&remuxed, "h264", 320, 180);
    assert_eq!(remuxed.audio_streams.len(), 2);
    let audio = probe_media(tools, extract.output()).unwrap();
    assert!(audio.video_streams.is_empty());
    assert_eq!(audio.audio_streams.len(), 1);
    assert_eq!(audio.audio_streams[0].codec.as_deref(), Some("flac"));
    let image = probe_media(tools, frame.output()).unwrap();
    assert_video(&image, "png", 320, 180);
    assert!(image.audio_streams.is_empty());
    println!("PASS mixed batch: Remux, Audio Extract, Frame Capture");
}

fn assert_video(media: &MediaFile, codec: &str, width: u32, height: u32) {
    assert_eq!(media.video_streams.len(), 1);
    let video = &media.video_streams[0];
    assert_eq!(video.codec.as_deref(), Some(codec));
    assert_eq!((video.width, video.height), (Some(width), Some(height)));
}

fn audio_mix(tools: &MediaTools, identity: &SourceIdentity, media: &MediaFile, directory: &Path) {
    for (label, normalization) in [
        ("plain", LoudnessNormalization::Off),
        (
            "normalized",
            LoudnessNormalization::Enabled(LoudnessTargets::default()),
        ),
    ] {
        let request = AudioMixRequest {
            input: media.path.clone(),
            output: directory.join(format!("mix-{label}.mp4")),
            selected_tracks: media
                .audio_streams
                .iter()
                .map(|track| {
                    SelectedAudioTrack::new(track.stream_index, TrackGain::from_tenths_db(-30))
                })
                .collect(),
            normalization,
            container: OutputContainer::Mp4,
        };
        settle_queued(
            tools,
            identity,
            media,
            QueuedOperation::AudioMix(request.clone()),
        );
        let result = probe_media(tools, &request.output).unwrap();
        assert_video(&result, "h264", 320, 180);
        assert_eq!(result.audio_streams.len(), 1);
        assert_eq!(result.audio_streams[0].codec.as_deref(), Some("aac"));
        println!("PASS Audio Mix {label}");
    }
}

fn remux(tools: &MediaTools, identity: &SourceIdentity, media: &MediaFile, directory: &Path) {
    let request = RemuxRequest {
        input: media.path.clone(),
        output: directory.join("remux.mkv"),
        container: MediaContainer::Matroska,
    };
    settle_queued(
        tools,
        identity,
        media,
        QueuedOperation::Remux(request.clone()),
    );
    let result = probe_media(tools, &request.output).unwrap();
    assert_video(&result, "h264", 320, 180);
    assert_eq!(result.audio_streams.len(), 2);
    assert_eq!(
        result
            .streams
            .iter()
            .map(|s| (&s.kind, &s.codec))
            .collect::<Vec<_>>(),
        media
            .streams
            .iter()
            .map(|s| (&s.kind, &s.codec))
            .collect::<Vec<_>>()
    );
    println!("PASS Remux");
}

fn audio_extract(
    tools: &MediaTools,
    identity: &SourceIdentity,
    media: &MediaFile,
    directory: &Path,
) {
    for (format, codec) in [
        (AudioExtractFormat::Original, "aac"),
        (AudioExtractFormat::Aac, "aac"),
        (AudioExtractFormat::Flac, "flac"),
    ] {
        let request = AudioExtractRequest {
            input: media.path.clone(),
            output: directory.join(format!("audio.{}", format.extension())),
            audio_stream_index: media.audio_streams[1].stream_index,
            format,
        };
        settle_queued(
            tools,
            identity,
            media,
            QueuedOperation::AudioExtract(request.clone()),
        );
        let result = probe_media(tools, &request.output).unwrap();
        assert!(result.video_streams.is_empty());
        assert_eq!(result.audio_streams.len(), 1);
        assert_eq!(result.audio_streams[0].codec.as_deref(), Some(codec));
        println!("PASS Audio Extract {format:?}");
    }
}

fn frame_capture(
    tools: &MediaTools,
    identity: &SourceIdentity,
    media: &MediaFile,
    directory: &Path,
) {
    for (format, codec) in [
        (FrameCaptureFormat::Png, "png"),
        (FrameCaptureFormat::Jpeg, "mjpeg"),
    ] {
        let request = FrameCaptureRequest {
            input: media.path.clone(),
            output: directory.join(format!("frame.{}", format.extension())),
            position: FrameTimestamp::from_milliseconds(500).into(),
            format,
        };
        settle_queued(
            tools,
            identity,
            media,
            QueuedOperation::FrameCapture(request.clone()),
        );
        let result = probe_media(tools, &request.output).unwrap();
        assert_video(&result, codec, 320, 180);
        assert!(result.audio_streams.is_empty());
        println!("PASS Frame Capture {format:?}");
    }
}

fn upscale(
    tools: &MediaTools,
    identity: &SourceIdentity,
    media: &MediaFile,
    directory: &Path,
    capabilities: &VideoEncoderCapabilities,
    selection: VideoEncoderSelection,
) {
    for (codec, name, capability) in [
        (VideoCodec::H264, "h264", &capabilities.h264_nvenc),
        (VideoCodec::H265, "hevc", &capabilities.h265_nvenc),
    ] {
        let mut settings = UpscaleEncoderSettings::default();
        settings.set_selection(selection);
        let request = UpscaleRequest {
            input: media.path.clone(),
            output: directory.join(format!("upscale-{selection:?}-{name}.mp4")),
            target: UpscaleTarget::Custom {
                max_width: 640,
                max_height: 360,
            },
            codec,
            encoder_settings: settings,
            nvenc_capability: capability.clone(),
        };
        let expected = if selection == VideoEncoderSelection::Cpu
            || *capability != VideoEncoderCapability::Available
        {
            VideoEncoderBackend::Cpu
        } else {
            VideoEncoderBackend::NvidiaNvenc
        };
        let resolved = request.resolve_video_encoder().unwrap();
        assert_eq!(resolved.backend, expected);
        if expected == VideoEncoderBackend::NvidiaNvenc {
            assert_eq!(
                resolved.quality,
                EncoderQuality::NvidiaNvenc(NvencQuality::new(16).unwrap())
            );
        }
        if let Some(reason) = capability.unavailable_reason() {
            let mut explicit = request.clone();
            explicit
                .encoder_settings
                .set_selection(VideoEncoderSelection::NvidiaNvenc);
            // A previously available encoder may become unavailable before this job starts.
            explicit.nvenc_capability = VideoEncoderCapability::Available;
            let mut queue = MediaQueue::new();
            queue
                .enqueue(identity, media, QueuedOperation::Upscale(explicit.clone()))
                .unwrap();
            assert!(queue.start(tools, true, |_| MediaProcessWake::default()));
            let deadline = Instant::now() + Duration::from_secs(30);
            while queue.is_running() {
                queue.poll(Some(tools), true, |_| MediaProcessWake::default());
                assert!(Instant::now() < deadline, "preparation did not settle");
                thread::sleep(Duration::from_millis(5));
            }
            let QueueJobState::Failed(app_core::queue::QueueJobFailure::Preparation(error)) =
                queue.jobs()[0].state()
            else {
                panic!(
                    "expected NVENC preparation failure, got {:?}",
                    queue.jobs()[0].state()
                );
            };
            assert!(error.to_string().contains(reason));
            assert!(!explicit.output.exists());
            println!(
                "PASS explicit {name} NVENC rejects real probe failure with retained diagnostic"
            );
        }
        settle_queued(
            tools,
            identity,
            media,
            QueuedOperation::Upscale(request.clone()),
        );
        let result = probe_media(tools, &request.output).unwrap();
        assert_video(&result, name, 640, 360);
        assert_eq!(result.video_streams[0].format.bit_depth, Some(8));
        assert_eq!(result.audio_streams.len(), 2);
        println!("PASS Upscale {name}: selection={selection:?}, resolved={resolved:?}");
    }
}
