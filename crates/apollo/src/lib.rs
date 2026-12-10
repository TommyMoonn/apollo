#[cfg(any(windows, test))]
mod file_dialog;
#[cfg(any(windows, test))]
mod native;
#[cfg(test)]
#[path = "../../../tests/fixtures/media_models.rs"]
mod test_fixtures;
#[cfg(any(windows, test))]
pub mod ui;

#[cfg(test)]
use ::media::media as media_engine;
