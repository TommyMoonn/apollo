//! Upscale integration for the legacy renderer. The operation domain owns the editable draft.

use crate::media::{error::MediaError, model::MediaFile};
use crate::upscale::draft::UpscaleDraft;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct UpscaleToolState {
    pub(super) session_id: u64,
    pub(super) media: MediaFile,
    pub(super) selection: UpscaleDraft,
    pub(super) picker_error: Option<MediaError>,
    pub(super) picker_error_details_open: bool,
}

impl UpscaleToolState {
    pub(super) fn new(session_id: u64, media: &MediaFile) -> Self {
        Self {
            session_id,
            media: media.clone(),
            selection: UpscaleDraft::new(media),
            picker_error: None,
            picker_error_details_open: false,
        }
    }
}
