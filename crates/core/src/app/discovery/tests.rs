use super::*;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);

fn tools() -> MediaTools {
    MediaTools::new("ffmpeg", "ffprobe")
}

fn callback() -> (impl Fn() + Send + Sync + 'static, Receiver<()>) {
    let (sender, receiver) = mpsc::channel();
    (
        move || {
            let _ = sender.send(());
        },
        receiver,
    )
}

#[test]
fn base_and_optional_encoder_discovery_settle_independently() {
    let mut owner = MediaToolsDiscovery::default();
    let (wake, notifications) = callback();
    let (release_base, base_gate) = mpsc::channel();
    let (release_encoder, encoder_gate) = mpsc::channel();
    let expected = VideoEncoderCapabilities {
        h264_nvenc: VideoEncoderCapability::Available,
        h265_nvenc: VideoEncoderCapability::RuntimeUnavailable {
            reason: "no HEVC".into(),
        },
    };
    let completed = expected.clone();
    assert!(owner.start_with(
        wake,
        move || {
            base_gate.recv_timeout(TIMEOUT).unwrap();
            Ok(tools())
        },
        move |path| {
            assert_eq!(path, Path::new("ffmpeg"));
            encoder_gate.recv_timeout(TIMEOUT).unwrap();
            completed
        }
    ));
    assert_eq!(owner.state(), &MediaToolsState::Discovering);
    assert!(owner.ready().is_none());
    assert!(!owner.poll());
    assert!(!owner.start_with(
        || {},
        || panic!("overlapping discovery"),
        |_| unreachable!()
    ));
    release_base.send(()).unwrap();
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    assert_eq!(owner.ready(), Some(&tools()));
    assert!(owner.settled_capabilities().is_none());
    assert!(!owner.poll());
    release_encoder.send(()).unwrap();
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    assert_eq!(owner.settled_capabilities(), Some(&expected));
    assert!(!owner.is_pending());
}

#[test]
fn failure_is_retryable_without_running_encoder_probe() {
    let mut owner = MediaToolsDiscovery::default();
    let (wake, notifications) = callback();
    assert!(owner.start_with(
        wake,
        || Err(MediaToolsError::MissingFfprobe),
        |_| panic!("no base pair")
    ));
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    assert_eq!(
        owner.state(),
        &MediaToolsState::Unavailable(MediaToolsError::MissingFfprobe)
    );
    assert!(!owner.is_pending());
    let (wake, notifications) = callback();
    assert!(owner.start_with(wake, || Ok(tools()), |_| Default::default()));
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    assert_eq!(owner.ready(), Some(&tools()));
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    assert!(!owner.is_pending());
}

#[test]
fn retiring_base_attempt_cannot_publish_or_launch_encoders() {
    let mut owner = MediaToolsDiscovery::default();
    let (wake, notifications) = callback();
    let (release, gate) = mpsc::channel();
    let (probe, probed) = mpsc::channel();
    assert!(owner.start_with(
        wake,
        move || {
            gate.recv_timeout(TIMEOUT).unwrap();
            Ok(MediaTools::new("old-ffmpeg", "old-ffprobe"))
        },
        move |_| {
            probe.send(()).unwrap();
            Default::default()
        }
    ));
    owner.begin_shutdown();
    assert!(!owner.is_pending());
    let (wake, current) = callback();
    assert!(owner.start_with(wake, || Ok(tools()), |_| Default::default()));
    current.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    current.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    release.send(()).unwrap();
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(!owner.poll());
    assert_eq!(owner.ready(), Some(&tools()));
    assert_eq!(probed.try_recv(), Err(TryRecvError::Disconnected));
}

#[test]
fn capability_disconnect_preserves_base_tools_and_retires_pending_state() {
    let mut owner = MediaToolsDiscovery::with_state(MediaToolsState::Ready(tools()));
    let (sender, completion) = mpsc::sync_channel(1);
    owner.pending = Some(DiscoveryAttempt::Encoders { completion });
    drop(sender);
    assert!(owner.poll());
    let accepted = owner.ready().expect("base tools remain usable");
    assert_eq!(accepted.ffmpeg, tools().ffmpeg);
    assert_eq!(accepted.ffprobe, tools().ffprobe);
    assert!(matches!(
        accepted.video_encoders.h264_nvenc,
        VideoEncoderCapability::RuntimeUnavailable { .. }
    ));
    assert_eq!(
        accepted.video_encoders.h264_nvenc,
        accepted.video_encoders.h265_nvenc
    );
    assert!(!owner.is_pending());
}

#[test]
fn capability_panic_notifies_and_keeps_cpu_tools_ready() {
    let mut owner = MediaToolsDiscovery::default();
    let (wake, notifications) = callback();
    assert!(owner.start_with(wake, || Ok(tools()), |_| panic!("capability failure")));
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    notifications.recv_timeout(TIMEOUT).unwrap();
    assert!(owner.poll());
    let accepted = owner.ready().unwrap();
    assert_eq!(accepted.ffmpeg, tools().ffmpeg);
    assert!(matches!(
        accepted.video_encoders.h264_nvenc,
        VideoEncoderCapability::RuntimeUnavailable { .. }
    ));
    assert_eq!(
        accepted.video_encoders.h264_nvenc,
        accepted.video_encoders.h265_nvenc
    );
    assert!(!owner.is_pending());
}
