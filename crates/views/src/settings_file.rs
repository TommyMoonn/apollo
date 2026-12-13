//! Window-lifetime persistence bookkeeping; typed preferences remain in core.
use app_core::settings::AppSettings;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

type Writer = Arc<dyn Fn(&AppSettings, &Path) -> Result<(), String> + Send + Sync>;

struct Revision {
    id: u64,
    preferences: AppSettings,
}

struct SaveAttempt {
    revision: Revision,
    completion: Receiver<Result<(), String>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CloseStatus {
    Pending,
    Failed,
    Ready,
}

pub(crate) struct SettingsFile {
    path: Option<PathBuf>,
    error: Option<String>,
    revision: u64,
    clean_revision: u64,
    saved: Option<AppSettings>,
    active: Option<SaveAttempt>,
    pending: Option<Revision>,
    writer: Writer,
}

impl SettingsFile {
    pub(crate) fn load(path: Result<PathBuf, String>) -> (Self, AppSettings) {
        let (path, preferences, error) = match path {
            Ok(path) => {
                let (preferences, error) = AppSettings::load(&path);
                (Some(path), preferences, error)
            }
            Err(error) => (None, AppSettings::default(), Some(error)),
        };
        let saved = error.is_none().then(|| preferences.clone());
        (
            Self {
                path,
                error,
                revision: 0,
                clean_revision: 0,
                saved,
                active: None,
                pending: None,
                writer: Arc::new(AppSettings::save),
            },
            preferences,
        )
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.clean_revision != self.revision
    }

    pub(crate) fn is_pending(&self) -> bool {
        self.active.is_some() || self.pending.is_some()
    }

    pub(crate) fn close_status(&self) -> CloseStatus {
        if self.is_pending() {
            CloseStatus::Pending
        } else if self.is_dirty() {
            CloseStatus::Failed
        } else {
            CloseStatus::Ready
        }
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.revision = self
            .revision
            .checked_add(1)
            .expect("settings revision exhausted");
    }

    // Theme catalog reload may resolve the path without changing the save warning.
    pub(crate) fn ensure_path(
        &mut self,
        resolve: impl FnOnce() -> Result<PathBuf, String>,
    ) -> Result<&Path, String> {
        if self.path.is_none() {
            self.path = Some(resolve()?);
        }
        Ok(self.path.as_deref().expect("settings path resolved"))
    }

    /// A save boundary snapshots only accepted preferences. A live drag can
    /// mark a newer revision dirty without requesting another write yet.
    pub(crate) fn save(
        &mut self,
        preferences: &AppSettings,
        resolve: impl FnOnce() -> Result<PathBuf, String>,
        wake: impl FnOnce() + Send + 'static,
    ) {
        if !self.is_dirty() {
            return;
        }
        if let Some(active) = &self.active
            && &active.revision.preferences == preferences
        {
            // The in-flight write already represents the latest requested value.
            self.pending = None;
            return;
        }
        self.pending = Some(Revision {
            id: self.revision,
            preferences: preferences.clone(),
        });
        self.start_pending(preferences, resolve, wake);
    }

    fn start_pending(
        &mut self,
        current: &AppSettings,
        resolve: impl FnOnce() -> Result<PathBuf, String>,
        wake: impl FnOnce() + Send + 'static,
    ) {
        if self.active.is_some() {
            return;
        }
        let Some(revision) = self.pending.take() else {
            return;
        };
        if self.saved.as_ref() == Some(&revision.preferences) {
            self.acknowledge(&revision, current);
            return;
        }
        let path = match self.ensure_path(resolve) {
            Ok(path) => path.to_owned(),
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let writer = Arc::clone(&self.writer);
        let snapshot = revision.preferences.clone();
        let (sender, completion) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("apollo-settings-save".to_owned())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    writer(&snapshot, &path)
                }))
                .unwrap_or_else(|_| {
                    Err(
                        "The preferences writer stopped unexpectedly. Retry saving preferences."
                            .into(),
                    )
                });
                let _ = sender.send(result);
                wake();
            }) {
            Ok(_) => {
                self.active = Some(SaveAttempt {
                    revision,
                    completion,
                })
            }
            Err(error) => {
                self.error = Some(format!(
                    "Could not start the preferences writer: {error}. Retry saving preferences."
                ))
            }
        }
    }

    fn acknowledge(&mut self, revision: &Revision, current: &AppSettings) {
        // Equal values can acknowledge a newer revision after a change/revert.
        self.clean_revision = if &revision.preferences == current
            && self
                .pending
                .as_ref()
                .is_none_or(|pending| &pending.preferences == current)
        {
            self.revision
        } else {
            revision.id
        };
        self.error = None;
    }

    /// Settle only the sole active revision, then start the latest requested
    /// snapshot. A failure does not enqueue itself again.
    pub(crate) fn poll(
        &mut self,
        current: &AppSettings,
        resolve: impl FnOnce() -> Result<PathBuf, String>,
        wake: impl FnOnce() + Send + 'static,
    ) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        let result = match active.completion.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                Err("The preferences writer disconnected. Retry saving preferences.".into())
            }
        };
        let active = self.active.take().expect("active save completed");
        match result {
            Ok(()) => {
                self.acknowledge(&active.revision, current);
                self.saved = Some(active.revision.preferences);
            }
            Err(error) => self.error = Some(error),
        }
        self.start_pending(current, resolve, wake);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, time::Duration};

    const TIMEOUT: Duration = Duration::from_secs(10);

    fn existing_path() -> Result<PathBuf, String> {
        panic!("existing path must be retained")
    }

    fn request(file: &mut SettingsFile, preferences: &AppSettings, wake: &mpsc::Sender<()>) {
        let wake = wake.clone();
        file.save(preferences, existing_path, move || {
            let _ = wake.send(());
        });
    }

    fn settle(
        file: &mut SettingsFile,
        preferences: &AppSettings,
        wake: &mpsc::Sender<()>,
        notified: &Receiver<()>,
    ) {
        notified.recv_timeout(TIMEOUT).unwrap();
        let wake = wake.clone();
        assert!(file.poll(preferences, existing_path, move || {
            let _ = wake.send(());
        }));
    }

    #[test]
    fn loading_invalid_preferences_does_not_rewrite_them_until_an_edit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        fs::write(&path, b"invalid JSON").unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        let (wake, notified) = mpsc::channel();
        assert_eq!(file.path(), Some(path.as_path()));
        assert!(file.error().is_some());
        assert_eq!(file.close_status(), CloseStatus::Ready);
        request(&mut file, &preferences, &wake);
        assert_eq!(fs::read(&path).unwrap(), b"invalid JSON");
        assert!(file.error().is_some());
        preferences.set_font_size(20);
        file.mark_dirty();
        request(&mut file, &preferences, &wake);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(AppSettings::load(&path), (preferences, None));
        assert_eq!(file.close_status(), CloseStatus::Ready);
        assert!(file.error().is_none());
    }

    #[test]
    fn a_failed_save_remains_retryable_with_the_latest_preferences() {
        let directory = tempfile::tempdir().unwrap();
        let parent = directory.path().join("data");
        fs::write(&parent, b"not a directory").unwrap();
        let path = parent.join("settings.json");
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        let (wake, notified) = mpsc::channel();
        preferences.set_font_size(20);
        file.mark_dirty();
        request(&mut file, &preferences, &wake);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(file.close_status(), CloseStatus::Failed);
        assert!(file.error().is_some());
        assert_eq!(fs::read(&parent).unwrap(), b"not a directory");
        fs::remove_file(&parent).unwrap();
        preferences.set_font_size(22);
        file.mark_dirty();
        request(&mut file, &preferences, &wake);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(AppSettings::load(&path), (preferences, None));
        assert_eq!(file.close_status(), CloseStatus::Ready);
        assert!(file.error().is_none());
    }

    #[test]
    fn path_recovery_for_theme_reload_preserves_warning_until_save_succeeds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let (mut file, mut preferences) = SettingsFile::load(Err("missing AppData".into()));
        let (wake, notified) = mpsc::channel();
        preferences.set_font_size(20);
        file.mark_dirty();
        file.save(&preferences, || Err("still missing AppData".into()), || {});
        assert_eq!(file.close_status(), CloseStatus::Failed);
        assert_eq!(file.error(), Some("still missing AppData"));
        assert_eq!(
            file.ensure_path(|| Ok(path.clone())).unwrap(),
            path.as_path()
        );
        assert!(file.error().is_some());
        assert!(!path.exists());
        request(&mut file, &preferences, &wake);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(AppSettings::load(&path), (preferences, None));
        assert!(file.error().is_none());
        assert_eq!(file.close_status(), CloseStatus::Ready);
    }

    #[test]
    fn close_waits_for_latest_coalesced_revision_without_overlapping_writes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        let (wake, notified) = mpsc::channel();
        let (started, starts) = mpsc::channel();
        file.writer = Arc::new(move |snapshot, path| {
            let (release, released) = mpsc::channel();
            started.send((snapshot.font_size(), release)).unwrap();
            released.recv_timeout(TIMEOUT).unwrap();
            snapshot.save(path)
        });
        preferences.set_font_size(20);
        file.mark_dirty();
        request(&mut file, &preferences, &wake);
        let (size, release) = starts.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(size, 20);
        for size in 21..=24 {
            preferences.set_font_size(size);
            file.mark_dirty();
            request(&mut file, &preferences, &wake);
        }
        // A close boundary requests the current value again, not another write.
        request(&mut file, &preferences, &wake);
        assert_eq!(file.close_status(), CloseStatus::Pending);
        assert!(!path.exists());
        release.send(()).unwrap();
        settle(&mut file, &preferences, &wake, &notified);
        let (size, release) = starts.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(size, 24);
        assert_eq!(AppSettings::load(&path).0.font_size(), 20);
        assert_eq!(file.close_status(), CloseStatus::Pending);
        assert!(file.is_dirty());
        release.send(()).unwrap();
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(AppSettings::load(&path), (preferences.clone(), None));
        assert_eq!(file.close_status(), CloseStatus::Ready);
        request(&mut file, &preferences, &wake);
        assert!(!file.is_pending());
    }

    #[test]
    fn live_drag_is_not_saved_by_an_older_completion_and_revert_needs_no_write() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        let (wake, notified) = mpsc::channel();
        preferences.set_font_size(20);
        file.mark_dirty();
        request(&mut file, &preferences, &wake);
        // No poll yet: even a completed worker cannot acknowledge this edit.
        preferences.set_font_size(22);
        file.mark_dirty();
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(AppSettings::load(&path).0.font_size(), 20);
        assert!(file.is_dirty());
        assert!(!file.is_pending());
        preferences.set_font_size(20);
        file.mark_dirty();
        request(&mut file, &preferences, &wake);
        assert_eq!(file.close_status(), CloseStatus::Ready);
        assert!(!file.is_pending());
    }

    #[test]
    fn reverting_to_in_flight_value_retires_an_obsolete_queued_snapshot() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        let (wake, notified) = mpsc::channel();
        for size in [20, 22, 20] {
            preferences.set_font_size(size);
            file.mark_dirty();
            request(&mut file, &preferences, &wake);
        }
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(file.close_status(), CloseStatus::Ready);
        assert_eq!(AppSettings::load(&path), (preferences, None));
    }
    #[test]
    fn close_flushes_live_revert_even_if_a_different_snapshot_is_queued() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        let (wake, notified) = mpsc::channel();
        for size in [20, 22] {
            preferences.set_font_size(size);
            file.mark_dirty();
            request(&mut file, &preferences, &wake);
        }
        preferences.set_font_size(20);
        file.mark_dirty();
        settle(&mut file, &preferences, &wake, &notified);
        assert!(file.is_dirty());
        request(&mut file, &preferences, &wake);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(file.close_status(), CloseStatus::Pending);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(file.close_status(), CloseStatus::Ready);
        assert_eq!(AppSettings::load(&path), (preferences, None));
    }

    #[test]
    fn failed_write_keeps_previous_file_and_does_not_retry_without_a_request() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let original = AppSettings::default();
        original.save(&path).unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        let (wake, notified) = mpsc::channel();
        file.writer = Arc::new(|_, _| Err("publication failed".into()));
        preferences.set_font_size(20);
        file.mark_dirty();
        request(&mut file, &preferences, &wake);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(file.close_status(), CloseStatus::Failed);
        assert_eq!(AppSettings::load(&path), (original, None));
        assert!(!file.poll(&preferences, existing_path, || {}));
        assert_eq!(file.error(), Some("publication failed"));
        file.writer = Arc::new(AppSettings::save);
        request(&mut file, &preferences, &wake);
        settle(&mut file, &preferences, &wake, &notified);
        assert_eq!(AppSettings::load(&path), (preferences, None));
        assert_eq!(file.close_status(), CloseStatus::Ready);
    }
}
