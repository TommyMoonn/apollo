//! Application ownership of progressive media-tool discovery.

use std::{
    path::Path,
    sync::{
        Arc,
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use ::media::media::tools::{
    MediaTools, MediaToolsError, VideoEncoderCapabilities, VideoEncoderCapability,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaToolsState {
    Discovering,
    Ready(MediaTools),
    Unavailable(MediaToolsError),
}

type Wake = Arc<dyn Fn() + Send + Sync>;
type CapabilityProbe = Box<dyn FnOnce(&Path) -> VideoEncoderCapabilities + Send>;

enum DiscoveryAttempt {
    Base {
        completion: Receiver<Result<MediaTools, MediaToolsError>>,
        capabilities: CapabilityProbe,
        wake: Wake,
    },
    Encoders {
        completion: Receiver<VideoEncoderCapabilities>,
    },
}

pub struct MediaToolsDiscovery {
    state: MediaToolsState,
    pending: Option<DiscoveryAttempt>,
}

impl Default for MediaToolsDiscovery {
    fn default() -> Self {
        Self {
            state: MediaToolsState::Unavailable(MediaToolsError::DiscoveryFailed(
                "Media tool discovery has not started.".to_owned(),
            )),
            pending: None,
        }
    }
}

impl MediaToolsDiscovery {
    pub fn state(&self) -> &MediaToolsState {
        &self.state
    }

    pub fn ready(&self) -> Option<&MediaTools> {
        match &self.state {
            MediaToolsState::Ready(tools) => Some(tools),
            _ => None,
        }
    }

    /// Returns encoder capabilities only after discovery has settled.
    pub fn settled_capabilities(&self) -> Option<&VideoEncoderCapabilities> {
        if self.is_pending() {
            return None;
        }
        self.ready().map(|tools| &tools.video_encoders)
    }

    pub fn upscale_capabilities(
        &self,
    ) -> Option<::media::upscale::draft::UpscaleEncoderCapabilities<'_>> {
        use ::media::upscale::draft::UpscaleEncoderCapabilities;
        self.ready()?;
        Some(self.settled_capabilities().map_or(
            UpscaleEncoderCapabilities::Checking,
            UpscaleEncoderCapabilities::Ready,
        ))
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub(crate) fn start(&mut self, wake: impl Fn() + Send + Sync + 'static) -> bool {
        self.start_with(
            wake,
            ::media::media::tools::discover_base_media_tools,
            ::media::media::tools::cached_video_encoder_capabilities,
        )
    }

    pub(crate) fn start_with<B, C>(
        &mut self,
        wake: impl Fn() + Send + Sync + 'static,
        base: B,
        capabilities: C,
    ) -> bool
    where
        B: FnOnce() -> Result<MediaTools, MediaToolsError> + Send + 'static,
        C: FnOnce(&Path) -> VideoEncoderCapabilities + Send + 'static,
    {
        if self.is_pending() {
            return false;
        }
        self.state = MediaToolsState::Discovering;
        let wake: Wake = Arc::new(wake);
        let notify = wake.clone();
        match spawn_result("apollo-media-tools", notify, move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(base)).unwrap_or_else(|_| {
                Err(MediaToolsError::DiscoveryFailed(
                    "The media tool discovery worker stopped unexpectedly.".to_owned(),
                ))
            })
        }) {
            Ok(completion) => {
                self.pending = Some(DiscoveryAttempt::Base {
                    completion,
                    capabilities: Box::new(capabilities),
                    wake,
                });
            }
            Err(error) => {
                self.state = MediaToolsState::Unavailable(MediaToolsError::DiscoveryFailed(
                    format!("Media tool discovery worker could not start: {error}"),
                ));
            }
        }
        true
    }

    /// Base discovery owns only filesystem resolution. Its private result channel
    /// can be retired on close without launching any encoder child. Once encoder
    /// work starts, shutdown still waits for the bounded process queries to settle.
    pub(crate) fn begin_shutdown(&mut self) {
        if matches!(self.pending, Some(DiscoveryAttempt::Base { .. })) {
            self.pending = None;
            self.state = MediaToolsState::Unavailable(MediaToolsError::DiscoveryFailed(
                "Media tool discovery was cancelled.".to_owned(),
            ));
        }
    }

    /// Settle only the current attempt's private channel. Retiring a receiver
    /// prevents any obsolete worker from publishing into another attempt.
    pub(crate) fn poll(&mut self) -> bool {
        let Some(attempt) = self.pending.take() else {
            return false;
        };
        match attempt {
            DiscoveryAttempt::Base {
                completion,
                capabilities,
                wake,
            } => {
                let result = match completion.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => {
                        self.pending = Some(DiscoveryAttempt::Base {
                            completion,
                            capabilities,
                            wake,
                        });
                        return false;
                    }
                    Err(TryRecvError::Disconnected) => Err(MediaToolsError::DiscoveryFailed(
                        "The media tool discovery worker stopped before returning a result."
                            .to_owned(),
                    )),
                };
                match result {
                    Ok(mut tools) => {
                        let ffmpeg = tools.ffmpeg.clone();
                        match spawn_result("apollo-media-encoders", wake, move || {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                capabilities(&ffmpeg)
                            }))
                            .unwrap_or_else(|_| {
                                unavailable_capabilities(
                                    "The encoder capability worker stopped unexpectedly."
                                        .to_owned(),
                                )
                            })
                        }) {
                            Ok(completion) => {
                                self.pending = Some(DiscoveryAttempt::Encoders { completion })
                            }
                            Err(error) => {
                                tools.video_encoders = unavailable_capabilities(format!(
                                    "Encoder capability worker could not start: {error}"
                                ))
                            }
                        }
                        self.state = MediaToolsState::Ready(tools);
                    }
                    Err(error) => self.state = MediaToolsState::Unavailable(error),
                }
            }
            DiscoveryAttempt::Encoders { completion } => {
                let result = match completion.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Empty) => {
                        self.pending = Some(DiscoveryAttempt::Encoders { completion });
                        return false;
                    }
                    Err(TryRecvError::Disconnected) => unavailable_capabilities(
                        "The encoder capability worker stopped before returning a result."
                            .to_owned(),
                    ),
                };
                if let MediaToolsState::Ready(tools) = &mut self.state {
                    tools.video_encoders = result;
                }
            }
        }
        true
    }

    #[cfg(test)]
    pub(crate) fn with_state(state: MediaToolsState) -> Self {
        Self {
            state,
            ..Self::default()
        }
    }
}

fn spawn_result<T: Send + 'static>(
    name: &str,
    wake: Wake,
    work: impl FnOnce() -> T + Send + 'static,
) -> std::io::Result<Receiver<T>> {
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let _ = sender.send(work());
            wake();
        })?;
    Ok(receiver)
}

fn unavailable_capabilities(reason: String) -> VideoEncoderCapabilities {
    let failure = VideoEncoderCapability::RuntimeUnavailable { reason };
    VideoEncoderCapabilities {
        h264_nvenc: failure.clone(),
        h265_nvenc: failure,
    }
}

#[cfg(test)]
mod tests;
