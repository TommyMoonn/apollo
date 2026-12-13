use super::progress::{MediaProgress, MediaProgressParser};

use std::{
    ffi::{OsStr, OsString},
    fmt, io,
    io::Read,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{Receiver, SyncSender, TrySendError, sync_channel},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(10);
const OUTPUT_CHANNEL_CAPACITY: usize = 256;
const STREAM_READ_CHUNK_BYTES: usize = 4 * 1024;
const LIVE_OUTPUT_MESSAGE_LIMIT_BYTES: usize = 16 * 1024;
pub const DEFAULT_DIAGNOSTIC_STDERR_LIMIT_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaProcessEvent {
    Started,
    Progress,
    Exited,
    Terminal,
}

#[derive(Clone, Default)]
pub struct MediaProcessWake {
    callback: Option<Arc<dyn Fn(MediaProcessEvent) + Send + Sync>>,
}

impl MediaProcessWake {
    pub fn new(callback: impl Fn(MediaProcessEvent) + Send + Sync + 'static) -> Self {
        Self {
            callback: Some(Arc::new(callback)),
        }
    }

    pub fn notify(&self, event: MediaProcessEvent) {
        if let Some(callback) = self.callback.as_ref() {
            callback(event);
        }
    }
}

#[cfg(windows)]
pub(crate) fn background_command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(not(windows))]
pub(crate) fn background_command(program: impl AsRef<OsStr>) -> Command {
    Command::new(program)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ProcessProgressSource {
    #[default]
    None,
    Stdout,
    Stderr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaProcessCommand {
    program: PathBuf,
    args: Vec<OsString>,
    progress_source: ProcessProgressSource,
    captured_stdout_limit: usize,
    diagnostic_stderr_limit: usize,
}

impl MediaProcessCommand {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            progress_source: ProcessProgressSource::None,
            captured_stdout_limit: 0,
            diagnostic_stderr_limit: DEFAULT_DIAGNOSTIC_STDERR_LIMIT_BYTES,
        }
    }

    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    pub fn args<I, S>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<OsString>,
    {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    pub fn progress_source(mut self, source: ProcessProgressSource) -> Self {
        self.progress_source = source;
        self
    }

    pub fn diagnostic_stderr_limit(mut self, bytes: usize) -> Self {
        self.diagnostic_stderr_limit = bytes;
        self
    }

    pub fn captured_stdout_limit(mut self, bytes: usize) -> Self {
        self.captured_stdout_limit = bytes;
        self
    }

    pub fn program(&self) -> &std::path::Path {
        &self.program
    }

    pub fn arguments(&self) -> &[OsString] {
        &self.args
    }

    #[cfg(test)]
    pub(crate) fn captured_stdout_limit_bytes(&self) -> usize {
        self.captured_stdout_limit
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaProcessFailure {
    Start(MediaProcessStartError),
    Exit(Option<i32>),
    Io(io::ErrorKind),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaProcessState {
    Starting,
    Running,
    Completed,
    Failed(MediaProcessFailure),
    Cancelled,
}

impl MediaProcessState {
    pub fn is_terminal(&self) -> bool {
        !matches!(self, Self::Starting | Self::Running)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaProcessStartError {
    WorkerLaunchFailed(io::ErrorKind),
    ProcessLaunchFailed(io::ErrorKind),
    StreamReaderLaunchFailed(io::ErrorKind),
    WorkerTerminatedBeforeStart,
}

impl fmt::Display for MediaProcessStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WorkerLaunchFailed(kind) => {
                write!(f, "media process worker could not start ({kind:?})")
            }
            Self::ProcessLaunchFailed(kind) => {
                write!(f, "media process could not start ({kind:?})")
            }
            Self::StreamReaderLaunchFailed(kind) => {
                write!(f, "media process output reader could not start ({kind:?})")
            }
            Self::WorkerTerminatedBeforeStart => {
                write!(
                    f,
                    "media process worker terminated before startup completed"
                )
            }
        }
    }
}

impl std::error::Error for MediaProcessStartError {}

pub struct MediaProcess {
    lifecycle: Arc<ProcessLifecycle>,
    worker: Option<JoinHandle<()>>,
    captured_stdout: Arc<Mutex<BoundedDiagnostic>>,
    diagnostics: Arc<Mutex<BoundedDiagnostic>>,
    stdout_rx: Receiver<String>,
    stderr_rx: Receiver<String>,
    progress: Arc<Mutex<Option<MediaProgress>>>,
}

impl MediaProcess {
    pub fn start(command: MediaProcessCommand) -> Result<Self, MediaProcessStartError> {
        Self::start_with_wake(command, MediaProcessWake::default())
    }

    pub fn start_with_wake(
        command: MediaProcessCommand,
        wake: MediaProcessWake,
    ) -> Result<Self, MediaProcessStartError> {
        // Synchronous convenience for background tool queries and process fixtures.
        let (startup_tx, startup_rx) = sync_channel(1);
        let mut process = Self::launch(command, wake, Some(startup_tx), spawn_child)?;
        match startup_rx.recv() {
            Ok(Ok(())) => Ok(process),
            failure => {
                process.stop_and_wait();
                Err(match failure {
                    Ok(Err(error)) => error,
                    Err(_) => MediaProcessStartError::WorkerTerminatedBeforeStart,
                    Ok(Ok(())) => unreachable!(),
                })
            }
        }
    }

    /// Accept ownership of a launch without waiting for child or pipe startup.
    /// The worker publishes Started or Terminal before notifying the caller.
    pub fn launch_with_wake(
        command: MediaProcessCommand,
        wake: MediaProcessWake,
    ) -> Result<Self, MediaProcessStartError> {
        Self::launch(command, wake, None, spawn_child)
    }

    fn launch(
        command: MediaProcessCommand,
        wake: MediaProcessWake,
        startup_tx: Option<SyncSender<Result<(), MediaProcessStartError>>>,
        spawn: impl FnOnce(&MediaProcessCommand) -> io::Result<Child> + Send + 'static,
    ) -> Result<Self, MediaProcessStartError> {
        let lifecycle = Arc::new(ProcessLifecycle::new());
        let captured_stdout = Arc::new(Mutex::new(BoundedDiagnostic::new(
            command.captured_stdout_limit,
        )));
        let diagnostics = Arc::new(Mutex::new(BoundedDiagnostic::new(
            command.diagnostic_stderr_limit,
        )));

        let (stdout_tx, stdout_rx) = sync_channel(OUTPUT_CHANNEL_CAPACITY);
        let (stderr_tx, stderr_rx) = sync_channel(OUTPUT_CHANNEL_CAPACITY);
        let progress = Arc::new(Mutex::new(None));
        let worker_progress = Arc::clone(&progress);
        let worker_lifecycle = Arc::clone(&lifecycle);
        let worker_captured_stdout = Arc::clone(&captured_stdout);
        let worker_diagnostics = Arc::clone(&diagnostics);
        let worker = thread::Builder::new()
            .name("apollo-media-process".to_owned())
            .spawn(move || {
                run_worker(
                    command,
                    worker_lifecycle,
                    worker_captured_stdout,
                    worker_diagnostics,
                    wake,
                    spawn,
                    WorkerChannels {
                        stdout_tx,
                        stderr_tx,
                        progress: worker_progress,
                        startup_tx,
                    },
                );
            })
            .map_err(|error| MediaProcessStartError::WorkerLaunchFailed(error.kind()))?;

        Ok(Self {
            lifecycle,
            worker: Some(worker),
            captured_stdout,
            diagnostics,
            stdout_rx,
            stderr_rx,
            progress,
        })
    }

    pub fn state(&self) -> MediaProcessState {
        self.lifecycle.state()
    }

    pub fn cancel(&self) -> bool {
        self.lifecycle.request_cancel()
    }

    // File-producing executions release the child before cleaning its staging files.
    // Interactive callers retain nonblocking cancellation on drop.
    pub(super) fn stop_and_wait(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    pub fn stdout_channel(&self) -> &Receiver<String> {
        &self.stdout_rx
    }

    pub fn stderr_channel(&self) -> &Receiver<String> {
        &self.stderr_rx
    }

    pub fn take_progress(&self) -> Option<MediaProgress> {
        lock_unpoisoned(&self.progress).take()
    }

    pub fn diagnostic_stderr(&self) -> String {
        lock_unpoisoned(&self.diagnostics).as_lossy_string()
    }

    pub fn captured_stdout(&self) -> String {
        lock_unpoisoned(&self.captured_stdout).as_lossy_string()
    }

    /// Whether capture lost any bytes to its configured tail limit.
    pub fn captured_stdout_truncated(&self) -> bool {
        lock_unpoisoned(&self.captured_stdout).truncated
    }

    pub fn captured_stdout_bytes(&self) -> Vec<u8> {
        lock_unpoisoned(&self.captured_stdout).bytes.clone()
    }
}

impl Drop for MediaProcess {
    fn drop(&mut self) {
        self.lifecycle.request_cancel();
    }
}

#[derive(Debug)]
struct ProcessLifecycle {
    inner: Mutex<ProcessPhase>,
    changed: Condvar,
}

#[derive(Debug)]
enum ProcessPhase {
    Starting,
    Running,
    CancelRequested { starting: bool },
    // The worker has observed termination; readers still own the pipes.
    Draining(MediaProcessState),
    Terminal(MediaProcessState),
}

impl ProcessLifecycle {
    fn new() -> Self {
        Self {
            inner: Mutex::new(ProcessPhase::Starting),
            changed: Condvar::new(),
        }
    }

    fn state(&self) -> MediaProcessState {
        match &*lock_unpoisoned(&self.inner) {
            ProcessPhase::Terminal(state) => state.clone(),
            ProcessPhase::Starting | ProcessPhase::CancelRequested { starting: true } => {
                MediaProcessState::Starting
            }
            _ => MediaProcessState::Running,
        }
    }

    fn request_cancel(&self) -> bool {
        let mut phase = lock_unpoisoned(&self.inner);
        let starting = match *phase {
            ProcessPhase::Starting => true,
            ProcessPhase::Running => false,
            _ => return false,
        };
        *phase = ProcessPhase::CancelRequested { starting };
        self.changed.notify_all();
        true
    }

    fn cancel_requested(&self) -> bool {
        matches!(
            *lock_unpoisoned(&self.inner),
            ProcessPhase::CancelRequested { .. }
        )
    }

    fn acknowledge_start(&self) -> bool {
        let mut phase = lock_unpoisoned(&self.inner);
        if !matches!(*phase, ProcessPhase::Starting) {
            return false;
        }
        *phase = ProcessPhase::Running;
        self.changed.notify_all();
        true
    }

    // Only called after any child and readers created during startup have stopped.
    fn settle_start(&self, error: MediaProcessStartError) {
        let mut phase = lock_unpoisoned(&self.inner);
        let state = if matches!(*phase, ProcessPhase::CancelRequested { .. }) {
            MediaProcessState::Cancelled
        } else {
            MediaProcessState::Failed(MediaProcessFailure::Start(error))
        };
        *phase = ProcessPhase::Terminal(state);
        self.changed.notify_all();
    }

    fn wait_for_poll(&self) {
        let phase = lock_unpoisoned(&self.inner);
        let _ = self
            .changed
            .wait_timeout_while(phase, PROCESS_POLL_INTERVAL, |phase| {
                matches!(phase, ProcessPhase::Running)
            });
    }

    fn poll_owned_child(&self, child: &mut Child) -> ChildPoll {
        let mut phase = lock_unpoisoned(&self.inner);
        let (state, poll) = match *phase {
            ProcessPhase::CancelRequested { .. } => {
                (MediaProcessState::Cancelled, ChildPoll::CancelClaimed)
            }
            ProcessPhase::Running => match child.try_wait() {
                Ok(Some(status)) => (
                    if status.success() {
                        MediaProcessState::Completed
                    } else {
                        MediaProcessState::Failed(MediaProcessFailure::Exit(status.code()))
                    },
                    ChildPoll::TerminalClaimed,
                ),
                Ok(None) => return ChildPoll::Running,
                Err(error) => (
                    MediaProcessState::Failed(MediaProcessFailure::Io(error.kind())),
                    ChildPoll::IoFailureClaimed,
                ),
            },
            _ => return ChildPoll::TerminalClaimed,
        };
        *phase = ProcessPhase::Draining(state);
        self.changed.notify_all();
        poll
    }

    fn publish_terminal_claim(&self, reader_error: Option<io::ErrorKind>) -> bool {
        let mut phase = lock_unpoisoned(&self.inner);
        let ProcessPhase::Draining(state) = &*phase else {
            return false;
        };
        let state = match (state, reader_error) {
            (MediaProcessState::Completed, Some(kind)) => {
                MediaProcessState::Failed(MediaProcessFailure::Io(kind))
            }
            _ => state.clone(),
        };
        *phase = ProcessPhase::Terminal(state);
        self.changed.notify_all();
        true
    }

    #[cfg(test)]
    fn wait_for_terminal_claim(&self, timeout: Duration) -> Option<MediaProcessState> {
        let phase = lock_unpoisoned(&self.inner);
        let (phase, _) = self
            .changed
            .wait_timeout_while(phase, timeout, |phase| {
                matches!(
                    phase,
                    ProcessPhase::Starting
                        | ProcessPhase::Running
                        | ProcessPhase::CancelRequested { .. }
                )
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match &*phase {
            ProcessPhase::Draining(state) | ProcessPhase::Terminal(state) => Some(state.clone()),
            _ => None,
        }
    }

    #[cfg(test)]
    fn wait_for_terminal(&self, timeout: Duration) -> MediaProcessState {
        let phase = lock_unpoisoned(&self.inner);
        let (phase, _) = self
            .changed
            .wait_timeout_while(phase, timeout, |phase| {
                !matches!(phase, ProcessPhase::Terminal(_))
            })
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match &*phase {
            ProcessPhase::Terminal(state) => state.clone(),
            ProcessPhase::Starting | ProcessPhase::CancelRequested { starting: true } => {
                MediaProcessState::Starting
            }
            _ => MediaProcessState::Running,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildPoll {
    Running,
    CancelClaimed,
    TerminalClaimed,
    IoFailureClaimed,
}

#[derive(Debug)]
struct BoundedDiagnostic {
    limit: usize,
    bytes: Vec<u8>,
    truncated: bool,
}

impl BoundedDiagnostic {
    fn new(limit: usize) -> Self {
        Self {
            limit,
            bytes: Vec::with_capacity(limit.min(4096)),
            truncated: false,
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if self.limit == 0 || bytes.is_empty() {
            return;
        }

        self.truncated |= bytes.len() > self.limit.saturating_sub(self.bytes.len());
        if bytes.len() >= self.limit {
            self.bytes.clear();
            self.bytes
                .extend_from_slice(&bytes[bytes.len() - self.limit..]);
            return;
        }

        let required = self.bytes.len() + bytes.len();
        if required > self.limit {
            let remove = required - self.limit;
            self.bytes.drain(..remove);
        }
        self.bytes.extend_from_slice(bytes);
    }

    fn as_lossy_string(&self) -> String {
        let text = String::from_utf8_lossy(&self.bytes);
        let mut start = text.len().saturating_sub(self.limit);
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text[start..].to_owned()
    }
}

struct WorkerChannels {
    stdout_tx: SyncSender<String>,
    stderr_tx: SyncSender<String>,
    progress: Arc<Mutex<Option<MediaProgress>>>,
    startup_tx: Option<SyncSender<Result<(), MediaProcessStartError>>>,
}

fn run_worker(
    command: MediaProcessCommand,
    lifecycle: Arc<ProcessLifecycle>,
    captured_stdout: Arc<Mutex<BoundedDiagnostic>>,
    diagnostics: Arc<Mutex<BoundedDiagnostic>>,
    wake: MediaProcessWake,
    spawn: impl FnOnce(&MediaProcessCommand) -> io::Result<Child>,
    channels: WorkerChannels,
) {
    let WorkerChannels {
        stdout_tx,
        stderr_tx,
        progress,
        startup_tx,
    } = channels;
    let fail_start = |error: MediaProcessStartError| {
        lifecycle.settle_start(error.clone());
        if let Some(sender) = &startup_tx {
            let _ = sender.send(Err(error));
        } else {
            wake.notify(MediaProcessEvent::Terminal);
        }
    };
    if lifecycle.cancel_requested() {
        fail_start(MediaProcessStartError::WorkerTerminatedBeforeStart);
        return;
    }
    // The launcher can be held or fail independently of the caller.
    let mut child = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| spawn(&command)))
    {
        Ok(Ok(child)) => child,
        Ok(Err(error)) => {
            fail_start(MediaProcessStartError::ProcessLaunchFailed(error.kind()));
            return;
        }
        Err(_) => {
            fail_start(MediaProcessStartError::WorkerTerminatedBeforeStart);
            return;
        }
    };
    if lifecycle.cancel_requested() {
        stop_owned_child(&mut child);
        fail_start(MediaProcessStartError::WorkerTerminatedBeforeStart);
        return;
    }

    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        stop_owned_child(&mut child);
        fail_start(MediaProcessStartError::StreamReaderLaunchFailed(
            io::ErrorKind::InvalidInput,
        ));
        return;
    };

    let stdout_progress = (command.progress_source == ProcessProgressSource::Stdout)
        .then(|| ProgressReader::new(Arc::clone(&progress), wake.clone()));
    let stderr_progress = (command.progress_source == ProcessProgressSource::Stderr)
        .then(|| ProgressReader::new(Arc::clone(&progress), wake.clone()));

    let stdout_capture = (command.captured_stdout_limit > 0).then_some(captured_stdout);
    let stdout_reader =
        match spawn_stream_reader("stdout", stdout, stdout_tx, stdout_progress, stdout_capture) {
            Ok(reader) => reader,
            Err(error) => {
                stop_owned_child(&mut child);
                fail_start(MediaProcessStartError::StreamReaderLaunchFailed(
                    error.kind(),
                ));
                return;
            }
        };

    let stderr_reader = match spawn_stream_reader(
        "stderr",
        stderr,
        stderr_tx,
        stderr_progress,
        Some(diagnostics),
    ) {
        Ok(reader) => reader,
        Err(error) => {
            stop_owned_child(&mut child);
            let _ = stdout_reader.join();
            fail_start(MediaProcessStartError::StreamReaderLaunchFailed(
                error.kind(),
            ));
            return;
        }
    };

    if lifecycle.acknowledge_start() {
        if let Some(sender) = startup_tx {
            if sender.send(Ok(())).is_err() {
                lifecycle.request_cancel();
            }
        } else {
            // A consumer callback must not unwind past an owned child.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                wake.notify(MediaProcessEvent::Started);
            }));
        }
    }

    run_owned_child(&mut child, &lifecycle);

    let stdout_error = reader_error(stdout_reader);
    let stderr_error = reader_error(stderr_reader);
    if lifecycle.publish_terminal_claim(stdout_error.or(stderr_error)) {
        wake.notify(MediaProcessEvent::Terminal);
    }
}

fn spawn_child(command: &MediaProcessCommand) -> io::Result<Child> {
    background_command(&command.program)
        .args(&command.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
}

fn run_owned_child(child: &mut Child, lifecycle: &ProcessLifecycle) {
    loop {
        match lifecycle.poll_owned_child(child) {
            ChildPoll::Running => lifecycle.wait_for_poll(),
            ChildPoll::CancelClaimed | ChildPoll::IoFailureClaimed => {
                stop_owned_child(child);
                return;
            }
            ChildPoll::TerminalClaimed => return,
        }
    }
}

fn stop_owned_child(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn spawn_stream_reader<R>(
    name: &str,
    stream: R,
    output_tx: SyncSender<String>,
    progress: Option<ProgressReader>,
    diagnostics: Option<Arc<Mutex<BoundedDiagnostic>>>,
) -> io::Result<JoinHandle<io::Result<()>>>
where
    R: Read + Send + 'static,
{
    thread::Builder::new()
        .name(format!("apollo-media-{name}"))
        .spawn(move || read_stream(stream, output_tx, progress, diagnostics))
}

fn reader_error(reader: JoinHandle<io::Result<()>>) -> Option<io::ErrorKind> {
    match reader.join() {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(error.kind()),
        Err(_) => Some(io::ErrorKind::Other),
    }
}

fn read_stream<R: Read>(
    mut stream: R,
    output_tx: SyncSender<String>,
    mut progress: Option<ProgressReader>,
    diagnostics: Option<Arc<Mutex<BoundedDiagnostic>>>,
) -> io::Result<()> {
    let mut chunk = [0_u8; STREAM_READ_CHUNK_BYTES];
    let mut line = Vec::with_capacity(LIVE_OUTPUT_MESSAGE_LIMIT_BYTES.min(STREAM_READ_CHUNK_BYTES));
    let mut fragmented = false;

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => {
                emit_stream_eof(&mut line, &output_tx);
                return Ok(());
            }
            Ok(read) => {
                let bytes = &chunk[..read];
                if let Some(diagnostics) = diagnostics.as_ref() {
                    lock_unpoisoned(diagnostics).push(bytes);
                }

                consume_stream_bytes(bytes, &mut line, &mut fragmented, &output_tx, &mut progress);
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

fn consume_stream_bytes(
    mut bytes: &[u8],
    line: &mut Vec<u8>,
    fragmented: &mut bool,
    output_tx: &SyncSender<String>,
    progress: &mut Option<ProgressReader>,
) {
    while let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
        append_stream_fragment(&bytes[..newline], line, fragmented, output_tx, progress);
        emit_stream_line(line, fragmented, output_tx, progress);
        bytes = &bytes[newline + 1..];
    }

    append_stream_fragment(bytes, line, fragmented, output_tx, progress);
}

fn append_stream_fragment(
    mut bytes: &[u8],
    line: &mut Vec<u8>,
    fragmented: &mut bool,
    output_tx: &SyncSender<String>,
    progress: &mut Option<ProgressReader>,
) {
    while !bytes.is_empty() {
        if line.len() == LIVE_OUTPUT_MESSAGE_LIMIT_BYTES {
            emit_stream_message(line, output_tx);
            if let Some(reader) = progress.as_mut() {
                reader.parser.invalidate_report();
            }
            line.clear();
            *fragmented = true;
        }

        let available = LIVE_OUTPUT_MESSAGE_LIMIT_BYTES - line.len();
        let take = available.min(bytes.len());
        line.extend_from_slice(&bytes[..take]);
        bytes = &bytes[take..];
    }
}

fn emit_stream_line(
    line: &mut Vec<u8>,
    fragmented: &mut bool,
    output_tx: &SyncSender<String>,
    progress: &mut Option<ProgressReader>,
) {
    if line.last() == Some(&b'\r') {
        line.pop();
    }

    if !line.is_empty() || !*fragmented {
        if !*fragmented && let Some(reader) = progress.as_mut() {
            reader.push_line(line);
        }
        emit_stream_message(line, output_tx);
    }

    line.clear();
    *fragmented = false;
}

fn emit_stream_eof(line: &mut Vec<u8>, output_tx: &SyncSender<String>) {
    if !line.is_empty() {
        emit_stream_message(line, output_tx);
        line.clear();
    }
}

fn emit_stream_message(bytes: &[u8], output_tx: &SyncSender<String>) {
    let text = String::from_utf8_lossy(bytes).into_owned();
    let _ = try_send_bounded(output_tx, text);
}

struct ProgressReader {
    parser: MediaProgressParser,
    latest: Arc<Mutex<Option<MediaProgress>>>,
    wake: MediaProcessWake,
}

impl ProgressReader {
    fn new(latest: Arc<Mutex<Option<MediaProgress>>>, wake: MediaProcessWake) -> Self {
        Self {
            parser: MediaProgressParser::new(None),
            latest,
            wake,
        }
    }

    fn push_line(&mut self, bytes: &[u8]) {
        let Ok(line) = std::str::from_utf8(bytes) else {
            self.parser.invalidate_report();
            return;
        };
        if let Some(report) = self.parser.push_line(line) {
            // Publish before waking. At most one unread report and one outstanding
            // progress notification; terminal notifications are independent.
            let was_empty = lock_unpoisoned(&self.latest).replace(report).is_none();
            if was_empty {
                self.wake.notify(MediaProcessEvent::Progress);
            }
        }
    }
}

fn try_send_bounded(sender: &SyncSender<String>, value: String) -> bool {
    match sender.try_send(value) {
        Ok(()) => true,
        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
    }
}

fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use std::{
        io::{self, Read},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc::sync_channel,
        },
        time::Duration,
    };

    use super::{
        BoundedDiagnostic, LIVE_OUTPUT_MESSAGE_LIMIT_BYTES, MediaProcess, MediaProcessCommand,
        MediaProcessEvent, MediaProcessFailure, MediaProcessStartError, MediaProcessState,
        MediaProcessWake, ProcessProgressSource, ProgressReader, STREAM_READ_CHUNK_BYTES,
        lock_unpoisoned, read_stream,
    };

    const TEST_TIMEOUT: Duration = Duration::from_secs(10);

    #[test]
    fn asynchronous_launch_acknowledges_only_after_the_held_launcher_returns() {
        let (entered_tx, entered_rx) = sync_channel(1);
        let (release_tx, release_rx) = sync_channel(1);
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let process = MediaProcess::launch(
            shell_command(long_running_script()),
            MediaProcessWake::new(move |event| {
                let _ = event_tx.send(event);
            }),
            None,
            move |command| {
                entered_tx.send(()).unwrap();
                release_rx
                    .recv_timeout(TEST_TIMEOUT)
                    .map_err(io::Error::other)?;
                super::spawn_child(command)
            },
        )
        .unwrap();
        entered_rx.recv_timeout(TEST_TIMEOUT).unwrap();
        assert_eq!(process.state(), MediaProcessState::Starting);
        assert!(event_rx.try_recv().is_err());
        release_tx.send(()).unwrap();
        assert_eq!(
            event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            MediaProcessEvent::Started
        );
        assert_eq!(process.state(), MediaProcessState::Running);
        assert!(process.cancel());
        assert_eq!(
            event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            MediaProcessEvent::Terminal
        );
        assert_eq!(process.state(), MediaProcessState::Cancelled);
        assert!(!process.cancel());
    }

    #[test]
    fn cancellation_during_startup_settles_after_the_launcher_and_child_are_released() {
        for create_before_hold in [false, true] {
            let (entered_tx, entered_rx) = sync_channel(1);
            let (release_tx, release_rx) = sync_channel(1);
            let (event_tx, event_rx) = std::sync::mpsc::channel();
            let process = MediaProcess::launch(
                shell_command(long_running_script()),
                MediaProcessWake::new(move |event| {
                    let _ = event_tx.send(event);
                }),
                None,
                move |command| {
                    let mut child = if create_before_hold {
                        Some(super::spawn_child(command)?)
                    } else {
                        None
                    };
                    entered_tx.send(()).unwrap();
                    if let Err(error) = release_rx.recv_timeout(TEST_TIMEOUT) {
                        if let Some(child) = child.as_mut() {
                            super::stop_owned_child(child);
                        }
                        return Err(io::Error::other(error));
                    }
                    match child {
                        Some(child) => Ok(child),
                        None => super::spawn_child(command),
                    }
                },
            )
            .unwrap();
            entered_rx.recv_timeout(TEST_TIMEOUT).unwrap();
            assert_eq!(process.state(), MediaProcessState::Starting);
            assert!(process.cancel());
            assert!(!process.cancel());
            assert!(!process.state().is_terminal());
            assert!(event_rx.try_recv().is_err());
            release_tx.send(()).unwrap();
            assert_eq!(
                event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
                MediaProcessEvent::Terminal
            );
            assert_eq!(process.state(), MediaProcessState::Cancelled);
            assert!(event_rx.try_recv().is_err());
        }
    }

    #[test]
    fn asynchronous_startup_failures_publish_typed_terminal_errors() {
        let directory = tempfile::tempdir().unwrap();
        let missing = directory.path().join("missing-executable");
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let process = MediaProcess::launch_with_wake(
            MediaProcessCommand::new(missing),
            MediaProcessWake::new(move |event| {
                let _ = event_tx.send(event);
            }),
        )
        .unwrap();
        assert_eq!(
            event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            MediaProcessEvent::Terminal
        );
        assert_eq!(
            process.state(),
            MediaProcessState::Failed(MediaProcessFailure::Start(
                MediaProcessStartError::ProcessLaunchFailed(io::ErrorKind::NotFound)
            ))
        );

        // A child without the required pipes must be reaped before startup fails.
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let process = MediaProcess::launch(
            shell_command(long_running_script()),
            MediaProcessWake::new(move |event| {
                let _ = event_tx.send(event);
            }),
            None,
            |command| {
                super::background_command(command.program())
                    .args(command.arguments())
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
            },
        )
        .unwrap();
        assert_eq!(
            event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            MediaProcessEvent::Terminal
        );
        assert_eq!(
            process.state(),
            MediaProcessState::Failed(MediaProcessFailure::Start(
                MediaProcessStartError::StreamReaderLaunchFailed(io::ErrorKind::InvalidInput)
            ))
        );
        assert!(!process.cancel());
    }

    #[test]
    fn retiring_a_held_startup_keeps_cleanup_owned_by_the_worker() {
        let (entered_tx, entered_rx) = sync_channel(1);
        let (release_tx, release_rx) = sync_channel(1);
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let process = MediaProcess::launch(
            shell_command(long_running_script()),
            MediaProcessWake::new(move |event| {
                let _ = event_tx.send(event);
            }),
            None,
            move |command| {
                entered_tx.send(()).unwrap();
                release_rx
                    .recv_timeout(TEST_TIMEOUT)
                    .map_err(io::Error::other)?;
                super::spawn_child(command)
            },
        )
        .unwrap();
        entered_rx.recv_timeout(TEST_TIMEOUT).unwrap();
        let lifecycle = Arc::clone(&process.lifecycle);
        drop(process);
        assert_eq!(lifecycle.state(), MediaProcessState::Starting);
        assert!(event_rx.try_recv().is_err());
        release_tx.send(()).unwrap();
        assert_eq!(
            event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            MediaProcessEvent::Terminal
        );
        assert_eq!(lifecycle.state(), MediaProcessState::Cancelled);
    }

    #[test]
    fn successful_process_completes_and_exposes_stdout_and_progress() {
        let process = MediaProcess::start(
            shell_command(progress_script(false)).progress_source(ProcessProgressSource::Stdout),
        )
        .expect("helper process should start");

        assert_eq!(wait_for_process(&process), MediaProcessState::Completed);
        assert_eq!(
            drain(process.stdout_channel()),
            ["out_time_us=1000000", "progress=end"]
        );
        assert_eq!(
            process.take_progress().unwrap().processed,
            Some(Duration::from_secs(1))
        );
        assert!(drain(process.stderr_channel()).is_empty());
        assert!(process.captured_stdout_bytes().is_empty());
    }

    #[test]
    fn optional_stdout_capture_is_bounded_and_available_after_settlement() {
        let process = MediaProcess::start(shell_command(success_script()).captured_stdout_limit(5))
            .expect("helper process should start");

        assert_eq!(wait_for_process(&process), MediaProcessState::Completed);
        assert!(matches!(
            process.captured_stdout_bytes().as_slice(),
            b"line\n" | b"ine\r\n"
        ));
    }

    #[test]
    fn successful_process_wakes_for_progress_and_terminal_settlement() {
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let wake = MediaProcessWake::new(move |event| {
            let _ = event_tx.send(event);
        });
        let process = MediaProcess::start_with_wake(
            shell_command(progress_script(false)).progress_source(ProcessProgressSource::Stdout),
            wake,
        )
        .expect("helper process should start");

        assert_eq!(wait_for_process(&process), MediaProcessState::Completed);
        assert_eq!(
            event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            MediaProcessEvent::Progress
        );
        assert_eq!(
            event_rx.recv_timeout(TEST_TIMEOUT).unwrap(),
            MediaProcessEvent::Terminal
        );
        assert!(event_rx.try_recv().is_err());
    }

    #[test]
    fn non_zero_exit_settles_as_failed_and_retains_stderr() {
        let process = MediaProcess::start(shell_command(failure_script()))
            .expect("helper process should start");

        assert_eq!(
            wait_for_process(&process),
            MediaProcessState::Failed(MediaProcessFailure::Exit(Some(7)))
        );
        assert_eq!(drain(process.stderr_channel()), ["failure-detail"]);
        assert!(process.diagnostic_stderr().contains("failure-detail"));
    }

    #[test]
    fn cancellation_terminates_the_owned_child_and_settles_cancelled() {
        let process = MediaProcess::start(shell_command(long_running_script()))
            .expect("helper process should start");

        assert!(process.cancel());
        assert!(!process.cancel());
        assert_eq!(wait_for_process(&process), MediaProcessState::Cancelled);
        assert!(!process.cancel());
        assert!(!process.lifecycle.publish_terminal_claim(None));
    }

    #[test]
    fn dropping_the_owner_cancels_the_running_child() {
        let process = MediaProcess::start(shell_command(long_running_script()))
            .expect("helper process should start");
        let lifecycle = Arc::clone(&process.lifecycle);

        drop(process);

        assert_eq!(
            lifecycle.wait_for_terminal(TEST_TIMEOUT),
            MediaProcessState::Cancelled
        );
    }

    #[test]
    fn stderr_is_streamed_and_captured_for_successful_processes() {
        let process = MediaProcess::start(shell_command(stderr_success_script()))
            .expect("helper process should start");

        assert_eq!(wait_for_process(&process), MediaProcessState::Completed);
        assert_eq!(drain(process.stderr_channel()), ["diagnostic-one"]);
        assert_eq!(process.diagnostic_stderr().trim(), "diagnostic-one");
    }

    #[test]
    fn stream_reader_bounds_newline_free_stderr_and_progress_without_shell() {
        const PAYLOAD_BYTES: usize = LIVE_OUTPUT_MESSAGE_LIMIT_BYTES * 32;

        let max_read_request = Arc::new(AtomicUsize::new(0));
        let diagnostics = Arc::new(Mutex::new(BoundedDiagnostic::new(64)));
        let reader = TrackingRead::new(PAYLOAD_BYTES, Arc::clone(&max_read_request));
        let (stderr_tx, stderr_rx) = sync_channel(OUTPUT_CHANNEL_CAPACITY_FOR_TEST);
        let latest = Arc::new(Mutex::new(None));

        read_stream(
            reader,
            stderr_tx,
            Some(ProgressReader::new(
                Arc::clone(&latest),
                MediaProcessWake::default(),
            )),
            Some(Arc::clone(&diagnostics)),
        )
        .unwrap();

        assert!(max_read_request.load(Ordering::Relaxed) <= STREAM_READ_CHUNK_BYTES);

        let stderr_messages = drain(&stderr_rx);
        assert!(!stderr_messages.is_empty());
        assert!(
            stderr_messages
                .iter()
                .all(|message| message.len() <= LIVE_OUTPUT_MESSAGE_LIMIT_BYTES)
        );

        assert!(lock_unpoisoned(&latest).is_none());

        let diagnostic = lock_unpoisoned(&diagnostics).as_lossy_string();
        assert_eq!(diagnostic.len(), 64);
        assert!(diagnostic.ends_with("TAIL-MARKER"));
    }

    #[test]
    fn latest_complete_report_survives_backpressure_and_truncated_tail() {
        let latest = Arc::new(Mutex::new(None));
        let (output_tx, output_rx) = sync_channel(1);
        let wakes = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&wakes);
        let wake = MediaProcessWake::new(move |event| {
            assert_eq!(event, MediaProcessEvent::Progress);
            observed.fetch_add(1, Ordering::Relaxed);
        });
        let mut input = String::new();
        for frame in 1..=1000 {
            input.push_str(&format!(
                "frame={frame}\nout_time_us={}\nprogress=continue\n",
                frame * 1000
            ));
        }
        // A partial report, even with an unterminated marker, must not be accepted.
        input.push_str("frame=9999\nout_time_us=99999999\nprogress=end");
        read_stream(
            input.as_bytes(),
            output_tx,
            Some(ProgressReader::new(Arc::clone(&latest), wake)),
            None,
        )
        .unwrap();
        assert_eq!(drain(&output_rx), ["frame=1"]);
        let report = lock_unpoisoned(&latest).take().unwrap();
        assert_eq!(report.frame, Some(1000));
        assert_eq!(report.processed, Some(Duration::from_secs(1)));
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn oversized_line_cannot_publish_a_partial_report() {
        let latest = Arc::new(Mutex::new(None));
        let (output_tx, _) = sync_channel(1);
        let mut input = String::from("out_time_us=9000000\n");
        input.push_str(&"x".repeat(LIVE_OUTPUT_MESSAGE_LIMIT_BYTES + 1));
        input.push_str("\nprogress=continue\nout_time_us=1000000\nprogress=end\n");
        read_stream(
            input.as_bytes(),
            output_tx,
            Some(ProgressReader::new(
                Arc::clone(&latest),
                MediaProcessWake::default(),
            )),
            None,
        )
        .unwrap();
        assert_eq!(
            lock_unpoisoned(&latest).take().unwrap().processed,
            Some(Duration::from_secs(1))
        );
    }

    #[test]
    fn reader_failure_cannot_report_successful_process_completion() {
        let (terminal_tx, terminal_rx) = std::sync::mpsc::channel();
        let wake = MediaProcessWake::new(move |event| match event {
            MediaProcessEvent::Started | MediaProcessEvent::Exited => {
                unreachable!("raw synchronous process has no startup or settlement wake")
            }
            MediaProcessEvent::Progress => panic!("simulated stream reader failure"),
            MediaProcessEvent::Terminal => {
                let _ = terminal_tx.send(());
            }
        });
        let process = MediaProcess::start_with_wake(
            shell_command(progress_script(false)).progress_source(ProcessProgressSource::Stdout),
            wake,
        )
        .unwrap();
        terminal_rx.recv_timeout(TEST_TIMEOUT).unwrap();
        assert_eq!(
            process.state(),
            MediaProcessState::Failed(MediaProcessFailure::Io(io::ErrorKind::Other))
        );
        assert!(!process.cancel());
    }

    #[test]
    fn malformed_utf8_does_not_expand_retained_diagnostic_past_limit() {
        let mut diagnostic = BoundedDiagnostic::new(16);
        diagnostic.push(&[0xff; 32]);
        diagnostic.push(b"tail");
        let text = diagnostic.as_lossy_string();
        assert!(text.len() <= 16);
        assert!(text.ends_with("tail"));
    }

    #[test]
    fn missing_executable_returns_typed_launch_error() {
        let missing = std::env::temp_dir().join(format!(
            "apollo-missing-media-process-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&missing);

        let error = MediaProcess::start(MediaProcessCommand::new(missing))
            .err()
            .expect("missing executable must fail startup");

        assert_eq!(
            error,
            MediaProcessStartError::ProcessLaunchFailed(std::io::ErrorKind::NotFound)
        );
    }

    #[test]
    fn child_exit_claim_during_reader_drain_rejects_cancellation() {
        for (script, expected, progress_source) in [
            (
                progress_script(false),
                MediaProcessState::Completed,
                ProcessProgressSource::Stdout,
            ),
            (
                progress_script(true),
                MediaProcessState::Failed(MediaProcessFailure::Exit(Some(7))),
                ProcessProgressSource::Stderr,
            ),
        ] {
            let (entered_tx, entered_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let release_rx = Mutex::new(release_rx);
            let wake = MediaProcessWake::new(move |event| {
                if event == MediaProcessEvent::Progress {
                    let _ = entered_tx.send(());
                    let _ = release_rx.lock().unwrap().recv_timeout(TEST_TIMEOUT * 3);
                }
            });
            let process = MediaProcess::start_with_wake(
                shell_command(script).progress_source(progress_source),
                wake,
            )
            .expect("helper process should start");
            entered_rx
                .recv_timeout(TEST_TIMEOUT)
                .expect("reader did not receive output");
            assert_eq!(
                process.lifecycle.wait_for_terminal_claim(TEST_TIMEOUT),
                Some(expected.clone())
            );
            assert_eq!(process.state(), MediaProcessState::Running);
            assert!(!process.cancel());
            release_tx.send(()).unwrap();
            assert_eq!(wait_for_process(&process), expected);
            assert!(!process.cancel());
            assert!(!process.lifecycle.publish_terminal_claim(None));
        }
    }

    const OUTPUT_CHANNEL_CAPACITY_FOR_TEST: usize = 64;

    struct TrackingRead {
        remaining_x: usize,
        tail: &'static [u8],
        tail_offset: usize,
        max_read_request: Arc<AtomicUsize>,
    }

    impl TrackingRead {
        fn new(total_bytes: usize, max_read_request: Arc<AtomicUsize>) -> Self {
            let tail = b"TAIL-MARKER";
            assert!(total_bytes > tail.len());
            Self {
                remaining_x: total_bytes - tail.len(),
                tail,
                tail_offset: 0,
                max_read_request,
            }
        }
    }

    impl Read for TrackingRead {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.max_read_request
                .fetch_max(buffer.len(), Ordering::Relaxed);

            if buffer.is_empty() {
                return Ok(0);
            }

            if self.remaining_x > 0 {
                let count = self.remaining_x.min(buffer.len());
                buffer[..count].fill(b'x');
                self.remaining_x -= count;
                return Ok(count);
            }

            if self.tail_offset < self.tail.len() {
                let remaining = &self.tail[self.tail_offset..];
                let count = remaining.len().min(buffer.len());
                buffer[..count].copy_from_slice(&remaining[..count]);
                self.tail_offset += count;
                return Ok(count);
            }

            Ok(0)
        }
    }

    fn wait_for_process(process: &MediaProcess) -> MediaProcessState {
        process.lifecycle.wait_for_terminal(TEST_TIMEOUT)
    }

    fn drain(receiver: &std::sync::mpsc::Receiver<String>) -> Vec<String> {
        receiver.try_iter().collect()
    }

    fn shell_command(script: String) -> MediaProcessCommand {
        #[cfg(windows)]
        {
            MediaProcessCommand::new("cmd.exe").args(["/D", "/S", "/C", &script])
        }

        #[cfg(not(windows))]
        {
            MediaProcessCommand::new("sh").args(["-c", &script])
        }
    }

    fn success_script() -> String {
        #[cfg(windows)]
        {
            "echo stdout-line".to_owned()
        }
        #[cfg(not(windows))]
        {
            "printf 'stdout-line\\n'".to_owned()
        }
    }

    fn progress_script(fail: bool) -> String {
        #[cfg(windows)]
        {
            if fail {
                "1>&2 echo out_time_us=1000000&1>&2 echo progress=end&exit /b 7".to_owned()
            } else {
                "echo out_time_us=1000000&echo progress=end".to_owned()
            }
        }
        #[cfg(not(windows))]
        {
            if fail {
                "printf 'out_time_us=1000000\\nprogress=end\\n' >&2; exit 7".to_owned()
            } else {
                "printf 'out_time_us=1000000\\nprogress=end\\n'".to_owned()
            }
        }
    }

    fn failure_script() -> String {
        #[cfg(windows)]
        {
            "1>&2 echo failure-detail& exit /b 7".to_owned()
        }
        #[cfg(not(windows))]
        {
            "printf 'failure-detail\\n' >&2; exit 7".to_owned()
        }
    }

    fn stderr_success_script() -> String {
        #[cfg(windows)]
        {
            "1>&2 echo diagnostic-one".to_owned()
        }
        #[cfg(not(windows))]
        {
            "printf 'diagnostic-one\\n' >&2".to_owned()
        }
    }

    fn long_running_script() -> String {
        #[cfg(windows)]
        {
            "for /L %i in (1,1,2147483647) do @rem".to_owned()
        }
        #[cfg(not(windows))]
        {
            "exec sleep 60".to_owned()
        }
    }
}
