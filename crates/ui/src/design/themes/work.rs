//! One owned theme file action at a time. The root keeps the last usable palette
//! while the worker reads or updates the catalog; only completion replaces it.
use std::{
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use super::ResolvedThemes;
use app_core::settings::AppSettings;

pub enum ThemeAction {
    Reload,
    Import(PathBuf),
    Export { id: String, destination: PathBuf },
    Remove(String),
    Reveal,
}

#[derive(Default)]
pub struct ThemeCompletion {
    pub catalog: Option<ResolvedThemes>,
    pub message: Option<String>,
    pub reveal: Option<PathBuf>,
}

impl ThemeAction {
    fn execute(
        self,
        themes: &ResolvedThemes,
        preferences: &AppSettings,
        settings_path: Option<PathBuf>,
    ) -> Result<ThemeCompletion, String> {
        let reload = || ResolvedThemes::load(preferences, settings_path.as_deref());
        Ok(match self {
            Self::Reload => ThemeCompletion {
                catalog: Some(reload()),
                ..Default::default()
            },
            Self::Import(source) => {
                let id = themes.import(&source)?;
                ThemeCompletion {
                    catalog: Some(reload()),
                    message: Some(format!("Imported '{id}'. Choose its variant below.")),
                    ..Default::default()
                }
            }
            Self::Export { id, destination } => {
                themes.export(&id, &destination)?;
                ThemeCompletion {
                    message: Some(format!("Exported '{id}'.")),
                    ..Default::default()
                }
            }
            Self::Remove(id) => {
                let result = themes.remove(&id);
                ThemeCompletion {
                    catalog: Some(reload()),
                    message: Some(match result {
                        Ok(()) => format!(
                            "Removed '{id}'. Any assigned slot uses its built-in fallback until reassigned."
                        ),
                        Err(error) => format!("Could not remove theme: {error}"),
                    }),
                    ..Default::default()
                }
            }
            Self::Reveal => ThemeCompletion {
                reveal: Some(themes.ensure_directory()?.to_owned()),
                ..Default::default()
            },
        })
    }
}

#[derive(Default)]
pub struct ThemeWork {
    active: Option<Receiver<Result<ThemeCompletion, String>>>,
}

impl ThemeWork {
    pub fn is_pending(&self) -> bool {
        self.active.is_some()
    }

    pub fn start(
        &mut self,
        action: ThemeAction,
        themes: Arc<ResolvedThemes>,
        preferences: AppSettings,
        settings_path: Option<PathBuf>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<(), String> {
        self.start_with(
            move || action.execute(&themes, &preferences, settings_path),
            wake,
        )
    }

    fn start_with(
        &mut self,
        work: impl FnOnce() -> Result<ThemeCompletion, String> + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<(), String> {
        if self.is_pending() {
            return Err("Another theme action is still pending.".into());
        }
        let (sender, completion) = mpsc::sync_channel(1);
        thread::Builder::new()
            .name("apollo-theme-action".into())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work))
                    .unwrap_or_else(|_| {
                        Err("The theme worker stopped unexpectedly. Retry the action.".into())
                    });
                let _ = sender.send(result);
                wake();
            })
            .map_err(|error| format!("Could not start theme worker: {error}"))?;
        self.active = Some(completion);
        Ok(())
    }

    pub fn poll(&mut self) -> Option<Result<ThemeCompletion, String>> {
        let result = match self.active.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => {
                Err("The theme worker disconnected. Retry the action.".into())
            }
        };
        self.active = None;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::settings::{ThemePolarity, ThemePreference};
    use std::{fs, time::Duration};

    const GUARD: Duration = Duration::from_secs(10);
    const THEME: &[u8] = br##"{"version":1,"id":"custom","name":"Custom","variants":{"dark":{"base":"dark","colors":{"background":"#181818"}}}}"##;

    #[test]
    fn action_remains_owned_until_consumed_and_failure_allows_retry() {
        let mut work = ThemeWork::default();
        let (entered_tx, entered) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let (wake_tx, wake) = mpsc::channel();
        work.start_with(
            move || {
                entered_tx.send(()).unwrap();
                released.recv_timeout(GUARD).unwrap();
                Err("controlled failure".into())
            },
            move || {
                wake_tx.send(()).unwrap();
            },
        )
        .unwrap();
        entered.recv_timeout(GUARD).unwrap();
        assert!(work.is_pending());
        assert!(work.poll().is_none());
        assert!(
            work.start_with(|| panic!("overlapping action must not run"), || {})
                .is_err()
        );
        release.send(()).unwrap();
        wake.recv_timeout(GUARD).unwrap();
        // Close must still wait until the terminal result is consumed.
        assert!(work.is_pending());
        assert!(matches!(work.poll(), Some(Err(error)) if error == "controlled failure"));
        assert!(!work.is_pending());
        let (wake_tx, wake) = mpsc::channel();
        work.start_with(
            || Ok(ThemeCompletion::default()),
            move || {
                wake_tx.send(()).unwrap();
            },
        )
        .unwrap();
        wake.recv_timeout(GUARD).unwrap();
        assert!(matches!(work.poll(), Some(Ok(_))));
        assert!(!work.is_pending());
    }

    #[test]
    fn file_actions_publish_catalog_and_preserve_external_changes() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("settings.json");
        let source = temp.path().join("source.json");
        let destination = temp.path().join("export.json");
        fs::write(&source, THEME).unwrap();
        let mut settings = AppSettings::default();
        settings.set_theme_id(ThemePolarity::Dark, "custom");
        let mut catalog = Arc::new(ResolvedThemes::load_selected(&settings, Some(&path)));
        let mut worker = ThemeWork::default();
        let run = |worker: &mut ThemeWork, action, catalog: &Arc<ResolvedThemes>| {
            let (tx, rx) = mpsc::channel();
            worker
                .start(
                    action,
                    Arc::clone(catalog),
                    settings.clone(),
                    Some(path.clone()),
                    move || {
                        tx.send(()).unwrap();
                    },
                )
                .unwrap();
            rx.recv_timeout(GUARD).unwrap();
            worker.poll().expect("completion published before wake")
        };
        assert!(
            catalog
                .effective(ThemePreference::Dark, false)
                .warning
                .is_some()
        );
        let revealed = run(&mut worker, ThemeAction::Reveal, &catalog)
            .unwrap()
            .reveal
            .unwrap();
        assert!(revealed.is_dir());
        let imported = run(&mut worker, ThemeAction::Import(source.clone()), &catalog).unwrap();
        assert!(imported.message.is_some());
        catalog = Arc::new(imported.catalog.unwrap());
        assert_eq!(
            catalog
                .effective(ThemePreference::Dark, false)
                .palette
                .background,
            0x181818ff
        );
        assert!(run(&mut worker, ThemeAction::Import(source.clone()), &catalog).is_err());
        let export = || ThemeAction::Export {
            id: "custom".into(),
            destination: destination.clone(),
        };
        assert!(run(&mut worker, export(), &catalog).is_ok());
        assert!(run(&mut worker, export(), &catalog).is_err());
        assert_eq!(fs::read(&destination).unwrap(), THEME);
        let installed = revealed.join("custom.json");
        fs::write(&installed, b"externally changed").unwrap();
        let removed = run(&mut worker, ThemeAction::Remove("custom".into()), &catalog).unwrap();
        assert!(removed.message.unwrap().contains("changed on disk"));
        assert_eq!(fs::read(&installed).unwrap(), b"externally changed");
        catalog = Arc::new(removed.catalog.unwrap());
        assert!(
            catalog
                .effective(ThemePreference::Dark, false)
                .warning
                .is_some()
        );
        fs::write(&installed, THEME).unwrap();
        catalog = Arc::new(
            run(&mut worker, ThemeAction::Reload, &catalog)
                .unwrap()
                .catalog
                .unwrap(),
        );
        let removed = run(&mut worker, ThemeAction::Remove("custom".into()), &catalog).unwrap();
        assert!(
            removed
                .catalog
                .unwrap()
                .effective(ThemePreference::Dark, false)
                .warning
                .is_some()
        );
        assert!(!installed.exists());
        assert_eq!(fs::read(&source).unwrap(), THEME);
    }
}
