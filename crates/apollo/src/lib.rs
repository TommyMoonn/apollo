#[cfg(any(windows, test))]
pub mod app;
pub mod queue;
#[cfg(any(windows, test))]
pub mod ui;

#[cfg(any(windows, test))]
mod file_dialog;
#[cfg(any(windows, test))]
mod native;
#[cfg(any(windows, test))]
mod platform;
#[cfg(any(windows, test))]
mod progress_wake;
#[cfg(any(windows, test))]
mod settings;

#[cfg(test)]
use ::media::media as media_engine;
#[cfg(test)]
#[path = "../../../tests/fixtures/media_models.rs"]
mod test_fixtures;
