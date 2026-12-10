#[cfg(any(windows, test))]
pub mod audio_extract;
#[cfg(any(windows, test))]
pub mod audio_mix;
#[cfg(windows)]
pub mod components;
pub mod design;
#[cfg(windows)]
mod dropdown;
#[cfg(windows)]
pub mod file_intake;
#[cfg(any(windows, test))]
pub mod frame_capture;
#[cfg(windows)]
mod frame_position;
#[cfg(any(windows, test))]
mod frame_preview;
#[cfg(any(windows, test))]
mod icons;
#[cfg(any(windows, test))]
pub mod layout;
#[cfg(any(windows, test))]
mod media_lifecycle;
#[cfg(any(windows, test))]
mod motion;
mod number;
#[cfg(windows)]
mod output;
pub mod queue;
#[cfg(any(windows, test))]
pub mod remux;
#[cfg(windows)]
pub mod root;
#[cfg(windows)]
mod shell;
#[cfg(windows)]
mod shortcuts;
#[cfg(any(windows, test))]
mod slider;
#[cfg(windows)]
mod text_input;
#[cfg(windows)]
mod title_bar;
#[cfg(any(windows, test))]
mod typeface_picker;
#[cfg(any(windows, test))]
pub mod upscale;
#[cfg(any(windows, test))]
pub mod workspace;

pub const DEFAULT_WINDOW_DIMENSIONS: (f32, f32) = (1024.0, 640.0);
pub const MINIMUM_CONTENT_DIMENSIONS: (f32, f32) = (400.0, 260.0);
pub const APPLY_BATCH_DEFAULTS_LABEL: &str = "Apply settings";

pub fn queue_count_label(count: usize) -> String {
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
