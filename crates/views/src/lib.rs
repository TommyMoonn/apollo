#[cfg(any(windows, test))]
mod platform;
#[cfg(test)]
#[path = "../../../tests/fixtures/media_models.rs"]
mod test_fixtures;
#[cfg(test)]
use ::media::media as media_engine;

#[cfg(windows)]
pub use platform::native::{reduce_motion, report_startup_error};
#[cfg(windows)]
pub use root::open_root;

#[cfg(any(windows, test))]
mod audio_extract;
#[cfg(any(windows, test))]
mod audio_mix;
#[cfg(any(windows, test))]
mod field_specs;
#[cfg(windows)]
mod file_intake;
#[cfg(any(windows, test))]
mod frame_capture;
#[cfg(windows)]
mod frame_position;
#[cfg(any(windows, test))]
mod frame_preview;
#[cfg(any(windows, test))]
mod layout;
#[cfg(any(windows, test))]
mod media_lifecycle;
#[cfg(windows)]
mod operation_icons;
#[cfg(windows)]
mod output;
#[cfg(any(windows, test))]
mod queue;
#[cfg(any(windows, test))]
mod remux;
#[cfg(windows)]
mod root;
#[cfg(any(windows, test))]
mod settings_file;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod shortcuts;
#[cfg(any(windows, test))]
mod surface;
#[cfg(windows)]
mod title_bar;
#[cfg(any(windows, test))]
mod upscale;
#[cfg(any(windows, test))]
mod workspace;

#[cfg(windows)]
const APPLY_BATCH_DEFAULTS_LABEL: &str = "Apply settings";

#[cfg(any(windows, test))]
fn queue_count_label(count: usize) -> String {
    if count == 0 {
        "Queue".to_owned()
    } else {
        format!("Queue ({count})")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn queue_label_shows_only_unfinished_count() {
        for (count, expected) in [
            (0, "Queue"),
            (1, "Queue (1)"),
            (99, "Queue (99)"),
            (1000, "Queue (1000)"),
        ] {
            assert_eq!(super::queue_count_label(count), expected);
        }
    }
}
