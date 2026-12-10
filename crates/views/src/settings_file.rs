//! Window-lifetime persistence bookkeeping; typed preferences remain in core.
use app_core::settings::AppSettings;
use std::path::{Path, PathBuf};

pub(crate) struct SettingsFile {
    path: Option<PathBuf>,
    error: Option<String>,
    dirty: bool,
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
        (
            Self {
                path,
                error,
                dirty: false,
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
        self.dirty
    }

    pub(crate) fn mark_dirty(&mut self) {
        self.dirty = true;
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

    pub(crate) fn save(
        &mut self,
        preferences: &AppSettings,
        resolve: impl FnOnce() -> Result<PathBuf, String>,
    ) {
        if !self.dirty {
            return;
        }
        let result = self
            .ensure_path(resolve)
            .and_then(|path| preferences.save(path));
        match result {
            Ok(()) => {
                self.dirty = false;
                self.error = None;
            }
            Err(error) => self.error = Some(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn loading_invalid_preferences_does_not_rewrite_them_until_an_edit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        fs::write(&path, b"invalid JSON").unwrap();
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        assert_eq!(file.path(), Some(path.as_path()));
        assert!(file.error().is_some());
        assert!(!file.is_dirty());
        file.save(&preferences, || panic!("existing path must be retained"));
        assert_eq!(fs::read(&path).unwrap(), b"invalid JSON");
        assert!(file.error().is_some());
        preferences.set_font_size(20);
        file.mark_dirty();
        file.save(&preferences, || panic!("existing path must be retained"));
        assert_eq!(AppSettings::load(&path), (preferences, None));
        assert!(!file.is_dirty());
        assert!(file.error().is_none());
    }

    #[test]
    fn a_failed_save_remains_retryable_with_the_latest_preferences() {
        let directory = tempfile::tempdir().unwrap();
        let parent = directory.path().join("data");
        fs::write(&parent, b"not a directory").unwrap();
        let path = parent.join("settings.json");
        let (mut file, mut preferences) = SettingsFile::load(Ok(path.clone()));
        preferences.set_font_size(20);
        file.mark_dirty();
        file.save(&preferences, || panic!("existing path must be retained"));
        assert!(file.is_dirty());
        assert!(file.error().is_some());
        assert_eq!(fs::read(&parent).unwrap(), b"not a directory");
        fs::remove_file(&parent).unwrap();
        preferences.set_font_size(22);
        file.save(&preferences, || panic!("existing path must be retained"));
        assert_eq!(AppSettings::load(&path), (preferences, None));
        assert!(!file.is_dirty());
        assert!(file.error().is_none());
    }

    #[test]
    fn path_recovery_for_theme_reload_preserves_warning_until_save_succeeds() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("settings.json");
        let (mut file, preferences) = SettingsFile::load(Err("missing AppData".into()));
        file.mark_dirty();
        file.save(&preferences, || Err("still missing AppData".into()));
        assert!(file.is_dirty());
        assert_eq!(file.error(), Some("still missing AppData"));
        assert_eq!(
            file.ensure_path(|| Ok(path.clone())).unwrap(),
            path.as_path()
        );
        assert!(file.error().is_some());
        assert!(!path.exists());
        file.save(&preferences, || panic!("recovered path must be retained"));
        assert_eq!(AppSettings::load(&path), (preferences, None));
        assert!(file.error().is_none());
        assert!(!file.is_dirty());
    }
}
