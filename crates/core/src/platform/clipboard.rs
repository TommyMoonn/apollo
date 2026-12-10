//! Core-owned background clipboard publication. Media validates, extracts and decodes pixels.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
};

use ::media::frame_capture::clipboard::{
    CopyFrameError, CopyFrameImage, CopyFrameRequest, decode_copy_frame_png,
};

#[derive(Clone, Default)]
struct ClipboardPublication(Arc<AtomicBool>);

impl ClipboardPublication {
    fn retire(&self) {
        self.0.store(true, Ordering::Release);
    }

    fn commit(
        &self,
        publish: impl FnOnce() -> Result<(), CopyFrameError>,
    ) -> Result<(), CopyFrameError> {
        // Claim the publication before touching the clipboard. Retirement before
        // this point prevents publication; an already claimed native transaction
        // may finish. Never block the UI thread waiting for native clipboard calls.
        if self.0.swap(true, Ordering::AcqRel) {
            return Err(CopyFrameError::Cancelled);
        }
        publish()
    }
}

pub(crate) struct CopyFrameWorker {
    pub(crate) request: CopyFrameRequest,
    receiver: Receiver<Result<(), CopyFrameError>>,
    publication: ClipboardPublication,
}

impl CopyFrameWorker {
    pub(crate) fn spawn(
        request: CopyFrameRequest,
        png_bytes: Vec<u8>,
        native_window: Option<isize>,
        wake: impl FnOnce() + Send + 'static,
    ) -> Result<Self, CopyFrameError> {
        Self::spawn_with(request, wake, move |request, publication| {
            let image = decode_copy_frame_png(&png_bytes, request.source_size)?;
            publish_image_to_clipboard(&image, native_window, publication)
        })
    }

    fn spawn_with<F>(
        request: CopyFrameRequest,
        wake: impl FnOnce() + Send + 'static,
        work: F,
    ) -> Result<Self, CopyFrameError>
    where
        F: FnOnce(&CopyFrameRequest, &ClipboardPublication) -> Result<(), CopyFrameError>
            + Send
            + 'static,
    {
        let (sender, receiver) = mpsc::sync_channel(1);
        let worker_request = request.clone();
        let publication = ClipboardPublication::default();
        let worker_publication = publication.clone();
        thread::Builder::new()
            .name("apollo-copy-frame".to_owned())
            .spawn(move || {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    work(&worker_request, &worker_publication)
                }))
                .unwrap_or(Err(CopyFrameError::WorkerStopped));
                let _ = sender.send(result);
                wake();
            })
            .map_err(|error| CopyFrameError::WorkerStart(error.kind()))?;
        Ok(Self {
            request,
            receiver,
            publication,
        })
    }

    pub(crate) fn retire(&self) {
        self.publication.retire();
    }

    pub(crate) fn poll(&self) -> Option<Result<(), CopyFrameError>> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(CopyFrameError::WorkerStopped)),
        }
    }
}

impl Drop for CopyFrameWorker {
    fn drop(&mut self) {
        self.retire();
    }
}

#[cfg(windows)]
fn dibv5_payload_size(image: &CopyFrameImage) -> Result<usize, CopyFrameError> {
    // The media decoder has already validated dimensions and the exact RGBA length.
    std::mem::size_of::<windows::Win32::Graphics::Gdi::BITMAPV5HEADER>()
        .checked_add(image.rgba().len())
        .ok_or_else(|| CopyFrameError::Clipboard("clipboard allocation overflowed".to_owned()))
}

#[cfg(windows)]
fn write_dibv5_payload(
    image: &CopyFrameImage,
    destination: &mut [u8],
) -> Result<(), CopyFrameError> {
    use std::{mem::size_of, ptr};

    use windows::Win32::{
        Graphics::Gdi::{BI_BITFIELDS, BITMAPV5HEADER, LCS_GM_IMAGES},
        UI::ColorSystem::LCS_sRGB,
    };

    let [width, height] = image.size();
    let pixel_bytes = image.rgba().len();
    if destination.len() != dibv5_payload_size(image)? {
        return Err(CopyFrameError::Clipboard(
            "clipboard image allocation has an unexpected size".to_owned(),
        ));
    }
    let width = i32::try_from(width).map_err(|_| {
        CopyFrameError::Clipboard("frame width exceeds Windows bitmap limits".to_owned())
    })?;
    let height = i32::try_from(height).map_err(|_| {
        CopyFrameError::Clipboard("frame height exceeds Windows bitmap limits".to_owned())
    })?;
    let size_image = u32::try_from(pixel_bytes).map_err(|_| {
        CopyFrameError::Clipboard("frame pixels exceed Windows bitmap limits".to_owned())
    })?;
    let header = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: width,
        bV5Height: -height,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: size_image,
        bV5RedMask: 0x00ff_0000,
        bV5GreenMask: 0x0000_ff00,
        bV5BlueMask: 0x0000_00ff,
        bV5AlphaMask: 0xff00_0000,
        bV5CSType: LCS_sRGB.0 as u32,
        bV5Intent: LCS_GM_IMAGES as u32,
        ..Default::default()
    };

    unsafe {
        ptr::copy_nonoverlapping(
            (&header as *const BITMAPV5HEADER).cast::<u8>(),
            destination.as_mut_ptr(),
            size_of::<BITMAPV5HEADER>(),
        );
        let pixels = destination.as_mut_ptr().add(size_of::<BITMAPV5HEADER>());
        for (index, rgba) in image.rgba().as_chunks::<4>().0.iter().enumerate() {
            let bgra = pixels.add(index * 4);
            *bgra = rgba[2];
            *bgra.add(1) = rgba[1];
            *bgra.add(2) = rgba[0];
            *bgra.add(3) = rgba[3];
        }
    }
    Ok(())
}

#[cfg(windows)]
fn publish_image_to_clipboard(
    image: &CopyFrameImage,
    native_window: Option<isize>,
    publication: &ClipboardPublication,
) -> Result<(), CopyFrameError> {
    use windows::Win32::{
        Foundation::{GlobalFree, HANDLE, HWND},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        },
    };

    const CF_DIBV5: u32 = 17;

    struct ClipboardGuard;
    impl Drop for ClipboardGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseClipboard();
            }
        }
    }

    let native_window = native_window.ok_or_else(|| {
        CopyFrameError::Clipboard("Apollo's native window handle is unavailable".to_owned())
    })?;
    let total_bytes = dibv5_payload_size(image)?;

    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, total_bytes).map_err(|error| {
            CopyFrameError::Clipboard(format!("could not allocate clipboard image: {error}"))
        })?;
        let destination = GlobalLock(memory).cast::<u8>();
        if destination.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(CopyFrameError::Clipboard(
                "could not lock clipboard image memory".to_owned(),
            ));
        }
        let destination = std::slice::from_raw_parts_mut(destination, total_bytes);
        if let Err(error) = write_dibv5_payload(image, destination) {
            let _ = GlobalUnlock(memory);
            let _ = GlobalFree(Some(memory));
            return Err(error);
        }
        let _ = GlobalUnlock(memory);
        // Prepare the complete allocation before opening or clearing the clipboard.
        // The publication claim prevents a retired decode from clearing the clipboard.
        let result = publication.commit(|| {
            OpenClipboard(Some(HWND(native_window as *mut _))).map_err(|error| {
                CopyFrameError::Clipboard(format!("could not open clipboard: {error}"))
            })?;
            let _guard = ClipboardGuard;
            EmptyClipboard().map_err(|error| {
                CopyFrameError::Clipboard(format!("could not clear clipboard: {error}"))
            })?;
            SetClipboardData(CF_DIBV5, Some(HANDLE(memory.0))).map_err(|error| {
                CopyFrameError::Clipboard(format!("could not publish clipboard image: {error}"))
            })?;
            Ok(())
        });
        if result.is_err() {
            let _ = GlobalFree(Some(memory));
        }
        result?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn publish_image_to_clipboard(
    _image: &CopyFrameImage,
    _native_window: Option<isize>,
    publication: &ClipboardPublication,
) -> Result<(), CopyFrameError> {
    publication.commit(|| {
        Err(CopyFrameError::Clipboard(
            "image clipboard publication is supported only on Windows".to_owned(),
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::media::{
        frame_capture::model::FrameTimestamp,
        media::{
            intake::SourceIdentity,
            model::{MediaFile, VideoStream},
        },
    };
    use std::{
        fs,
        sync::{Mutex, atomic::AtomicUsize},
        time::Duration,
    };

    fn request() -> (tempfile::TempDir, CopyFrameRequest) {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("source.mp4");
        fs::write(&path, b"source").unwrap();
        let identity = SourceIdentity::read(&path).unwrap();
        let media = MediaFile {
            path,
            duration: Some(Duration::from_secs(30)),
            streams: Vec::new(),
            video_streams: vec![VideoStream {
                stream_index: 7,
                codec: Some("h264".to_owned()),
                width: Some(4),
                height: Some(2),
                frame_rate: None,
                format: Default::default(),
            }],
            audio_streams: Vec::new(),
        };
        let request = CopyFrameRequest::new(
            &identity,
            &media,
            FrameTimestamp::from_milliseconds(1_250).into(),
        )
        .unwrap();
        (directory, request)
    }

    #[cfg(windows)]
    #[test]
    fn windows_clipboard_payload_is_top_down_dibv5_with_bgra_pixels() {
        use std::mem::size_of;

        use windows::Win32::Graphics::Gdi::{BI_BITFIELDS, BITMAPV5HEADER};

        let rgba =
            image::RgbaImage::from_raw(2, 1, vec![0x11, 0x22, 0x33, 0x44, 0xaa, 0xbb, 0xcc, 0xdd])
                .unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let image = decode_copy_frame_png(png.get_ref(), [2, 1]).unwrap();
        let mut payload = vec![0; dibv5_payload_size(&image).unwrap()];
        write_dibv5_payload(&image, &mut payload).unwrap();

        let header = unsafe { payload.as_ptr().cast::<BITMAPV5HEADER>().read_unaligned() };
        assert_eq!(header.bV5Size as usize, size_of::<BITMAPV5HEADER>());
        assert_eq!([header.bV5Width, header.bV5Height], [2, -1]);
        assert_eq!(header.bV5BitCount, 32);
        assert_eq!(header.bV5Compression, BI_BITFIELDS);
        assert_eq!(header.bV5SizeImage, 8);
        assert_eq!(header.bV5AlphaMask, 0xff00_0000);
        assert_eq!(
            &payload[size_of::<BITMAPV5HEADER>()..],
            &[0x33, 0x22, 0x11, 0x44, 0xcc, 0xbb, 0xaa, 0xdd]
        );
    }

    #[test]
    fn background_worker_keeps_the_original_request_and_runs_publication_work() {
        let (_directory, request) = request();
        let observed = Arc::new(Mutex::new(None));
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let worker = CopyFrameWorker::spawn_with(
            request.clone(),
            move || {
                let _ = wake_tx.send(());
            },
            {
                let observed = Arc::clone(&observed);
                move |request, publication| {
                    publication.commit(|| {
                        *observed.lock().unwrap() =
                            Some((request.source_identity.clone(), request.position));
                        Ok(())
                    })
                }
            },
        )
        .unwrap();

        wake_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("copy worker did not signal completion");
        assert_eq!(worker.poll(), Some(Ok(())));
        assert_eq!(
            observed.lock().unwrap().as_ref(),
            Some(&(request.source_identity, request.position))
        );
    }

    #[test]
    fn retiring_worker_during_decode_prevents_clipboard_publication() {
        let (_directory, request) = request();
        let (started_tx, started_rx) = std::sync::mpsc::channel();
        let (resume_tx, resume_rx) = std::sync::mpsc::channel();
        let (wake_tx, wake_rx) = std::sync::mpsc::channel();
        let published = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&published);
        let worker = CopyFrameWorker::spawn_with(
            request,
            move || {
                let _ = wake_tx.send(());
            },
            move |_, publication| {
                started_tx.send(()).unwrap();
                resume_rx
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
                publication.commit(|| {
                    observed.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
            },
        )
        .unwrap();
        started_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        drop(worker);
        resume_tx.send(()).unwrap();
        wake_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        assert_eq!(published.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn retirement_after_claim_allows_transaction_to_finish() {
        let (_directory, request) = request();
        let (claimed_tx, claimed_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let (wake_tx, wake_rx) = mpsc::channel();
        let worker = CopyFrameWorker::spawn_with(
            request,
            move || wake_tx.send(()).unwrap(),
            move |_, publication| {
                publication.commit(|| {
                    claimed_tx.send(()).unwrap();
                    resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                    Ok(())
                })
            },
        )
        .unwrap();
        claimed_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        worker.retire();
        assert!(worker.poll().is_none());
        resume_tx.send(()).unwrap();
        wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(worker.poll(), Some(Ok(())));
    }

    #[test]
    fn worker_reports_publication_failure_and_panic_before_waking() {
        let (_directory, request) = request();
        let (wake_tx, wake_rx) = mpsc::channel();
        let failure = CopyFrameError::Clipboard("clipboard is busy".to_owned());
        let expected = failure.clone();
        let worker = CopyFrameWorker::spawn_with(
            request.clone(),
            move || wake_tx.send(()).unwrap(),
            move |_, publication| publication.commit(|| Err(failure)),
        )
        .unwrap();
        wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(worker.poll(), Some(Err(expected)));

        let (wake_tx, wake_rx) = mpsc::channel();
        let worker = CopyFrameWorker::spawn_with(
            request,
            move || wake_tx.send(()).unwrap(),
            |_, _| panic!("simulated worker failure"),
        )
        .unwrap();
        wake_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(worker.poll(), Some(Err(CopyFrameError::WorkerStopped)));
    }
}
