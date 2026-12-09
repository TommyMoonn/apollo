//! Renderer-independent interactive frame state and worker ownership.
use crate::frame_capture::{
    clipboard::{
        CopyFrameCompletion, CopyFrameError, CopyFrameExtractionOwner, CopyFrameRequest,
        CopyFrameWorker,
    },
    draft::FrameCaptureDraft,
    frame_index::{
        FrameDirection, FrameIndexCompletion, FrameIndexError, FrameIndexQueryOwner,
        FrameIndexRequest, FrameIndexState, FrameNavigation, FrameNavigator, FrameStep,
    },
    model::{FrameCaptureDefaults, FramePosition},
    preview::{
        FramePreview, PREVIEW_DEBOUNCE, PreviewCompletion, PreviewExtractionError,
        PreviewExtractionOwner, PreviewImage, PreviewRequest, decode_preview_png,
    },
};
#[cfg(any(windows, test))]
use crate::frame_capture::{
    model::ResolvedFramePosition,
    playback::{PREVIEW_LOOKAHEAD, PlaybackEvent, PlaybackHistory, PlaybackOwner},
};
use crate::media::{
    error::MediaError,
    intake::SourceIdentity,
    model::MediaFile,
    process::{MediaProcessStartError, MediaProcessWake},
    tools::MediaTools,
};
use std::{
    collections::VecDeque,
    io,
    ops::{Deref, DerefMut},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::Instant,
};
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameNavigationAvailability {
    pub previous: bool,
    pub next: bool,
    pub loading: bool,
    pub failed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PositionSettle {
    Debounced,
    Immediate,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FrameCopyStatus {
    #[default]
    Idle,
    Copying,
    Copied,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrameCaptureEditorState {
    pub(crate) selection: FrameCaptureDraft,
    pub(crate) session_id: u64,
    pub(crate) source_identity: Option<SourceIdentity>,
    pub(crate) preview: FramePreview<PreviewImage>,
    pub(crate) frame_navigator: FrameNavigator,
    pub(crate) frame_index_due: Option<(FramePosition, Instant)>,
    pub(crate) pending_step: Option<PendingFrameStep>,
    queued_steps: VecDeque<(FrameDirection, FrameStep)>,
    pub(crate) step_error: Option<FrameIndexError>,
    pub(crate) copy_status: FrameCopyStatus,
    pub(crate) playback_error: Option<String>,
}

impl FrameCaptureEditorState {
    pub(crate) fn new(
        session_id: u64,
        source_identity: Option<SourceIdentity>,
        media: &MediaFile,
    ) -> Self {
        Self::seeded(
            session_id,
            source_identity,
            media,
            FrameCaptureDefaults::default(),
        )
    }

    pub(crate) fn seeded(
        session_id: u64,
        source_identity: Option<SourceIdentity>,
        media: &MediaFile,
        defaults: FrameCaptureDefaults,
    ) -> Self {
        Self {
            selection: FrameCaptureDraft::seeded(media, defaults),
            session_id,
            source_identity,
            preview: FramePreview::default(),
            frame_navigator: FrameNavigator::default(),
            frame_index_due: None,
            pending_step: None,
            queued_steps: VecDeque::new(),
            step_error: None,
            copy_status: FrameCopyStatus::Idle,
            playback_error: None,
        }
    }

    pub(crate) fn hydrate(
        &mut self,
        media: &MediaFile,
        request: &crate::frame_capture::model::FrameCaptureRequest,
    ) {
        self.selection = FrameCaptureDraft::from_request(media, request);
    }
}

impl Deref for FrameCaptureEditorState {
    type Target = FrameCaptureDraft;

    fn deref(&self) -> &Self::Target {
        &self.selection
    }
}

impl DerefMut for FrameCaptureEditorState {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.selection
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PendingFrameStep {
    pub(crate) origin: FramePosition,
    pub(crate) direction: FrameDirection,
    cursor: FramePosition,
    remaining: usize,
    queries: usize,
    query_limit: usize,
}

pub(crate) fn frame_navigation_availability(
    media: &MediaFile,
    editor: &FrameCaptureEditorState,
) -> FrameNavigationAvailability {
    if editor.source_identity.is_none() {
        return FrameNavigationAvailability {
            previous: false,
            next: false,
            loading: false,
            failed: false,
        };
    }
    let Some(position) = editor.selection.valid_position(media) else {
        return FrameNavigationAvailability {
            previous: false,
            next: false,
            loading: false,
            failed: false,
        };
    };
    let loading = editor.frame_index_due.is_some()
        || matches!(
            editor.frame_navigator.state(),
            FrameIndexState::Loading { .. }
        );
    let failed = matches!(
        editor.frame_navigator.state(),
        FrameIndexState::Failed { .. }
    );
    let step = editor.selection.step();
    let previous = !matches!(
        editor
            .frame_navigator
            .navigate(position, FrameDirection::Previous, step),
        FrameNavigation::Boundary
    );
    let next = !matches!(
        editor
            .frame_navigator
            .navigate(position, FrameDirection::Next, step),
        FrameNavigation::Boundary
    );
    FrameNavigationAvailability {
        previous,
        next,
        loading,
        failed,
    }
}

pub(crate) struct FramePreviewDecode {
    pub(crate) session_id: u64,
    pub(crate) request: PreviewRequest,
    pub(crate) receiver: Receiver<Result<PreviewImage, PreviewExtractionError>>,
}

impl FramePreviewDecode {
    pub(crate) fn spawn(
        session_id: u64,
        request: PreviewRequest,
        bytes: Vec<u8>,
        wake: impl FnOnce() + Send + 'static,
    ) -> io::Result<Self> {
        Self::spawn_with(session_id, request, wake, move || {
            decode_preview_png(&bytes)
        })
    }

    pub(crate) fn spawn_with<F>(
        session_id: u64,
        request: PreviewRequest,
        wake: impl FnOnce() + Send + 'static,
        decode: F,
    ) -> io::Result<Self>
    where
        F: FnOnce() -> Result<PreviewImage, PreviewExtractionError> + Send + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("apollo-frame-preview-decode".to_owned())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode))
                    .unwrap_or_else(|_| {
                        Err(PreviewExtractionError::Decode(
                            "preview decode worker stopped unexpectedly".to_owned(),
                        ))
                    });
                let _ = sender.send(result);
                wake();
            })?;
        Ok(Self {
            session_id,
            request,
            receiver,
        })
    }
}

#[cfg(any(windows, test))]
enum PreviewStreamPurpose {
    Seek(PreviewRequest),
    ForwardStep { source: SourceIdentity },
}

#[cfg(any(windows, test))]
struct PreviewStream {
    purpose: PreviewStreamPurpose,
    origin: FramePosition,
    positions: Vec<ResolvedFramePosition>,
    decoded: usize,
    limit: usize,
}

#[cfg(any(windows, test))]
impl PreviewStream {
    fn new(purpose: PreviewStreamPurpose, origin: FramePosition) -> Self {
        Self {
            purpose,
            origin,
            positions: Vec::new(),
            decoded: 0,
            limit: PREVIEW_LOOKAHEAD,
        }
    }

    fn ordinal(&self, position: FramePosition) -> Option<usize> {
        use std::cmp::Ordering;
        if self.decoded == self.positions.len() && position == self.origin {
            return Some(1);
        }
        self.positions
            .iter()
            .position(|frame| frame.compare_position(position) == Ordering::Equal)
            .map(|index| self.decoded - self.positions.len() + index + 1)
    }

    // A manual timestamp means the first actual frame at or after it. Only
    // reuse pixels when this continuous decoded run proves that relationship.
    fn resolved_at(&self, position: FramePosition) -> Option<ResolvedFramePosition> {
        use std::cmp::Ordering;
        let FramePosition::Requested(requested) = position else {
            return None;
        };
        if !matches!(self.purpose, PreviewStreamPurpose::Seek(_)) {
            return None;
        }
        let covered = match self.origin {
            FramePosition::Requested(origin) => origin.milliseconds() <= requested.milliseconds(),
            FramePosition::Resolved(origin) => {
                origin.compare_position(position) != Ordering::Greater
            }
        };
        if !covered {
            return None;
        }
        let index = self
            .positions
            .partition_point(|frame| frame.compare_position(position) == Ordering::Less);
        self.positions.get(index).copied()
    }

    fn record(&mut self, position: ResolvedFramePosition) {
        self.decoded += 1;
        self.positions.push(position);
        if self.positions.len() > 256 {
            self.positions.drain(..128);
            self.origin = self.positions[0].into();
        }
    }

    fn grant(&mut self, owner: &PlaybackOwner, ordinal: usize) {
        let limit = ordinal.saturating_add(PREVIEW_LOOKAHEAD - 1);
        if limit > self.limit {
            owner.extend_preview(limit - self.limit);
            self.limit = limit;
        }
    }
}

#[cfg(any(windows, test))]
const MAX_QUEUED_STEPS: usize = 128;

#[derive(Default)]
pub(crate) struct FrameCaptureWork {
    #[cfg(any(windows, test))]
    playback: PlaybackOwner,
    #[cfg(any(windows, test))]
    preview_stream: PlaybackOwner,
    #[cfg(any(windows, test))]
    preview_stream_state: Option<PreviewStream>,
    pub(crate) frame_preview_extraction: PreviewExtractionOwner,
    pub(crate) frame_preview_decode: Option<FramePreviewDecode>,
    pub(crate) frame_index_query: FrameIndexQueryOwner,
    pub(crate) copy_frame_extraction: CopyFrameExtractionOwner,
    pub(crate) copy_frame_worker: Option<CopyFrameWorker>,
    copy_frame_session_id: Option<u64>,
    preview_session: Option<u64>,
    index_session: Option<u64>,
}

impl FrameCaptureEditorState {
    #[cfg(any(windows, test))]
    fn retain_playback_history(
        &mut self,
        media: &MediaFile,
        history: PlaybackHistory,
        end_reached: bool,
    ) {
        let PlaybackHistory { positions, frames } = history;
        // The selected preview remains authoritative. Warm exact decoded frames
        // on either side, including decoded-ahead and skipped presentation frames.
        if let crate::frame_capture::preview::PreviewState::Ready { request, .. } =
            self.preview.state()
        {
            let request = request.clone();
            for (position, image) in frames {
                self.preview.warm(&request, position, image);
            }
        }
        if let (Some(source), Some(first)) = (self.source_identity.as_ref(), positions.first()) {
            self.frame_navigator.record_decoded_run(
                source,
                media,
                (*first).into(),
                positions,
                end_reached,
            );
        }
    }

    pub(crate) fn retire_index(&mut self) {
        self.pending_step = None;
        self.queued_steps.clear();
        self.step_error = None;
        self.frame_navigator.invalidate();
        self.frame_index_due = None;
    }

    // Temporary navigation away retains already accepted pixels and neighborhoods.
    pub(crate) fn suspend_support(&mut self) {
        if matches!(
            self.preview.state(),
            crate::frame_capture::preview::PreviewState::Debouncing { .. }
                | crate::frame_capture::preview::PreviewState::Loading { .. }
        ) {
            self.preview.invalidate();
        }
        if matches!(
            self.frame_navigator.state(),
            FrameIndexState::Loading { .. }
        ) {
            self.frame_navigator.invalidate();
        }
        self.frame_index_due = None;
        self.pending_step = None;
        self.queued_steps.clear();
    }

    pub(crate) fn retire_support(&mut self) {
        self.preview.invalidate();
        self.retire_index();
    }

    pub(crate) fn schedule_preview(
        &mut self,
        media: &MediaFile,
        position: Option<FramePosition>,
        settle: PositionSettle,
        now: Instant,
    ) -> Option<Instant> {
        let source = self.source_identity.as_ref()?;
        let Some(position) = position else {
            self.preview.invalidate();
            return None;
        };
        match settle {
            PositionSettle::Debounced => self
                .preview
                .schedule_position(source, media, position, now)
                .map(|_| now + PREVIEW_DEBOUNCE),
            PositionSettle::Immediate => self
                .preview
                .schedule_position_immediately(source, media, position, now)
                .map(|_| now),
        }
    }

    pub(crate) fn accepts_preview(&self, session: u64, request: &PreviewRequest) -> bool {
        self.session_id == session
            && self.source_identity.as_ref() == Some(&request.source_identity)
            && self.preview.is_loading(request)
    }

    pub(crate) fn settle_preview(
        &mut self,
        session: u64,
        request: PreviewRequest,
        result: Result<PreviewImage, PreviewExtractionError>,
    ) -> bool {
        self.accepts_preview(session, &request) && self.preview.settle(request, result)
    }

    pub(crate) fn take_due_index(&mut self, now: Instant) -> Option<FramePosition> {
        self.frame_index_due
            .filter(|(_, deadline)| now >= *deadline)?;
        self.frame_index_due.take().map(|(position, _)| position)
    }

    pub(crate) fn index_loading_at(&self, position: FramePosition) -> bool {
        matches!(self.frame_navigator.state(), FrameIndexState::Loading { request } if request.center == position && self.source_identity.as_ref() == Some(&request.source_identity))
    }

    pub(crate) fn schedule_index(
        &mut self,
        media: &MediaFile,
        position: FramePosition,
    ) -> Result<Option<FrameIndexRequest>, FrameIndexError> {
        let Some(source) = self.source_identity.as_ref() else {
            return Err(FrameIndexError::InvalidPosition);
        };
        self.frame_index_due = None;
        self.frame_navigator.schedule(source, media, position)
    }

    pub(crate) fn settle_index(
        &mut self,
        session: u64,
        request: FrameIndexRequest,
        result: Result<Vec<u8>, FrameIndexError>,
    ) -> bool {
        if self.session_id != session
            || self.source_identity.as_ref() != Some(&request.source_identity)
            || !self.frame_navigator.settle(request, result)
        {
            return false;
        }
        if matches!(self.frame_navigator.state(), FrameIndexState::Ready { .. }) {
            true
        } else {
            self.pending_step = None;
            self.queued_steps.clear();
            false
        }
    }

    pub(crate) fn request_step(
        &mut self,
        media: &MediaFile,
        direction: FrameDirection,
    ) -> Option<FrameNavigation> {
        self.request_step_by(media, direction, self.selection.step())
    }

    fn request_step_by(
        &mut self,
        media: &MediaFile,
        direction: FrameDirection,
        step: FrameStep,
    ) -> Option<FrameNavigation> {
        self.source_identity.as_ref()?;
        let origin = self.selection.valid_position(media)?;
        self.step_error = None;
        self.pending_step = Some(PendingFrameStep {
            origin,
            direction,
            cursor: origin,
            remaining: step.count(),
            queries: 0,
            // Longer exact jumps may cross several cache windows. Retain the bounded
            // cache and cap the total queries instead of scanning the entire source.
            query_limit: step.count().div_ceil(24).clamp(
                crate::frame_capture::frame_index::NEIGHBORHOOD_CACHE_CAPACITY,
                48,
            ),
        });
        self.pending_outcome()
    }

    #[cfg(any(windows, test))]
    pub(crate) fn can_step(
        &self,
        media: &MediaFile,
        direction: FrameDirection,
        step: FrameStep,
    ) -> bool {
        self.source_identity.is_some()
            && !media.video_streams.is_empty()
            && self.queued_steps.len() < MAX_QUEUED_STEPS
            && self.valid_position(media).is_some_and(|position| {
                self.pending_step.is_some()
                    || !matches!(
                        self.frame_navigator.navigate(position, direction, step),
                        FrameNavigation::Boundary
                    )
            })
    }

    pub(crate) fn pending_outcome(&mut self) -> Option<FrameNavigation> {
        let pending = self.pending_step.as_mut()?;
        let (outcome, traversed) = self.frame_navigator.navigate_remaining(
            pending.cursor,
            pending.direction,
            pending.remaining,
        );
        match outcome {
            FrameNavigation::NeedsNeighborhood(anchor) if traversed > 0 => {
                pending.cursor = anchor;
                pending.remaining -= traversed;
            }
            FrameNavigation::Boundary => self.pending_step = None,
            _ => {}
        }
        Some(outcome)
    }

    pub(crate) fn apply_resolved_step(
        &mut self,
        media: &MediaFile,
        position: FramePosition,
    ) -> bool {
        let Some(pending) = self.pending_step.take() else {
            return false;
        };
        if self.selection.valid_position(media) != Some(pending.origin) {
            return false;
        }
        self.frame_index_due = None;
        self.selection.set_position(media, position);
        true
    }
}

impl FrameCaptureWork {
    pub(crate) fn playback_active(&self) -> bool {
        #[cfg(any(windows, test))]
        {
            self.playback.active()
        }
        #[cfg(not(any(windows, test)))]
        {
            false
        }
    }

    pub(crate) fn cancel_playback(&mut self) {
        #[cfg(any(windows, test))]
        self.playback.stop();
    }

    pub(crate) fn begin_shutdown(&mut self) {
        self.cancel_playback();
        #[cfg(any(windows, test))]
        {
            self.preview_stream.stop();
            self.preview_stream_state = None;
        }
        self.frame_preview_extraction.request_cancel();
        self.frame_index_query.request_cancel();
        self.copy_frame_extraction.request_cancel();
        if let Some(worker) = &self.copy_frame_worker {
            worker.retire();
        }
        // Decode is read-only and cannot publish after its receiver is retired.
        self.frame_preview_decode = None;
    }

    pub(crate) fn poll_shutdown(&mut self) -> bool {
        let preview_settled = self.frame_preview_extraction.poll_shutdown();
        let index_settled = self.frame_index_query.poll_shutdown();
        let copy_settled = self.copy_frame_extraction.poll_shutdown();
        // Discard extraction results rather than starting a new clipboard publication.
        if self
            .copy_frame_worker
            .as_ref()
            .is_some_and(|worker| worker.poll().is_some())
        {
            self.copy_frame_worker = None;
        }
        #[cfg(any(windows, test))]
        if !self.playback.settled() || !self.preview_stream.settled() {
            return false;
        }
        preview_settled && index_settled && copy_settled && self.copy_frame_worker.is_none()
    }

    pub(crate) fn copy_active(&self) -> bool {
        self.copy_frame_extraction.is_active() || self.copy_frame_worker.is_some()
    }

    #[cfg(any(windows, test))]
    fn extend_preview_at(&mut self, position: FramePosition) {
        if let Some(stream) = self.preview_stream_state.as_mut()
            && matches!(stream.purpose, PreviewStreamPurpose::Seek(_))
            && let Some(ordinal) = stream.ordinal(position)
        {
            stream.grant(&self.preview_stream, ordinal);
        }
    }

    #[cfg(any(windows, test))]
    fn wait_for_forward_preview(&mut self, anchor: FramePosition, remaining: usize) -> bool {
        if !self.preview_stream.active() || remaining >= PREVIEW_LOOKAHEAD {
            return false;
        }
        let Some(stream) = self.preview_stream_state.as_mut() else {
            return false;
        };
        if !matches!(stream.purpose, PreviewStreamPurpose::Seek(_)) {
            return false;
        }
        let Some(ordinal) = stream.ordinal(anchor) else {
            return false;
        };
        // The pending cursor is covered by this live decoder. Grant just enough
        // forward work to reach it and keep the subsequent navigation warm.
        stream.grant(&self.preview_stream, ordinal + remaining);
        true
    }

    #[cfg(any(windows, test))]
    fn preview_stream_can_supply(
        &mut self,
        editor: &FrameCaptureEditorState,
        target: FramePosition,
    ) -> bool {
        use std::cmp::Ordering;
        let Some(stream) = self.preview_stream_state.as_mut() else {
            return false;
        };
        let PreviewStreamPurpose::Seek(origin) = &stream.purpose else {
            return false;
        };
        if !self.preview_stream.active()
            || editor.source_identity.as_ref() != Some(&origin.source_identity)
        {
            return false;
        }
        if matches!(target, FramePosition::Requested(_)) {
            // An arbitrary timestamp between PTS values must not leave a
            // request waiting for an exact timestamp the decoder cannot emit.
            return stream.decoded == 0 && target == stream.origin;
        }
        let Some(last) = stream.positions.last().copied() else {
            return target == stream.origin;
        };
        if last.compare_position(target) != Ordering::Less {
            return false;
        }
        // Reuse only when exact indexed coverage proves the target is near the
        // decoder. Large or disjoint jumps must seek, not decode an entire video.
        let (outcome, traversed) = editor.frame_navigator.navigate_remaining(
            last.into(),
            FrameDirection::Next,
            PREVIEW_LOOKAHEAD - 1,
        );
        let end = match outcome {
            FrameNavigation::Resolved(end) => end,
            FrameNavigation::NeedsNeighborhood(FramePosition::Resolved(end)) if traversed > 0 => {
                end
            }
            _ => return false,
        };
        if end.compare_position(target) == Ordering::Less {
            return false;
        }
        stream.grant(&self.preview_stream, stream.decoded + PREVIEW_LOOKAHEAD - 1);
        true
    }

    pub(crate) fn cancel_preview(&mut self) {
        #[cfg(any(windows, test))]
        {
            self.preview_stream.stop();
            self.preview_stream_state = None;
        }
        self.frame_preview_extraction.cancel();
        self.preview_session = None;
        self.frame_preview_decode = None;
    }

    pub(crate) fn cancel_index(&mut self) -> bool {
        self.index_session = None;
        self.frame_index_query.cancel()
    }

    pub(crate) fn start_preview(
        &mut self,
        session: u64,
        tools: &MediaTools,
        request: PreviewRequest,
        wake: MediaProcessWake,
    ) -> Result<(), MediaProcessStartError> {
        self.cancel_preview();
        self.frame_preview_extraction.start(tools, request, wake)?;
        self.preview_session = Some(session);
        Ok(())
    }

    pub(crate) fn poll_preview(&mut self) -> Option<(u64, PreviewCompletion)> {
        let completion = self.frame_preview_extraction.poll()?;
        Some((self.preview_session.take()?, completion))
    }

    pub(crate) fn index_owned_by(&self, session: u64) -> bool {
        self.index_session == Some(session)
    }

    pub(crate) fn start_index(
        &mut self,
        session: u64,
        tools: &MediaTools,
        request: FrameIndexRequest,
        wake: MediaProcessWake,
    ) -> Result<(), FrameIndexError> {
        self.cancel_index();
        self.frame_index_query.start(tools, request, wake)?;
        self.index_session = Some(session);
        Ok(())
    }

    pub(crate) fn poll_index(&mut self) -> Option<(u64, FrameIndexCompletion)> {
        let completion = self.frame_index_query.poll()?;
        Some((self.index_session.take()?, completion))
    }

    pub(crate) fn start_decode(
        &mut self,
        session: u64,
        request: PreviewRequest,
        bytes: Vec<u8>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<(), PreviewExtractionError> {
        self.frame_preview_decode = Some(
            FramePreviewDecode::spawn(session, request, bytes, wake).map_err(|error| {
                PreviewExtractionError::Decode(format!(
                    "preview decode worker could not start: {error}"
                ))
            })?,
        );
        Ok(())
    }

    pub(crate) fn poll_decode(
        &mut self,
    ) -> Option<(
        u64,
        PreviewRequest,
        Result<PreviewImage, PreviewExtractionError>,
    )> {
        let result = match self.frame_preview_decode.as_ref()?.receiver.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(PreviewExtractionError::Decode(
                "preview decode worker stopped before returning a result".to_owned(),
            )),
        };
        let decode = self.frame_preview_decode.take()?;
        Some((decode.session_id, decode.request, result))
    }
}

impl FrameCaptureEditorState {
    #[cfg(any(windows, test))]
    pub(crate) fn copy_request(
        &self,
        media: &MediaFile,
    ) -> Option<Result<CopyFrameRequest, CopyFrameError>> {
        let source = self.source_identity.as_ref()?;
        let position = self.selection.valid_position(media)?;
        Some(CopyFrameRequest::new(source, media, position))
    }

    pub(crate) fn accepts_copy(&self, session: u64, request: Option<&CopyFrameRequest>) -> bool {
        self.session_id == session
            && request.is_none_or(|request| {
                self.source_identity.as_ref() == Some(&request.source_identity)
            })
    }

    pub(crate) fn settle_copy(&mut self, result: Result<(), CopyFrameError>) -> Option<MediaError> {
        match result {
            Ok(()) => {
                self.copy_status = FrameCopyStatus::Copied;
                None
            }
            Err(CopyFrameError::Cancelled) => {
                self.copy_status = FrameCopyStatus::Idle;
                None
            }
            Err(error) => {
                self.copy_status = FrameCopyStatus::Idle;
                Some(error.user_error())
            }
        }
    }
}

impl FrameCaptureWork {
    #[cfg(any(windows, test))]
    pub(crate) fn start_copy(
        &mut self,
        session: u64,
        tools: &MediaTools,
        request: CopyFrameRequest,
        wake: MediaProcessWake,
    ) -> Result<(), CopyFrameError> {
        self.copy_frame_extraction.start(tools, request, wake)?;
        self.copy_frame_session_id = Some(session);
        Ok(())
    }

    pub(crate) fn poll_copy_extraction(&mut self) -> Option<(u64, CopyFrameCompletion)> {
        let completion = self.copy_frame_extraction.poll()?;
        Some((self.copy_frame_session_id.take()?, completion))
    }

    pub(crate) fn start_copy_publication(
        &mut self,
        session: u64,
        request: CopyFrameRequest,
        bytes: Vec<u8>,
        native_window: Option<isize>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<(), CopyFrameError> {
        self.copy_frame_worker = Some(CopyFrameWorker::spawn(request, bytes, native_window, wake)?);
        self.copy_frame_session_id = Some(session);
        Ok(())
    }

    pub(crate) fn poll_copy_publication(
        &mut self,
    ) -> Option<(u64, CopyFrameRequest, Result<(), CopyFrameError>)> {
        let result = self.copy_frame_worker.as_ref()?.poll()?;
        let worker = self.copy_frame_worker.take()?;
        Some((
            self.copy_frame_session_id.take()?,
            worker.request.clone(),
            result,
        ))
    }

    pub(crate) fn cancel_copy(&mut self) {
        self.copy_frame_extraction.request_cancel();
        if let Some(worker) = &self.copy_frame_worker {
            worker.retire();
        }
        self.copy_frame_session_id = None;
    }
}

#[cfg(any(windows, test))]
impl super::Application {
    pub(crate) fn frame_context(&self) -> Option<(&MediaFile, &FrameCaptureEditorState)> {
        match self.navigation() {
            super::NavigationState::SourceWorkspace {
                active_operation: super::Operation::FrameCapture,
            } => {
                if self.source_entry.is_some() {
                    let editor = self.source_workspace_editor()?;
                    Some((&editor.media, &editor.frame_capture))
                } else {
                    Some((self.source.current()?, self.source.frame_capture.as_ref()?))
                }
            }
            super::NavigationState::QueueEdit { .. } => {
                let edit = self.queue_edit()?;
                (edit.active_operation == super::Operation::FrameCapture)
                    .then_some((&edit.media, &edit.frame_capture))
            }
            super::NavigationState::BatchEdit => {
                let edit = self.active_batch_editor()?;
                (matches!(edit.target, super::batch::BatchEditTarget::Item(_))
                    && edit.active_operation == super::Operation::FrameCapture)
                    .then_some((&edit.media, &edit.frame_capture))
            }
            _ => None,
        }
    }

    fn frame_parts_mut(
        &mut self,
    ) -> Option<(
        &MediaFile,
        &mut FrameCaptureEditorState,
        &mut FrameCaptureWork,
    )> {
        match self.navigation() {
            super::NavigationState::SourceWorkspace {
                active_operation: super::Operation::FrameCapture,
            } => {
                if self.source_entry.is_some() {
                    let id = self.source_entry?;
                    let queue = &mut self.queue;
                    let frame_work = &mut self.frame_work;
                    let editor = queue.entry_editor_any_mut(id)?;
                    Some((&editor.media, &mut editor.frame_capture, frame_work))
                } else {
                    let (media, editor) = self.source.frame_capture_mut()?;
                    Some((media, editor, &mut self.frame_work))
                }
            }
            super::NavigationState::QueueEdit { .. } => {
                let edit = self.queue_edit.as_mut()?;
                (edit.active_operation == super::Operation::FrameCapture).then_some((
                    &edit.editor.media,
                    &mut edit.editor.frame_capture,
                    &mut self.frame_work,
                ))
            }
            super::NavigationState::BatchEdit => {
                let edit = self.batch_edit.as_mut()?;
                (matches!(edit.target, super::batch::BatchEditTarget::Item(_))
                    && edit.active_operation == super::Operation::FrameCapture)
                    .then_some((
                        &edit.editor.media,
                        &mut edit.editor.frame_capture,
                        &mut self.frame_work,
                    ))
            }
            _ => None,
        }
    }

    fn clear_frame_action_feedback(&mut self) {
        if matches!(self.navigation(), super::NavigationState::QueueEdit { .. }) {
            if let Some(edit) = self.queue_edit_mut() {
                edit.error = None;
                edit.error_details_open = false;
            }
        } else if self.navigation() == super::NavigationState::BatchEdit {
            if let Some(edit) = self.batch_edit.as_mut() {
                edit.error = None;
                edit.error_details_open = false;
            }
        } else {
            self.queue_confirmation = None;
            self.queue_action_error = None;
            self.operation_action_error = None;
        }
    }

    pub(crate) fn frame_draft_mut(&mut self, session: u64) -> Option<&mut FrameCaptureDraft> {
        if self.shared_defaults_editor().is_some() {
            let edit = self.shared_defaults_editor_mut(session)?;
            return (edit.active_operation == super::Operation::FrameCapture)
                .then_some(&mut edit.frame_capture.selection);
        }
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.frame_context()?.1.session_id != session
        {
            return None;
        }
        self.clear_frame_action_feedback();
        if matches!(
            self.navigation(),
            super::NavigationState::SourceWorkspace { .. }
        ) && self.source_entry.is_some()
        {
            let editor = self.source_workspace_editor_mut()?;
            return Some(&mut editor.frame_capture.selection);
        }
        let (_, editor, _) = self.frame_parts_mut()?;
        Some(&mut editor.selection)
    }

    pub(crate) fn edit_frame_position(
        &mut self,
        session: u64,
        text: Option<String>,
        scrub: Option<i64>,
        settle: PositionSettle,
        now: Instant,
    ) -> Option<Instant> {
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.frame_context()?.1.session_id != session
        {
            return None;
        }
        if text.is_some() || scrub.is_some() {
            if self.frame_work.playback.active()
                && let Some((media, editor, work)) = self.frame_parts_mut()
            {
                editor.retain_playback_history(media, work.playback.recent_history(), false);
            }
            self.frame_work.playback.stop();
            self.clear_frame_action_feedback();
        } else if self.frame_work.playback.active() {
            return None;
        }
        let (media, editor, work) = self.frame_parts_mut()?;
        if media.video_streams.is_empty() {
            return None;
        }
        if text.is_some() || scrub.is_some() {
            editor.playback_error = None;
        }
        let previous = editor.valid_position(media);
        if let Some(milliseconds) = scrub {
            let position =
                crate::frame_capture::model::FrameTimestamp::from_milliseconds(milliseconds).into();
            if media.duration.is_none()
                || crate::frame_capture::validation::validate_frame_position(
                    position,
                    media.duration,
                )
                .is_err()
            {
                return None;
            }
            if editor.valid_position(media).is_none()
                || editor.displayed_position().display_timestamp() != position.display_timestamp()
            {
                editor.set_position(media, position);
            }
        } else if let Some(text) = text {
            editor.set_timestamp_text(media, text);
        }
        let position = editor.valid_position(media);
        if previous != position {
            work.cancel_copy();
            editor.copy_status = FrameCopyStatus::Idle;
            work.cancel_index();
            editor.retire_index();
        }
        // Settling an unchanged ready/loading position must not restart its extraction.
        use crate::frame_capture::preview::PreviewState;
        if let Some(position) = position {
            match editor.preview.state() {
                PreviewState::Ready { request, .. } if request.position == position => {
                    if previous != Some(position) {
                        work.extend_preview_at(position);
                    }
                    return None;
                }
                PreviewState::Loading { request }
                    if request.position == position && previous == Some(position) =>
                {
                    return None;
                }
                _ => {}
            }
        }
        if previous == position && editor.pending_step.is_some() {
            return None;
        }
        // During scrubbing, keep the accepted image and decoder alive until
        // the newest request actually becomes due. Obsolete direct jumps must
        // still be retired immediately because they own selection settlement.
        if position.is_none()
            || matches!(
                work.preview_stream_state
                    .as_ref()
                    .map(|stream| &stream.purpose),
                Some(PreviewStreamPurpose::ForwardStep { .. })
            )
            || work.preview_stream_state.is_none()
        {
            work.cancel_preview();
        }
        let deadline = if scrub.is_some()
            && settle == PositionSettle::Debounced
            && let (Some(position), Some(source)) = (position, editor.source_identity.as_ref())
        {
            editor.preview.schedule_scrub(source, media, position, now)
        } else {
            editor.schedule_preview(media, position, settle, now)
        };
        if let Some(position) = position {
            if let Some(exact) = work
                .preview_stream_state
                .as_ref()
                .and_then(|stream| stream.resolved_at(position))
                .or_else(|| editor.frame_navigator.resolve_cached_timestamp(position))
                && editor.preview.settle_cached_request(exact.into())
            {
                work.extend_preview_at(exact.into());
                return None;
            }
            if editor.preview.has_cached_position(position) {
                work.extend_preview_at(position);
                return None;
            }
        }
        deadline
    }

    pub(crate) fn resume_frame_position(&mut self, now: Instant) -> Option<Instant> {
        let (media, editor) = self.frame_context()?;
        if self.frame_work.playback.active()
            || media.video_streams.is_empty()
            || editor.valid_position(media).is_none()
            || !matches!(
                editor.preview.state(),
                crate::frame_capture::preview::PreviewState::Idle
            )
        {
            return None;
        }
        self.edit_frame_position(
            editor.session_id,
            None,
            None,
            PositionSettle::Immediate,
            now,
        )
    }

    pub(crate) fn select_frame_step(&mut self, session: u64, step: FrameStep) -> bool {
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || !self.frame_context().is_some_and(|(media, editor)| {
                editor.session_id == session
                    && !media.video_streams.is_empty()
                    && editor.pending_step.is_none()
            })
        {
            return false;
        }
        self.clear_frame_action_feedback();
        let Some((_, editor, _)) = self.frame_parts_mut() else {
            return false;
        };
        editor.selection.set_step(step);
        true
    }

    /// A direct shortcut does not change the selected increment for subsequent steps.
    pub(crate) fn request_frame_step(
        &mut self,
        session: u64,
        direction: FrameDirection,
        step: FrameStep,
        now: Instant,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> bool {
        if self.is_closing()
            || self.source_workspace_is_inspecting()
            || self.discovery.ready().is_none()
            || !self.frame_context().is_some_and(|(media, editor)| {
                editor.session_id == session && editor.can_step(media, direction, step)
            })
        {
            return false;
        }
        self.clear_frame_action_feedback();
        let Some((media, editor, work)) = self.frame_parts_mut() else {
            return false;
        };
        if editor.pending_step.is_some() {
            editor.queued_steps.push_back((direction, step));
            return true;
        }
        editor.retain_playback_history(media, work.playback.recent_history(), false);
        work.playback.stop();
        work.cancel_copy();
        editor.copy_status = FrameCopyStatus::Idle;
        editor.playback_error = None;
        editor.request_step_by(media, direction, step);
        self.advance_frame_step(now, wake);
        true
    }

    fn advance_frame_step(
        &mut self,
        now: Instant,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) {
        let Some(tools) = self.discovery.ready().cloned() else {
            return;
        };
        let Some((media, editor, work)) = self.frame_parts_mut() else {
            return;
        };
        while let Some(outcome) = editor.pending_outcome() {
            match outcome {
                FrameNavigation::Resolved(position) => {
                    if editor.apply_resolved_step(media, position.into()) {
                        if !editor.preview.has_cached_position(position.into())
                            && !work.preview_stream_can_supply(editor, position.into())
                        {
                            work.cancel_preview();
                        }
                        editor.schedule_preview(
                            media,
                            Some(position.into()),
                            PositionSettle::Immediate,
                            now,
                        );
                        work.extend_preview_at(position.into());
                    }
                    return;
                }
                FrameNavigation::Boundary => return,
                FrameNavigation::NeedsNeighborhood(anchor) => {
                    // A query that returns the same edge (or a very sparse stream) must not
                    // turn a single step into an unbounded scan of the source.
                    let Some(pending) = editor.pending_step.as_mut() else {
                        return;
                    };
                    if pending.queries >= pending.query_limit
                        || matches!(editor.frame_navigator.state(), FrameIndexState::Ready { request, .. } if pending.queries > 0 && request.center == anchor)
                    {
                        editor.pending_step = None;
                        editor.queued_steps.clear();
                        editor.step_error = Some(FrameIndexError::InsufficientCoverage);
                        return;
                    }
                    let (direction, remaining) = (pending.direction, pending.remaining);
                    if direction == FrameDirection::Next {
                        if work.wait_for_forward_preview(anchor, remaining) {
                            return;
                        }
                        // Accurate input seek followed by decoding/counting in presentation
                        // order avoids scanning timestamps and then decoding the same GOP again.
                        let Some(source) = editor.source_identity.clone() else {
                            editor.pending_step = None;
                            return;
                        };
                        work.cancel_preview();
                        if matches!(
                            editor.preview.state(),
                            crate::frame_capture::preview::PreviewState::Loading { .. }
                        ) {
                            editor.schedule_preview(
                                media,
                                editor.valid_position(media),
                                PositionSettle::Immediate,
                                now,
                            );
                        }
                        work.cancel_index();
                        editor.frame_navigator.invalidate();
                        editor.frame_index_due = None;
                        match work.preview_stream.start_preview(
                            editor.session_id,
                            &tools,
                            media,
                            &source,
                            (anchor, remaining),
                            wake.clone(),
                        ) {
                            Ok(()) => {
                                work.preview_stream_state = Some(PreviewStream::new(
                                    PreviewStreamPurpose::ForwardStep { source },
                                    anchor,
                                ))
                            }
                            Err(error) => {
                                editor.pending_step = None;
                                editor.queued_steps.clear();
                                editor.step_error = Some(FrameIndexError::Decode(error));
                            }
                        }
                        return;
                    }
                    pending.queries += 1;
                    if editor.index_loading_at(anchor) && work.index_owned_by(editor.session_id) {
                        return;
                    }
                    editor.frame_index_due = None;
                    let Some(source) = editor.source_identity.as_ref() else {
                        editor.pending_step = None;
                        return;
                    };
                    match editor
                        .frame_navigator
                        .schedule_for_step(source, media, anchor, direction, remaining)
                    {
                        Ok(Some(request)) => {
                            let sender = wake.clone();
                            if let Err(error) = work.start_index(
                                editor.session_id,
                                &tools,
                                request.clone(),
                                MediaProcessWake::new(move |_| sender()),
                            ) {
                                editor.settle_index(editor.session_id, request, Err(error.clone()));
                                editor.step_error = Some(error);
                            }
                            return;
                        }
                        Ok(None) => continue,
                        Err(error) => {
                            editor.pending_step = None;
                            editor.queued_steps.clear();
                            editor.step_error = Some(error);
                            return;
                        }
                    }
                }
            }
        }
    }

    fn settle_frame_step(
        &mut self,
        session: u64,
        request: FrameIndexRequest,
        result: Result<Vec<u8>, FrameIndexError>,
        now: Instant,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> bool {
        let Some((_, editor, _)) = self.frame_parts_mut() else {
            return false;
        };
        if editor.session_id != session
            || !matches!(editor.frame_navigator.state(), FrameIndexState::Loading { request: current } if current == &request)
        {
            return false;
        }
        let stepping = editor.pending_step.is_some();
        if editor.settle_index(session, request, result) {
            if stepping {
                self.advance_frame_step(now, wake);
            }
        } else if stepping
            && let FrameIndexState::Failed { error, .. } = editor.frame_navigator.state()
        {
            editor.step_error = Some(error.clone());
        }
        true
    }

    pub(crate) fn frame_copy_allowed(&self, session: u64) -> bool {
        self.active_operation() == Some(super::Operation::FrameCapture)
            && !self.frame_work.playback.active()
            && self.clipboard_start_allowed()
            && !self.source_workspace_is_inspecting()
            && self.frame_context().is_some_and(|(media, editor)| {
                editor.session_id == session
                    && editor.source_identity.is_some()
                    && editor.pending_step.is_none()
                    && editor.valid_position(media).is_some()
                    && !media.video_streams.is_empty()
            })
    }

    pub(crate) fn start_frame_copy(&mut self, session: u64, wake: MediaProcessWake) -> bool {
        if !self.frame_copy_allowed(session) {
            return false;
        }
        let Some(request) = self
            .frame_context()
            .and_then(|(media, editor)| editor.copy_request(media))
        else {
            return false;
        };
        let Some(tools) = self.discovery.ready().cloned() else {
            return false;
        };
        self.clear_frame_action_feedback();
        let editor = if self.source_entry.is_some() {
            self.source_workspace_editor_any_mut()
                .map(|editor| &mut editor.frame_capture)
        } else {
            self.source.frame_capture.as_mut()
        };
        if let Some(editor) = editor {
            editor.copy_status = FrameCopyStatus::Copying;
        }
        match request {
            Ok(request) => {
                if let Err(error) =
                    self.frame_work
                        .start_copy(session, &tools, request.clone(), wake)
                {
                    self.settle_frame_copy(session, Some(&request), Err(error));
                }
            }
            Err(error) => self.settle_frame_copy(session, None, Err(error)),
        }
        true
    }

    fn frame_copy_is_current(&self, session: u64, request: Option<&CopyFrameRequest>) -> bool {
        self.active_operation() == Some(super::Operation::FrameCapture)
            && !self.is_closing()
            && !self.source_workspace_is_inspecting()
            && self.frame_context().is_some_and(|(media, editor)| {
                editor.copy_status == FrameCopyStatus::Copying
                    && editor.accepts_copy(session, request)
                    && editor.pending_step.is_none()
                    && request.is_none_or(|request| {
                        editor.valid_position(media) == Some(request.position)
                    })
            })
    }

    fn settle_frame_copy(
        &mut self,
        session: u64,
        request: Option<&CopyFrameRequest>,
        result: Result<(), CopyFrameError>,
    ) {
        if !self.frame_copy_is_current(session, request) {
            return;
        }
        let editor = if self.source_entry.is_some() {
            self.source_workspace_editor_any_mut()
                .map(|editor| &mut editor.frame_capture)
        } else {
            self.source.frame_capture.as_mut()
        };
        if let Some(editor) = editor {
            self.operation_action_error = editor
                .settle_copy(result)
                .map(|error| (super::Operation::FrameCapture, error));
        }
    }

    pub(crate) fn poll_frame_copy(
        &mut self,
        native_window: Option<isize>,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        let was_active = self.frame_work.copy_active();
        if let Some((session, request, result)) = self.frame_work.poll_copy_publication() {
            self.settle_frame_copy(session, Some(&request), result);
        }
        if let Some((session, completion)) = self.frame_work.poll_copy_extraction()
            && self.frame_copy_is_current(session, Some(&completion.request))
        {
            let request = completion.request;
            let result = completion.result.and_then(|bytes| {
                self.frame_work.start_copy_publication(
                    session,
                    request.clone(),
                    bytes,
                    native_window,
                    wake,
                )
            });
            if let Err(error) = result {
                self.settle_frame_copy(session, Some(&request), Err(error));
            }
        }
        was_active != self.frame_work.copy_active()
    }

    pub(crate) fn frame_playback_allowed(&self, session: u64) -> bool {
        !self.is_closing()
            && !self.source_workspace_is_inspecting()
            && self.discovery.ready().is_some()
            && !self.frame_work.copy_active()
            && self.frame_context().is_some_and(|(media, editor)| {
                editor.session_id == session
                    && editor.pending_step.is_none()
                    && editor.source_identity.is_some()
                    && editor.valid_position(media).is_some()
                    && !media.video_streams.is_empty()
            })
    }

    pub(crate) fn toggle_frame_playback(
        &mut self,
        session: u64,
        now: Instant,
        wake: impl Fn() + Send + 'static,
    ) -> bool {
        if !self
            .frame_context()
            .is_some_and(|(_, editor)| editor.session_id == session)
        {
            return false;
        }
        if self.frame_work.playback.active() {
            if let Some((media, editor, work)) = self.frame_parts_mut() {
                editor.retain_playback_history(media, work.playback.recent_history(), false);
            }
            self.frame_work.playback.stop();
            if let Some((media, editor, _)) = self.frame_parts_mut()
                && matches!(
                    editor.preview.state(),
                    crate::frame_capture::preview::PreviewState::Idle
                )
            {
                editor.schedule_preview(
                    media,
                    editor.valid_position(media),
                    PositionSettle::Immediate,
                    now,
                );
            }
            return true;
        }
        if !self.frame_playback_allowed(session) {
            return false;
        }
        let Some(tools) = self.discovery.ready().cloned() else {
            return false;
        };
        self.clear_frame_action_feedback();
        let Some((media, editor, work)) = self.frame_parts_mut() else {
            return false;
        };
        let (Some(source), Some(position)) = (
            editor.source_identity.as_ref(),
            editor.valid_position(media),
        ) else {
            return false;
        };
        editor.playback_error = None;
        match work
            .playback
            .start(session, &tools, media, source, position, wake)
        {
            Ok(()) => {
                work.cancel_preview();
                work.cancel_index();
                editor.retire_index();
                if !matches!(
                    editor.preview.state(),
                    crate::frame_capture::preview::PreviewState::Ready { .. }
                ) {
                    editor.preview.invalidate();
                }
                editor.copy_status = FrameCopyStatus::Idle;
            }
            Err(error) => {
                editor.playback_error = Some(error);
                if matches!(
                    editor.preview.state(),
                    crate::frame_capture::preview::PreviewState::Idle
                ) {
                    editor.schedule_preview(media, Some(position), PositionSettle::Immediate, now);
                }
            }
        }
        true
    }

    fn poll_frame_playback(&mut self, now: Instant) -> bool {
        let Some((media, editor, work)) = self.frame_parts_mut() else {
            return false;
        };
        let mut changed = false;
        while let Some((session, event)) = work.playback.poll() {
            if session != editor.session_id {
                work.playback.stop();
                break;
            }
            changed = true;
            match event {
                PlaybackEvent::Frame(position, image) => {
                    if crate::frame_capture::validation::validate_frame_position(
                        position,
                        media.duration,
                    )
                    .is_err()
                    {
                        work.playback.stop();
                        if matches!(
                            editor.preview.state(),
                            crate::frame_capture::preview::PreviewState::Idle
                        ) {
                            editor.schedule_preview(
                                media,
                                editor.valid_position(media),
                                PositionSettle::Immediate,
                                now,
                            );
                        }
                        break;
                    }
                    let Some(source) = editor.source_identity.as_ref() else {
                        work.playback.stop();
                        break;
                    };
                    // Keep selection, preview pixels and generated output name in one transaction.
                    editor.selection.set_position(media, position);
                    editor
                        .preview
                        .schedule_position_immediately(source, media, position, now);
                    if let Some(request) = editor.preview.take_due_request(now) {
                        editor.preview.settle(request, Ok(image));
                    }
                }
                PlaybackEvent::Finished(result, history) => {
                    editor.retain_playback_history(media, history, result.is_ok());
                    editor.playback_error = result.err();
                    if matches!(
                        editor.preview.state(),
                        crate::frame_capture::preview::PreviewState::Idle
                    ) {
                        editor.schedule_preview(
                            media,
                            editor.valid_position(media),
                            PositionSettle::Immediate,
                            now,
                        );
                    }
                    break;
                }
            }
        }
        changed
    }

    // Settle playback, indexed position and preview independently of clipboard publication.
    pub(crate) fn poll_frame_position(
        &mut self,
        now: Instant,
        wake: impl Fn() + Clone + Send + Sync + 'static,
    ) -> bool {
        let Some(tools) = self.discovery.ready().cloned() else {
            return false;
        };
        if self.frame_context().is_none() || self.source_workspace_is_inspecting() {
            return false;
        }
        let mut changed = self.poll_frame_playback(now);
        if self.frame_work.playback.active() {
            return changed;
        }
        if let Some((session, completion)) = self.frame_work.poll_index() {
            changed |= self.settle_frame_step(
                session,
                completion.request,
                completion.result,
                now,
                wake.clone(),
            );
        }
        let Some((media, editor, work)) = self.frame_parts_mut() else {
            return changed;
        };
        let was_due = matches!(editor.preview.state(), crate::frame_capture::preview::PreviewState::Debouncing { ready_at, .. } if now >= *ready_at);
        // A forward jump owns the decoder until its target settles. An unrelated
        // due preview must not restart it while the selected position is unchanged.
        let direct_step = matches!(
            work.preview_stream_state
                .as_ref()
                .map(|stream| &stream.purpose),
            Some(PreviewStreamPurpose::ForwardStep { .. })
        );
        if !direct_step
            && let Some(request) = editor.preview.take_due_request(now)
            && !work.preview_stream_can_supply(editor, request.position)
        {
            work.cancel_preview();
            // A cold backward jump should also warm its preceding frames, not
            // restart at each previous-frame click. Use exact indexed positions.
            let origin = if editor.preview.retained_image().is_some_and(|(old, _)| {
                matches!(old, FramePosition::Resolved(old) if old.compare_position(request.position) == std::cmp::Ordering::Greater)
            }) {
                match editor.frame_navigator.navigate_remaining(request.position, FrameDirection::Previous, PREVIEW_LOOKAHEAD - 1) {
                    (FrameNavigation::Resolved(previous), _) => previous.into(),
                    (FrameNavigation::NeedsNeighborhood(previous), traversed) if traversed > 0 => previous,
                    _ => match editor.frame_navigator.navigate(request.position, FrameDirection::Previous, FrameStep::Ten) {
                        FrameNavigation::Resolved(previous) => previous.into(),
                        _ => request.position,
                    },
                }
            } else { request.position };
            match work.preview_stream.start_preview(
                editor.session_id,
                &tools,
                media,
                &request.source_identity,
                (origin, 0),
                wake.clone(),
            ) {
                Ok(()) => {
                    work.preview_stream_state = Some(PreviewStream::new(
                        PreviewStreamPurpose::Seek(request),
                        origin,
                    ))
                }
                Err(error) => {
                    editor.settle_preview(
                        editor.session_id,
                        request,
                        Err(PreviewExtractionError::Decode(error)),
                    );
                }
            }
        }
        changed |= was_due && !direct_step;
        let mut received = 0;
        let mut indexed = false;
        let mut stream_failed = false;
        while received < PREVIEW_LOOKAHEAD
            && let Some((session, event)) = work.preview_stream.poll()
        {
            received += 1;
            let Some(stream) = work.preview_stream_state.as_mut() else {
                break;
            };
            let source = match &stream.purpose {
                PreviewStreamPurpose::Seek(request) => &request.source_identity,
                PreviewStreamPurpose::ForwardStep { source } => source,
            };
            if session != editor.session_id || editor.source_identity.as_ref() != Some(source) {
                work.cancel_preview();
                break;
            }
            match event {
                PlaybackEvent::Frame(position, image) => {
                    let FramePosition::Resolved(resolved) = position else {
                        continue;
                    };
                    if crate::frame_capture::validation::validate_frame_position(
                        position,
                        media.duration,
                    )
                    .is_err()
                    {
                        if let crate::frame_capture::preview::PreviewState::Loading { request } =
                            editor.preview.state()
                        {
                            changed |= editor.settle_preview(
                                session,
                                request.clone(),
                                Err(PreviewExtractionError::Decode(
                                    "Decoder returned a frame outside the source duration"
                                        .to_owned(),
                                )),
                            );
                        }
                        work.cancel_preview();
                        indexed = false;
                        stream_failed = true;
                        break;
                    }
                    // A direct jump commits the exact decoded target and pixels together.
                    if matches!(stream.purpose, PreviewStreamPurpose::ForwardStep { .. }) {
                        if !editor.apply_resolved_step(media, position) {
                            work.cancel_preview();
                            break;
                        }
                        editor.schedule_preview(
                            media,
                            Some(position),
                            PositionSettle::Immediate,
                            now,
                        );
                        let request = match editor.preview.state() {
                            crate::frame_capture::preview::PreviewState::Ready {
                                request, ..
                            } => request.clone(),
                            _ => {
                                let Some(request) = editor.preview.take_due_request(now) else {
                                    work.cancel_preview();
                                    break;
                                };
                                editor.settle_preview(session, request.clone(), Ok(image.clone()));
                                request
                            }
                        };
                        stream.purpose = PreviewStreamPurpose::Seek(request);
                        stream.origin = position;
                        changed = true;
                    }
                    let PreviewStreamPurpose::Seek(request) = &stream.purpose else {
                        unreachable!()
                    };
                    let current = match editor.preview.state() {
                        crate::frame_capture::preview::PreviewState::Loading {
                            request: current,
                        } if resolved.compare_position(current.position)
                            == std::cmp::Ordering::Equal
                            || (current.position == stream.origin
                                && matches!(current.position, FramePosition::Requested(_))
                                && stream.decoded == 0) =>
                        {
                            Some(current.clone())
                        }
                        _ => None,
                    };
                    let accepted = current.is_some();
                    if let Some(current) = current {
                        changed |= editor.settle_preview(session, current, Ok(image.clone()));
                    }
                    editor.preview.warm(request, position, image);
                    stream.record(resolved);
                    if accepted {
                        stream.grant(&work.preview_stream, stream.decoded);
                    }
                    indexed = true;
                }
                PlaybackEvent::Finished(result, _) => {
                    let Some(stream) = work.preview_stream_state.take() else {
                        break;
                    };
                    match stream.purpose {
                        PreviewStreamPurpose::ForwardStep { .. } => {
                            editor.pending_step = None;
                            editor.queued_steps.clear();
                            editor.step_error = Some(match result {
                                Ok(()) => FrameIndexError::NoFrames,
                                Err(error) => FrameIndexError::Decode(error),
                            });
                            // The original preview is still selected. Any previously
                            // deferred extraction can proceed on the next wake.
                            wake();
                            changed = true;
                        }
                        PreviewStreamPurpose::Seek(request) => {
                            // EOF is definitive only for a successfully completed
                            // continuous decoder, not a paused read-ahead window.
                            editor.frame_navigator.record_decoded_run(
                                &request.source_identity,
                                media,
                                stream.origin,
                                stream.positions,
                                result.is_ok(),
                            );
                            indexed = false;
                            stream_failed = result.is_err();
                            changed = true;
                            if let crate::frame_capture::preview::PreviewState::Loading {
                                request: current,
                            } = editor.preview.state()
                            {
                                let error = result.err().unwrap_or_else(|| {
                                    "The decoder did not return the requested frame".to_owned()
                                });
                                changed |= editor.settle_preview(
                                    session,
                                    current.clone(),
                                    Err(PreviewExtractionError::Decode(error)),
                                );
                            }
                        }
                    }
                    break;
                }
            }
        }
        if received == PREVIEW_LOOKAHEAD {
            wake();
        }
        if indexed
            && let Some(stream) = work.preview_stream_state.as_ref()
            && let PreviewStreamPurpose::Seek(request) = &stream.purpose
        {
            editor.frame_navigator.record_decoded_run(
                &request.source_identity,
                media,
                stream.origin,
                stream.positions.clone(),
                false,
            );
        }
        if stream_failed
            && editor
                .pending_step
                .is_some_and(|pending| pending.direction == FrameDirection::Next)
        {
            editor.pending_step = None;
            editor.step_error = Some(FrameIndexError::InsufficientCoverage);
            editor.queued_steps.clear();
            changed = true;
        }
        let retry_forward = editor
            .pending_step
            .is_some_and(|pending| pending.direction == FrameDirection::Next)
            && !matches!(
                work.preview_stream_state
                    .as_ref()
                    .map(|stream| &stream.purpose),
                Some(PreviewStreamPurpose::ForwardStep { .. })
            )
            && (indexed || received > 0);
        if retry_forward {
            // An internal cursor advance is not a visible change. Do not rebuild
            // the whole screen for each intermediate decoder batch.
            let before = editor.valid_position(media);
            self.advance_frame_step(now, wake.clone());
            changed |= self.frame_context().is_some_and(|(media, editor)| {
                editor.valid_position(media) != before || editor.pending_step.is_none()
            });
        }
        // Preserve each click's exact step (including direction changes and
        // boundaries), but drain already-cached clicks in one foreground pass.
        while let Some((media, editor, _)) = self.frame_parts_mut() {
            if editor.pending_step.is_some() {
                break;
            }
            let Some((direction, step)) = editor.queued_steps.pop_front() else {
                break;
            };
            editor.request_step_by(media, direction, step);
            self.advance_frame_step(now, wake.clone());
            changed = true;
        }
        if !matches!(self.frame_work.preview_stream_state.as_ref().map(|stream| &stream.purpose), Some(PreviewStreamPurpose::ForwardStep { .. }))
            && self.frame_context().is_some_and(|(_, editor)| matches!(editor.preview.state(), crate::frame_capture::preview::PreviewState::Debouncing { ready_at, .. } if *ready_at <= now)) {
            wake();
        }
        changed
    }
}

#[cfg(test)]
mod tests;
