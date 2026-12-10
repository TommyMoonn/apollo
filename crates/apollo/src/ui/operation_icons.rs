//! Map application operations to shared semantic icon roles.
use ::ui::icons::IconRole;

#[cfg(windows)]
pub(super) fn operation_icon(operation: app_core::app::Operation) -> IconRole {
    use app_core::app::Operation;
    match operation {
        Operation::AudioMix => IconRole::AudioMix,
        Operation::VideoUpscale => IconRole::VideoUpscale,
        Operation::Remux => IconRole::Remux,
        Operation::AudioExtract => IconRole::AudioExtract,
        Operation::FrameCapture => IconRole::FrameCapture,
    }
}
