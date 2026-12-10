//! Sequential, bounded preview decoding. The selected frame is committed only by the editor.
use std::{
    collections::VecDeque,
    io::{self, BufRead, BufReader, Read},
    process::{Child, ChildStderr, ChildStdout, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

use crate::media::{
    intake::SourceIdentity, model::MediaFile, process::background_command, tools::MediaTools,
};

use super::{
    command::preview_scale_filter,
    model::{FramePosition, FrameTimeBase, ResolvedFramePosition},
    preview::{PREVIEW_MAXIMUM_EDGE, PreviewImage},
};

const BUFFERED_FRAMES: usize = 2;
// Keep a small forward window decoded, without restarting FFmpeg at its edge.
pub const PREVIEW_LOOKAHEAD: usize = 24;
const PLAYBACK_DECODE_AHEAD: usize = 8;
const PLAYBACK_PREROLL: usize = 3;
const PLAYBACK_PIXEL_HISTORY: usize = 24;

struct PreviewDemand {
    remaining: Mutex<usize>,
    ready: Condvar,
}

impl PreviewDemand {
    fn new() -> Self {
        Self {
            remaining: Mutex::new(PREVIEW_LOOKAHEAD),
            ready: Condvar::new(),
        }
    }

    fn reserve(&self, cancelled: &AtomicBool) -> bool {
        let Ok(mut remaining) = self.ready.wait_while(
            self.remaining
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
            |remaining| *remaining == 0 && !cancelled.load(Ordering::Acquire),
        ) else {
            return false;
        };
        if cancelled.load(Ordering::Acquire) {
            return false;
        }
        *remaining -= 1;
        true
    }

    fn extend(&self, count: usize) {
        let mut remaining = self
            .remaining
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        *remaining += count;
        self.ready.notify_one();
    }

    fn cancel(&self) {
        // Synchronize with the wait predicate to avoid a missed cancellation wake.
        let _remaining = self
            .remaining
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        self.ready.notify_all();
    }
}

#[derive(Clone, Copy)]
enum DecodeMode {
    Playback,
    Preview { skip: usize },
}
const CANCEL_INTERVAL: Duration = Duration::from_millis(10);

pub enum PlaybackEvent {
    Frame(FramePosition, PreviewImage),
    Finished(Result<(), String>, PlaybackHistory),
}

struct Decoder {
    child: Mutex<Option<Child>>,
    cancelled: AtomicBool,
    done: AtomicBool,
    demand: Option<PreviewDemand>,
}

impl Decoder {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        if let Some(demand) = &self.demand {
            demand.cancel();
        }
        self.kill();
    }

    fn kill(&self) {
        if let Ok(mut child) = self.child.lock()
            && let Some(child) = child.as_mut()
        {
            let _ = child.kill();
        }
    }

    fn launch(&self, mut command: Command) -> Result<(ChildStdout, ChildStderr), String> {
        if self.cancelled() {
            return Err("Decoder cancelled".to_owned());
        }
        let mut child = command
            .spawn()
            .map_err(|error| format!("Could not start playback: {error}"))?;
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Could not open decoder output".to_owned());
        };
        // Cancellation may have raced with process creation. Install ownership
        // before rechecking the flag so even that child is killed and reaped.
        *self
            .child
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(child);
        if self.cancelled() {
            self.kill();
            let _ = self.wait();
            return Err("Decoder cancelled".to_owned());
        }
        Ok((stdout, stderr))
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn wait(&self) -> io::Result<std::process::ExitStatus> {
        // Never hold the child lock across a blocking wait: pause must be able to kill it.
        loop {
            if let Some(status) = self
                .child
                .lock()
                .map_err(|_| io::Error::other("decoder lock poisoned"))?
                .as_mut()
                .ok_or_else(|| io::Error::other("decoder was not launched"))?
                .try_wait()?
            {
                return Ok(status);
            }
            thread::sleep(CANCEL_INTERVAL);
        }
    }
}

// Exact timing and a small pixel history include decoded, not merely presented,
// frames. Pause/step can reuse even the frames skipped by a busy foreground.
const PLAYBACK_TIMING_HISTORY: usize = 256;

#[derive(Default)]
pub struct PlaybackHistory {
    pub positions: Vec<ResolvedFramePosition>,
    pub frames: Vec<(FramePosition, PreviewImage)>,
}

#[derive(Default)]
struct PlaybackMailbox {
    frame: Option<(FramePosition, PreviewImage)>,
    positions: VecDeque<ResolvedFramePosition>,
    frames: VecDeque<(FramePosition, PreviewImage)>,
}

impl PlaybackMailbox {
    fn remember(&mut self, position: ResolvedFramePosition, image: &PreviewImage) {
        if self.positions.len() == PLAYBACK_TIMING_HISTORY {
            self.positions.pop_front();
        }
        self.positions.push_back(position);
        if self.frames.len() == PLAYBACK_PIXEL_HISTORY {
            self.frames.pop_front();
        }
        self.frames.push_back((position.into(), image.clone()));
    }

    fn publish(&mut self, position: ResolvedFramePosition, image: PreviewImage) -> bool {
        self.frame.replace((position.into(), image)).is_none()
    }

    fn history(&self) -> PlaybackHistory {
        PlaybackHistory {
            positions: self.positions.iter().copied().collect(),
            frames: self.frames.iter().cloned().collect(),
        }
    }
}

type LatestFrame = Arc<Mutex<PlaybackMailbox>>;

struct Session {
    editor: u64,
    decoder: Arc<Decoder>,
    events: Receiver<PlaybackEvent>,
    latest: Option<LatestFrame>,
}

#[derive(Default)]
pub struct PlaybackOwner {
    active: Option<Session>,
    retired: Vec<Arc<Decoder>>,
}

impl PlaybackOwner {
    pub fn active(&self) -> bool {
        self.active.is_some()
    }

    pub fn start(
        &mut self,
        editor: u64,
        tools: &MediaTools,
        media: &MediaFile,
        identity: &SourceIdentity,
        position: FramePosition,
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        self.start_decode(
            editor,
            tools,
            media,
            identity,
            (position, DecodeMode::Playback),
            wake,
        )
    }

    pub fn start_preview(
        &mut self,
        editor: u64,
        tools: &MediaTools,
        media: &MediaFile,
        identity: &SourceIdentity,
        (position, skip): (FramePosition, usize),
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        self.start_decode(
            editor,
            tools,
            media,
            identity,
            (position, DecodeMode::Preview { skip }),
            wake,
        )
    }

    fn start_decode(
        &mut self,
        editor: u64,
        tools: &MediaTools,
        media: &MediaFile,
        identity: &SourceIdentity,
        (position, mode): (FramePosition, DecodeMode),
        wake: impl Fn() + Send + 'static,
    ) -> Result<(), String> {
        self.stop();
        super::validation::validate_frame_position(position, media.duration)
            .map_err(|error| error.to_string())?;
        let video = media.video_streams.first().ok_or("No video track")?;
        let mut command = background_command(&tools.ffmpeg);
        let scale = format!("{}:flags=fast_bilinear,format=rgba", preview_scale_filter());
        // Count decoded frames before converting pixels. Forward skips need neither
        // a separate timing scan nor full-size preview images for discarded frames.
        let direct_step = match mode {
            DecodeMode::Preview { skip } if skip > 0 => Some((position, skip)),
            _ => None,
        };
        let filter = match direct_step {
            Some((_, skip)) => format!("showinfo=checksum=0,select=gte(n\\,{skip}),{scale}"),
            None => format!("{scale},showinfo=checksum=0"),
        };
        command
            .args([
                "-hide_banner",
                "-nostdin",
                "-nostats",
                "-loglevel",
                "info",
                "-copyts",
                "-start_at_zero",
                "-ss",
            ])
            .arg(position.ffmpeg_timestamp())
            .args(["-threads", "4", "-i"])
            .arg(&media.path)
            .arg("-map")
            .arg(format!("0:{}", video.stream_index))
            .args(["-an", "-sn", "-dn", "-filter_threads", "1", "-vf"])
            .arg(filter)
            .args([
                "-c:v",
                "pam",
                "-threads:v",
                "1",
                "-pix_fmt",
                "rgba",
                "-fps_mode",
                "passthrough",
                "-flush_packets",
                "1",
            ]);
        command
            .args(["-f", "image2pipe", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let input = media.path.clone();
        let identity = identity.clone();
        let decoder = Arc::new(Decoder {
            child: Mutex::new(None),
            cancelled: AtomicBool::new(false),
            done: AtomicBool::new(false),
            demand: matches!(mode, DecodeMode::Preview { .. }).then(PreviewDemand::new),
        });
        let (send, events) = mpsc::sync_channel(match mode {
            DecodeMode::Playback => BUFFERED_FRAMES,
            DecodeMode::Preview { .. } => PREVIEW_LOOKAHEAD,
        });
        // Playback is a latest-frame presentation mailbox, not a lossless UI queue.
        // Preview read-ahead still delivers every frame for exact stepping and caching.
        let latest: Option<LatestFrame> = matches!(mode, DecodeMode::Playback)
            .then(|| Arc::new(Mutex::new(PlaybackMailbox::default())));
        let worker_latest = latest.clone();
        let worker_decoder = decoder.clone();
        let worker = thread::Builder::new()
            .name("apollo-frame-playback".to_owned())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // File identity checks and OS process creation can block on
                    // Windows or slow storage. Neither belongs on the UI thread.
                    if !SourceIdentity::read(&input)
                        .is_ok_and(|current| identity.is_reliably_same(&current))
                    {
                        return Err("The source has changed. Reopen it before playing.".to_owned());
                    }
                    let (stdout, stderr) = worker_decoder.launch(command)?;
                    decode_stream(
                        stdout,
                        stderr,
                        &worker_decoder,
                        &send,
                        &wake,
                        worker_latest.as_ref(),
                        direct_step,
                    )
                }))
                .unwrap_or_else(|_| {
                    // A failed reader must never leave a child behind.
                    worker_decoder.kill();
                    let _ = worker_decoder.wait();
                    Err("Playback worker stopped unexpectedly".to_owned())
                });
                if !worker_decoder.cancelled() {
                    let history =
                        worker_latest
                            .as_ref()
                            .map_or_else(PlaybackHistory::default, |latest| {
                                latest
                                    .lock()
                                    .unwrap_or_else(|poison| poison.into_inner())
                                    .history()
                            });
                    let _ = send.send(PlaybackEvent::Finished(result, history));
                }
                drop(send);
                worker_decoder.done.store(true, Ordering::Release);
                wake();
            });
        match worker {
            Ok(_) => {
                self.active = Some(Session {
                    editor,
                    decoder,
                    events,
                    latest,
                });
                Ok(())
            }
            Err(error) => Err(format!("Could not start playback worker: {error}")),
        }
    }

    pub fn poll(&mut self) -> Option<(u64, PlaybackEvent)> {
        self.reap();
        let active = self.active.as_ref()?;
        let editor = active.editor;
        // Hold the mailbox while checking the terminal queue, so EOF cannot
        // overtake a last frame that the worker is about to publish.
        let mut latest = active
            .latest
            .as_ref()
            .map(|latest| latest.lock().unwrap_or_else(|poison| poison.into_inner()));
        if let Some((position, image)) = latest.as_mut().and_then(|slot| slot.frame.take()) {
            return Some((editor, PlaybackEvent::Frame(position, image)));
        }
        let event = match active.events.try_recv() {
            Ok(event) => event,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => PlaybackEvent::Finished(
                Err("Playback worker stopped unexpectedly".to_owned()),
                PlaybackHistory::default(),
            ),
        };
        drop(latest);
        if matches!(event, PlaybackEvent::Finished(..)) {
            self.stop();
        }
        Some((editor, event))
    }

    #[cfg(test)]
    fn active_decoder_pid(&self) -> Option<u32> {
        self.active
            .as_ref()?
            .decoder
            .child
            .lock()
            .ok()?
            .as_ref()
            .map(Child::id)
    }

    pub fn extend_preview(&self, count: usize) {
        if let Some(demand) = self
            .active
            .as_ref()
            .and_then(|session| session.decoder.demand.as_ref())
        {
            demand.extend(count);
        }
    }

    pub fn recent_history(&self) -> PlaybackHistory {
        self.active
            .as_ref()
            .and_then(|session| session.latest.as_ref())
            .map_or_else(PlaybackHistory::default, |latest| {
                latest
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .history()
            })
    }

    pub fn stop(&mut self) {
        if let Some(active) = self.active.take() {
            active.decoder.cancel();
            drop(active.events);
            self.retired.push(active.decoder);
        }
        self.reap();
    }

    fn reap(&mut self) {
        self.retired
            .retain(|decoder| !decoder.done.load(Ordering::Acquire));
    }

    pub fn settled(&mut self) -> bool {
        self.reap();
        self.active.is_none() && self.retired.is_empty()
    }
}

impl Drop for PlaybackOwner {
    fn drop(&mut self) {
        self.stop();
    }
}

fn decode_stream(
    stdout: impl Read + Send,
    stderr: impl Read + Send + 'static,
    decoder: &Decoder,
    send: &SyncSender<PlaybackEvent>,
    wake: &impl Fn(),
    latest: Option<&LatestFrame>,
    direct_step: Option<(FramePosition, usize)>,
) -> Result<(), String> {
    let (timestamps, mut positions) = mpsc::sync_channel(BUFFERED_FRAMES);
    let metadata = thread::Builder::new()
        .name("apollo-playback-timestamps".to_owned())
        .spawn(move || read_timestamps(BufReader::new(stderr), timestamps, direct_step));
    let result = match metadata {
        Ok(metadata) => {
            let result = stream_frames(
                BufReader::new(stdout),
                &mut positions,
                decoder,
                send,
                wake,
                latest,
            );
            drop(positions);
            if result.is_err() || decoder.cancelled() {
                // Kill without setting the cancellation flag: genuine failures must reach the editor.
                decoder.kill();
            }
            let metadata_result = metadata
                .join()
                .map_err(|_| "Timestamp reader stopped unexpectedly".to_owned());
            metadata_result.flatten().and(result)
        }
        Err(error) => {
            decoder.kill();
            Err(error.to_string())
        }
    };
    let status = decoder.wait().map_err(|error| error.to_string())?;
    result?;
    if !status.success() {
        return Err(format!("FFmpeg playback exited with {status}"));
    }
    Ok(())
}

fn stream_frames(
    stdout: impl BufRead + Send,
    positions: &mut Receiver<ResolvedFramePosition>,
    decoder: &Decoder,
    send: &SyncSender<PlaybackEvent>,
    wake: &impl Fn(),
    latest: Option<&LatestFrame>,
) -> Result<(), String> {
    if let Some(latest) = latest {
        // Decode ahead independently of presentation time. A short bounded queue
        // absorbs decode jitter without allowing the renderer to throttle FFmpeg.
        return thread::scope(|scope| {
            let (frames, decoded) = mpsc::sync_channel(PLAYBACK_DECODE_AHEAD);
            let reader = scope.spawn(move || {
                read_frames(stdout, positions, decoder, |position, image| {
                    latest
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .remember(position, &image);
                    frames.send((position, image)).is_ok()
                })
            });
            let result: Result<(), String> = (|| {
                // Start the presentation clock only after a small preroll. This
                // absorbs decoder/pipe startup jitter without adding a timer.
                let mut initial = VecDeque::with_capacity(PLAYBACK_PREROLL);
                for _ in 0..PLAYBACK_PREROLL {
                    let Ok(frame) = decoded.recv() else { break };
                    initial.push_back(frame);
                }
                let Some((first, _)) = initial.front() else {
                    return Ok(());
                };
                let first = FramePosition::from(*first)
                    .nanoseconds()
                    .ok_or("Invalid decoded frame timestamp")?;
                let started = Instant::now();
                let mut pending = None;
                let offset = |position: ResolvedFramePosition| -> Result<Duration, String> {
                    let timestamp = FramePosition::from(position)
                        .nanoseconds()
                        .ok_or("Invalid decoded frame timestamp")?;
                    Ok(Duration::from_nanos(
                        timestamp.saturating_sub(first).max(0) as u64
                    ))
                };
                while !decoder.cancelled() {
                    let Some(mut frame) = pending
                        .take()
                        .or_else(|| initial.pop_front())
                        .or_else(|| decoded.recv().ok())
                    else {
                        break;
                    };
                    let due = offset(frame.0)?;
                    while !decoder.cancelled() {
                        let remaining = due.saturating_sub(started.elapsed());
                        if remaining.is_zero() {
                            break;
                        }
                        thread::sleep(remaining.min(CANCEL_INTERVAL));
                    }
                    if decoder.cancelled() {
                        break;
                    }
                    // If multiple decoded frames are already late, present only
                    // the newest due frame. Never wake the UI for a catch-up burst.
                    let elapsed = started.elapsed();
                    while let Some(next) = initial.pop_front().or_else(|| decoded.try_recv().ok()) {
                        if offset(next.0)? > elapsed {
                            pending = Some(next);
                            break;
                        }
                        frame = next;
                    }
                    let was_empty = latest
                        .lock()
                        .map_err(|_| "Playback mailbox poisoned")?
                        .publish(frame.0, frame.1);
                    if was_empty {
                        wake();
                    }
                }
                Ok(())
            })();
            drop(decoded);
            if result.is_err() {
                decoder.kill();
            }
            reader
                .join()
                .map_err(|_| "Frame reader stopped unexpectedly".to_owned())?
                .and(result)
        });
    }
    read_frames(stdout, positions, decoder, |position, image| {
        if send
            .send(PlaybackEvent::Frame(position.into(), image))
            .is_err()
        {
            return false;
        }
        wake();
        true
    })
}

fn read_frames(
    mut stdout: impl BufRead,
    positions: &Receiver<ResolvedFramePosition>,
    decoder: &Decoder,
    mut publish: impl FnMut(ResolvedFramePosition, PreviewImage) -> bool,
) -> Result<(), String> {
    let mut previous = None;
    while !decoder.cancelled() {
        if decoder
            .demand
            .as_ref()
            .is_some_and(|demand| !demand.reserve(&decoder.cancelled))
        {
            break;
        }
        let Some(image) = read_pam(&mut stdout).map_err(|error| error.to_string())? else {
            return if previous.is_some() {
                Ok(())
            } else {
                Err("No playable frames at this position".to_owned())
            };
        };
        let resolved = positions
            .recv()
            .map_err(|_| "Missing decoded frame timestamp")?;
        let timestamp = FramePosition::from(resolved)
            .nanoseconds()
            .filter(|timestamp| *timestamp >= 0)
            .ok_or("Invalid decoded frame timestamp")?;
        if previous.is_some_and(|previous| timestamp < previous) {
            return Err("Decoded frame timestamps are out of order".to_owned());
        }
        previous = Some(timestamp);
        if decoder.cancelled() || !publish(resolved, image) {
            break;
        }
    }
    Ok(())
}

fn read_timestamps(
    mut stderr: impl BufRead,
    send: SyncSender<ResolvedFramePosition>,
    direct_step: Option<(FramePosition, usize)>,
) -> Result<(), String> {
    let mut previous = None;
    let mut time_base = None;
    let mut next_index = 0_u64;
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        if stderr
            .by_ref()
            .take(16 * 1024)
            .read_until(b'\n', &mut bytes)
            .map_err(|error| error.to_string())?
            == 0
        {
            break;
        }
        if !bytes.ends_with(b"\n") && bytes.len() == 16 * 1024 {
            // Do not allocate an unbounded log line (media metadata is untrusted).
            stderr
                .skip_until(b'\n')
                .map_err(|error| error.to_string())?;
        }
        let line = String::from_utf8_lossy(&bytes);
        if !line.starts_with("[Parsed_showinfo_") {
            continue;
        }
        if let Some(value) = line
            .split_once("config in time_base: ")
            .and_then(|(_, value)| value.split(',').next())
        {
            if direct_step.is_some() && time_base.is_some() {
                // FFmpeg resets the select filter's frame counter on reconfiguration.
                // Never report a guessed frame count across such a reset.
                return Err("Video format changed during the frame jump".to_owned());
            }
            let (numerator, denominator) =
                value.split_once('/').ok_or("Invalid decoder time base")?;
            time_base = numerator
                .parse()
                .ok()
                .zip(denominator.parse().ok())
                .and_then(|(n, d)| FrameTimeBase::new(n, d));
            if time_base.is_none() {
                return Err("Invalid decoder time base".to_owned());
            }
            // FFmpeg can reconfigure the filter if the input dimensions change.
            next_index = 0;
        } else if let Some((_, fields)) = line.split_once("] n:") {
            let (index, rest) = fields
                .split_once("pts:")
                .ok_or("Missing decoder timestamp")?;
            if index.trim().parse::<u64>().ok() != Some(next_index) {
                return Err("Missing decoded frame metadata".to_owned());
            }
            next_index = next_index.checked_add(1).ok_or("Frame index overflow")?;
            let pts = rest
                .split_whitespace()
                .next()
                .and_then(|value| value.parse().ok())
                .ok_or("Invalid decoder timestamp")?;
            let position =
                ResolvedFramePosition::new(pts, time_base.ok_or("Missing decoder time base")?)
                    .ok_or("Unrepresentable decoder timestamp")?;
            if let Some((origin, skip)) = direct_step {
                use std::cmp::Ordering;
                if next_index == 1 {
                    let comparison = position.compare_position(origin);
                    if comparison == Ordering::Less
                        || (matches!(origin, FramePosition::Resolved(_))
                            && comparison != Ordering::Equal)
                    {
                        return Err("Decoder did not return the exact starting frame".to_owned());
                    }
                }
                if previous.is_some_and(|last| position.compare(last) != Ordering::Greater) {
                    return Err(
                        "Frame timestamps do not identify a unique consecutive frame".to_owned(),
                    );
                }
                previous = Some(position);
                // Pair only frames retained by select, whose n starts at zero.
                if next_index <= skip as u64 {
                    continue;
                }
            }
            if send.send(position).is_err() {
                break;
            }
        }
    }
    Ok(())
}

// PAM supplies dimensions per frame, so resizing/reconfiguration cannot corrupt framing.
// Its uncompressed RGBA payload also avoids re-encoding/decoding PNG for every frame.
fn read_pam(reader: &mut impl BufRead) -> io::Result<Option<PreviewImage>> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "Invalid playback frame");
    let mut line = String::new();
    if reader.take(128).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    if line.trim_end() != "P7" {
        return Err(invalid());
    }
    let mut width = None;
    let mut height = None;
    let mut rgba = false;
    let mut depth = false;
    let mut maxval = false;
    for _ in 0..7 {
        line.clear();
        reader.take(128).read_line(&mut line)?;
        match line.trim_end() {
            "ENDHDR" => {
                let (width, height) = width.zip(height).ok_or_else(invalid)?;
                if !rgba
                    || !depth
                    || !maxval
                    || width == 0
                    || height == 0
                    || width > PREVIEW_MAXIMUM_EDGE as usize
                    || height > PREVIEW_MAXIMUM_EDGE as usize
                {
                    return Err(invalid());
                }
                let mut pixels = vec![0; width * height * 4];
                reader.read_exact(&mut pixels)?;
                return PreviewImage::from_rgba([width, height], pixels)
                    .map(Some)
                    .ok_or_else(invalid);
            }
            "DEPTH 4" => depth = true,
            "MAXVAL 255" => maxval = true,
            "TUPLTYPE RGB_ALPHA" => rgba = true,
            field if field.starts_with("WIDTH ") => width = field[6..].parse::<usize>().ok(),
            field if field.starts_with("HEIGHT ") => height = field[7..].parse::<usize>().ok(),
            _ => return Err(invalid()),
        }
    }
    Err(invalid())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn playback_mailbox_replaces_stale_pixels_but_retains_exact_step_timing() {
        let mut mailbox = PlaybackMailbox::default();
        let time_base = FrameTimeBase::new(1, 1000).unwrap();
        for tick in 0..=PLAYBACK_TIMING_HISTORY {
            let position = ResolvedFramePosition::new(tick as i64, time_base).unwrap();
            let image = PreviewImage::from_rgba([1, 1], vec![tick as u8, 0, 0, 255]).unwrap();
            mailbox.remember(position, &image);
            assert_eq!(mailbox.publish(position, image), tick == 0);
        }
        let (position, _) = mailbox.frame.take().unwrap();
        assert_eq!(
            position.display_timestamp().milliseconds(),
            PLAYBACK_TIMING_HISTORY as i64
        );
        let history = mailbox.history();
        assert_eq!(history.positions.len(), PLAYBACK_TIMING_HISTORY);
        assert_eq!(history.positions[0].stream_timestamp(), 1);
        assert_eq!(history.frames.len(), PLAYBACK_PIXEL_HISTORY);
        assert_eq!(history.frames.last().unwrap().0, position);
        let next = ResolvedFramePosition::new(1000, time_base).unwrap();
        assert!(mailbox.publish(next, PreviewImage::from_rgba([1, 1], vec![0; 4]).unwrap()));
    }

    #[test]
    fn pam_stream_preserves_frame_boundaries_and_rejects_invalid_payloads() {
        let header = b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n";
        let mut bytes = header.to_vec();
        bytes.extend([10, 20, 30, 255]);
        bytes.extend(header);
        bytes.extend([40, 50, 60, 255]);
        let mut input = Cursor::new(bytes);
        assert_eq!(
            read_pam(&mut input).unwrap().unwrap().bgra(),
            &[30, 20, 10, 255]
        );
        assert_eq!(
            read_pam(&mut input).unwrap().unwrap().bgra(),
            &[60, 50, 40, 255]
        );
        assert!(read_pam(&mut input).unwrap().is_none());
        assert!(read_pam(&mut Cursor::new(header)).is_err());
        let oversized = String::from_utf8(header.to_vec())
            .unwrap()
            .replace("WIDTH 1", "WIDTH 1000000");
        assert!(read_pam(&mut Cursor::new(oversized)).is_err());
    }

    #[test]
    fn timestamp_reader_retains_exact_variable_intervals_and_rejects_missing_frames() {
        let input = b"[Parsed_showinfo_2 @ 0x1] config in time_base: 1/30000, frame_rate: 30/1\n\
            [Parsed_showinfo_2 @ 0x1] n: 0 pts: 1001 pts_time:0.0333667\n\
            [Parsed_showinfo_2 @ 0x1] n: 1 pts: 4004 pts_time:0.133467\n\
            [Parsed_showinfo_2 @ 0x1] n: 3 pts: 5005 pts_time:0.166833\n";
        let (send, receive) = mpsc::sync_channel(2);
        assert!(read_timestamps(Cursor::new(input), send, None).is_err());
        let frames: Vec<_> = receive.into_iter().collect();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].stream_timestamp(), 1001);
        assert_eq!(frames[1].stream_timestamp(), 4004);
        assert_eq!(frames[0].time_base(), FrameTimeBase::new(1, 30000).unwrap());
    }

    #[test]
    fn forward_step_pairs_only_selected_frames_and_rejects_counter_reset() {
        let input = b"[Parsed_showinfo_0 @ 0x1] config in time_base: 1/1000, frame_rate: 30/1\n\
            [Parsed_showinfo_0 @ 0x1] n: 0 pts: 100 pts_time:0.1\n\
            [Parsed_showinfo_0 @ 0x1] n: 1 pts: 140 pts_time:0.14\n\
            [Parsed_showinfo_0 @ 0x1] n: 2 pts: 210 pts_time:0.21\n\
            [Parsed_showinfo_0 @ 0x1] config in time_base: 1/1000, frame_rate: 30/1\n";
        let origin = ResolvedFramePosition::new(100, FrameTimeBase::new(1, 1000).unwrap()).unwrap();
        let (send, receive) = mpsc::sync_channel(2);
        assert!(read_timestamps(Cursor::new(input), send, Some((origin.into(), 2))).is_err());
        assert_eq!(
            receive
                .into_iter()
                .map(ResolvedFramePosition::stream_timestamp)
                .collect::<Vec<_>>(),
            [210]
        );
        let (send, receive) = mpsc::sync_channel(2);
        let wrong_origin = ResolvedFramePosition::new(99, origin.time_base()).unwrap();
        assert!(read_timestamps(Cursor::new(input), send, Some((wrong_origin.into(), 2))).is_err());
        assert!(receive.into_iter().next().is_none());
    }

    #[test]
    #[ignore = "requires FFmpeg and FFprobe on PATH"]
    fn real_playback_decodes_variable_rate_frames_and_retires_on_pause() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("variable.mkv");
        let tools = MediaTools::new("ffmpeg", "ffprobe");
        let status = background_command(&tools.ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=64x48:rate=5:duration=1.2",
                "-vf",
                "setpts=(N+floor(N/2))*0.2/TB",
                "-fps_mode",
                "passthrough",
                "-c:v",
                "ffv1",
            ])
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success());
        let media = crate::media::probe::probe_media(&tools, &path).unwrap();
        let identity = SourceIdentity::read(&path).unwrap();
        let (notify, wakes) = mpsc::channel();
        let wake = move || {
            let _ = notify.send(());
        };
        let mut owner = PlaybackOwner::default();
        let start = crate::frame_capture::model::FrameTimestamp::from_milliseconds(200).into();
        owner
            .start(1, &tools, &media, &identity, start, wake.clone())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let expected = [200, 600, 800, 1200, 1400];
        let mut frames = Vec::new();
        while owner.active() {
            wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
            while let Some((editor, event)) = owner.poll() {
                assert_eq!(editor, 1);
                match event {
                    PlaybackEvent::Frame(position, image) => {
                        assert_eq!(image.size(), [64, 48]);
                        frames.push(position.display_timestamp().milliseconds());
                    }
                    PlaybackEvent::Finished(result, history) => {
                        result.unwrap();
                        assert_eq!(
                            history
                                .positions
                                .iter()
                                .map(|p| p.display_timestamp().milliseconds())
                                .collect::<Vec<_>>(),
                            expected
                        );
                    }
                }
            }
        }
        // Presentation may coalesce frames on a busy test host. Decoded timing
        // must remain complete and the last visible frame must precede EOF.
        assert_eq!(frames.last(), expected.last());
        assert!(frames.iter().all(|frame| expected.contains(frame)));
        assert!(frames.windows(2).all(|pair| pair[0] < pair[1]));
        // A stalled renderer must not prevent the decoder/clock from reaching EOF.
        owner
            .start(2, &tools, &media, &identity, start, wake.clone())
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !owner
            .active
            .as_ref()
            .unwrap()
            .decoder
            .done
            .load(Ordering::Acquire)
        {
            wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        assert!(
            matches!(owner.poll(), Some((2, PlaybackEvent::Frame(position, _))) if position.display_timestamp().milliseconds() == 1400)
        );
        assert!(
            matches!(owner.poll(), Some((2, PlaybackEvent::Finished(Ok(()), history))) if history.positions.iter().map(|p| p.display_timestamp().milliseconds()).collect::<Vec<_>>() == expected)
        );
        owner
            .start(3, &tools, &media, &identity, start, wake)
            .unwrap();
        owner.stop();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !owner.settled() {
            wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        assert!(owner.poll().is_none());
    }

    #[test]
    #[ignore = "requires FFmpeg and FFprobe on PATH"]
    fn real_preview_demand_extends_the_same_decoder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("preview.mkv");
        let tools = MediaTools::new("ffmpeg", "ffprobe");
        assert!(
            background_command(&tools.ffmpeg)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "testsrc2=size=64x48:rate=25:duration=6",
                    "-c:v",
                    "ffv1"
                ])
                .arg(&path)
                .status()
                .unwrap()
                .success()
        );
        let media = crate::media::probe::probe_media(&tools, &path).unwrap();
        let identity = SourceIdentity::read(&path).unwrap();
        let (notify, wakes) = mpsc::channel();
        let wake = move || {
            let _ = notify.send(());
        };
        let mut owner = PlaybackOwner::default();
        owner
            .start_preview(
                1,
                &tools,
                &media,
                &identity,
                (crate::frame_capture::model::FrameTimestamp::ZERO.into(), 0),
                wake,
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut last = 0;
        let mut pid = None;
        for target in [
            PREVIEW_LOOKAHEAD,
            PREVIEW_LOOKAHEAD * 2,
            PREVIEW_LOOKAHEAD * 3,
        ] {
            while last < (target as i64 - 1) * 40 {
                wakes
                    .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                    .unwrap();
                while let Some((editor, event)) = owner.poll() {
                    assert_eq!(editor, 1);
                    match event {
                        PlaybackEvent::Frame(position, _) => {
                            last = position.display_timestamp().milliseconds()
                        }
                        PlaybackEvent::Finished(result, _) => {
                            panic!("preview ended before demand was extended: {result:?}")
                        }
                    }
                }
            }
            let current = owner
                .active_decoder_pid()
                .expect("preview decoder remains active");
            assert_eq!(*pid.get_or_insert(current), current);
            owner.extend_preview(PREVIEW_LOOKAHEAD);
        }
        owner.stop();
        while !owner.settled() {
            wakes
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
    }
}
