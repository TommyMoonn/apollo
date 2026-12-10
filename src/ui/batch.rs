//! Retained batch presentation contract tests.

#[cfg(test)]
use crate::app::batch::{BatchItem, BatchReadiness, BatchSourceState};

#[cfg(test)]
fn status(item: &BatchItem) -> &'static str {
    if matches!(item.source, BatchSourceState::Failed) {
        "Couldn't open"
    } else if !item.included {
        "Skipped"
    } else {
        match item.readiness {
            BatchReadiness::Inspecting => "Checking",
            BatchReadiness::Ready => "Ready",
            BatchReadiness::NeedsAttention => "Not ready",
            BatchReadiness::Incompatible => "Incompatible",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::batch::BatchItemId;

    fn item(
        id: usize,
        readiness: BatchReadiness,
        included: bool,
        source: BatchSourceState,
    ) -> BatchItem {
        BatchItem {
            id: BatchItemId(id),
            path: format!("file-{id}.mkv").into(),
            included,
            source,
            operation: None,
            readiness,
            reason: None,
            overridden: false,
        }
    }

    #[test]
    fn failed_inspection_is_distinct_from_user_exclusion() {
        let failed = item(
            0,
            BatchReadiness::Incompatible,
            false,
            BatchSourceState::Failed,
        );
        let checking = item(
            1,
            BatchReadiness::Inspecting,
            true,
            BatchSourceState::Inspecting,
        );
        let mut skipped = item(
            2,
            BatchReadiness::Ready,
            false,
            BatchSourceState::Inspecting,
        );
        assert_eq!(status(&failed), "Couldn't open");
        assert_eq!(status(&checking), "Checking");
        assert_eq!(status(&skipped), "Skipped");
        skipped.included = true;
        assert_eq!(status(&skipped), "Ready");
        skipped.readiness = BatchReadiness::NeedsAttention;
        assert_eq!(status(&skipped), "Not ready");
    }
}
