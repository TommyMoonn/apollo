//! Native window handles and shell actions shared by presentation adapters.
use raw_window_handle::HasWindowHandle;
#[cfg(target_os = "windows")]
use raw_window_handle::RawWindowHandle;
#[cfg(not(windows))]
use std::process::Command;
use std::{io, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowOwner {
    #[cfg(target_os = "windows")]
    hwnd: isize,
}

impl WindowOwner {
    #[cfg_attr(
        not(windows),
        allow(dead_code, reason = "Native GPUI entry is Windows-only")
    )]
    pub(crate) fn from_window(window: &impl HasWindowHandle) -> Result<Self, String> {
        let handle = window.window_handle().map_err(|error| error.to_string())?;
        match handle.as_raw() {
            #[cfg(target_os = "windows")]
            RawWindowHandle::Win32(handle) => Ok(Self {
                hwnd: handle.hwnd.get(),
            }),
            _ => Err("Apollo's native window handle is unavailable on this platform.".to_owned()),
        }
    }

    #[cfg(target_os = "windows")]
    pub(crate) const fn native_handle(self) -> isize {
        self.hwnd
    }
}

/// Outcome actions operate on the recorded published file, never the requested destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OutputAction {
    Open,
    Reveal,
}

impl OutputAction {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Open => "Open output",
            Self::Reveal => "Show in folder",
        }
    }

    pub(crate) fn run(self, path: &Path) -> io::Result<()> {
        self.run_with(path, launch_output)
    }

    fn run_with(
        self,
        path: &Path,
        launch: impl FnOnce(Self, &Path) -> io::Result<()>,
    ) -> io::Result<()> {
        if !path.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "The output file is unavailable",
            ));
        }
        launch(self, path)
    }
}

#[cfg(windows)]
pub(crate) fn open_directory(path: &Path) -> io::Result<()> {
    if !path.metadata()?.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "The directory is unavailable",
        ));
    }
    launch_output(OutputAction::Open, path)
}

#[cfg(windows)]
fn launch_output(action: OutputAction, path: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::{
            System::Com::{
                COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            UI::{
                Shell::{SHOpenFolderAndSelectItems, SHParseDisplayName, ShellExecuteW},
                WindowsAndMessaging::SW_SHOWNORMAL,
            },
        },
        core::{PCWSTR, w},
    };

    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // Shell extensions require COM. GPUI already initializes OLE on this thread;
    // a successful initialization (including S_FALSE) must still be balanced.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() }.map_err(io::Error::other)?;
    let result = match action {
        OutputAction::Open => {
            let result = unsafe {
                ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    SW_SHOWNORMAL,
                )
            };
            if result.0 as isize <= 32 {
                Err(io::Error::other(format!(
                    "Windows shell returned error {}",
                    result.0 as isize
                )))
            } else {
                Ok(())
            }
        }
        OutputAction::Reveal => {
            let mut item = std::ptr::null_mut();
            match unsafe { SHParseDisplayName(PCWSTR(path.as_ptr()), None, &mut item, 0, None) } {
                Ok(()) => {
                    // With no child list, the absolute item ID selects the file in its parent.
                    let result = unsafe { SHOpenFolderAndSelectItems(item, None, 0) };
                    unsafe { CoTaskMemFree(Some(item.cast())) };
                    result.map_err(io::Error::other)
                }
                Err(error) => Err(io::Error::other(error)),
            }
        }
    };
    unsafe { CoUninitialize() };
    result
}

#[cfg(not(windows))]
fn launch_output(action: OutputAction, path: &Path) -> io::Result<()> {
    // The retained non-Windows adapter opens the containing folder; Explorer selects the actual file.
    let path = match action {
        OutputAction::Open => path,
        OutputAction::Reveal => path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "The output directory is unavailable",
            )
        })?,
    };
    #[cfg(target_os = "macos")]
    let mut command = Command::new("open");
    #[cfg(not(target_os = "macos"))]
    let mut command = Command::new("xdg-open");
    command.arg(path).spawn().map(|_| ())
}

/// Use the executable's existing icon resource for the native GPUI window.
#[cfg(windows)]
pub(crate) fn set_application_icon(window: &impl HasWindowHandle) -> Result<(), String> {
    use std::ptr;
    use windows_sys::Win32::{
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{ICON_BIG, ICON_SMALL, LoadIconW, SendMessageW, WM_SETICON},
    };

    let owner = WindowOwner::from_window(window)?;
    // Resource 1 is embedded by assets/apollo.rc. LoadIconW returns a shared icon;
    // Windows retains it for the module lifetime and it must not be destroyed.
    // The window is live and belongs to this UI thread during initialization.
    unsafe {
        let module = GetModuleHandleW(ptr::null());
        if module.is_null() {
            return Err(format!(
                "Could not locate Apollo's executable: {}",
                io::Error::last_os_error()
            ));
        }
        // Win32 interprets this value as a resource ID, not a memory address.
        let icon = LoadIconW(module, ptr::without_provenance::<u16>(1));
        if icon.is_null() {
            return Err(format!(
                "Could not load Apollo's window icon: {}",
                io::Error::last_os_error()
            ));
        }
        let hwnd = owner.native_handle() as _;
        SendMessageW(hwnd, WM_SETICON, ICON_BIG as usize, icon as isize);
        SendMessageW(hwnd, WM_SETICON, ICON_SMALL as usize, icon as isize);
    }
    Ok(())
}

/// Read the Windows client-area animation preference. The UI refreshes it on native window activation.
#[cfg(windows)]
pub(crate) fn reduce_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };
    let mut enabled: i32 = 1;
    // The query writes one Win32 BOOL into the supplied buffer.
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut enabled).cast(), 0)
    };
    ok != 0 && enabled == 0
}

/// Mica is only implemented by the pinned GPUI backend on build 22621+.
#[cfg(windows)]
pub(crate) fn mica_available() -> bool {
    use windows::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    unsafe { RtlGetVersion(&mut version) }.is_ok() && version.dwBuildNumber >= 22621
}

#[cfg(windows)]
pub(crate) fn high_contrast_enabled() -> bool {
    use windows::Win32::UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{
            SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
        },
    };
    let mut settings = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            settings.cbSize,
            Some((&raw mut settings).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok();
    ok && settings.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// Native material ownership is separate from the saved appearance preference
/// only while an opaque replacement frame is being presented. In particular,
/// an opaque window must not keep an unused backdrop installed.
#[cfg(any(windows, test))]
pub(crate) struct BackdropLifecycle {
    applied: crate::settings::BackgroundMode,
    release: Option<ReleasePhase>,
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReleasePhase {
    AwaitingOpaqueFrame,
    AwaitingPresentation,
}

#[cfg(any(windows, test))]
impl Default for BackdropLifecycle {
    fn default() -> Self {
        Self {
            applied: crate::settings::BackgroundMode::Opaque,
            release: None,
        }
    }
}

#[cfg(any(windows, test))]
impl BackdropLifecycle {
    pub(crate) fn reconcile(
        &mut self,
        desired: crate::settings::BackgroundMode,
        apply: impl FnOnce(
            crate::settings::BackgroundMode,
            crate::settings::BackgroundMode,
        ) -> Result<(), String>,
    ) -> Result<(), String> {
        use crate::settings::BackgroundMode::Opaque;
        if self.applied == desired {
            self.release = None;
        } else if desired == Opaque {
            // The old presented frame can still contain alpha. Ask the view
            // to submit its fully opaque backing before retiring the material.
            self.release
                .get_or_insert(ReleasePhase::AwaitingOpaqueFrame);
        } else {
            apply(self.applied, desired)?;
            self.applied = desired;
            self.release = None;
        }
        Ok(())
    }

    /// Called from rendering the opaque replacement frame, not its input event.
    /// GPUI's next-frame callback runs after that frame's draw/present sequence.
    pub(crate) fn schedule_release_after_opaque_frame(&mut self) -> bool {
        if self.release == Some(ReleasePhase::AwaitingOpaqueFrame) {
            self.release = Some(ReleasePhase::AwaitingPresentation);
            true
        } else {
            false
        }
    }

    pub(crate) fn release_after_frame(
        &mut self,
        desired: crate::settings::BackgroundMode,
        apply: impl FnOnce(
            crate::settings::BackgroundMode,
            crate::settings::BackgroundMode,
        ) -> Result<(), String>,
    ) -> Result<(), String> {
        use crate::settings::BackgroundMode::Opaque;
        if desired != Opaque || self.release != Some(ReleasePhase::AwaitingPresentation) {
            return Ok(());
        }
        // Do not retry continuously if a native request fails. Keep the actual
        // applied state so a subsequent preference reconciliation can retry.
        self.release = None;
        apply(self.applied, Opaque)?;
        self.applied = Opaque;
        Ok(())
    }
}

/// Keep the GPUI render target transparent while switching system materials.
/// On build 22621+, both materials are values of one DWM attribute. Mixing
/// legacy accent and DWM APIs can expose the unfiltered desktop during cleanup.
#[cfg(any(windows, test))]
pub(crate) fn transition_background(
    previous: crate::settings::BackgroundMode,
    next: crate::settings::BackgroundMode,
    system_backdrops: bool,
    mut set_renderer: impl FnMut(crate::settings::BackgroundMode),
    mut set_system: impl FnMut(crate::settings::BackgroundMode) -> Result<(), String>,
) -> Result<(), String> {
    use crate::settings::BackgroundMode::{Mica, Opaque};
    if previous == next {
        return Ok(());
    }
    if !system_backdrops {
        set_renderer(next);
        return Ok(());
    }
    if previous == Opaque {
        // Compatibility bridge for the pinned GPUI Windows backend: its
        // Mica mode selects the alpha clear and uses DWM rather than legacy
        // accent. The requested DWM material is then applied while the last
        // frame is still opaque. Remove this bridge when GPUI owns all three
        // modern DWM modes itself.
        set_renderer(Mica);
        if let Err(error) = set_system(next) {
            set_renderer(Opaque);
            let _ = set_system(Opaque);
            return Err(error);
        }
    } else {
        // A material-to-material switch is exactly one compositor request.
        // Do not change GPUI's alpha-clear mode or clear either material.
        set_system(next)?;
        if next == Opaque {
            set_renderer(Opaque);
        }
    }
    Ok(())
}

/// Apply a native material change at the frame boundary selected by the root.
/// GPUI owns the render clear mode, while the modern DWM API owns both materials.
#[cfg(windows)]
pub(crate) fn apply_window_background(
    window: &gpui::Window,
    previous: crate::settings::BackgroundMode,
    next: crate::settings::BackgroundMode,
    system_backdrops: bool,
) -> Result<(), String> {
    use crate::settings::BackgroundMode::{Blurred, Mica, Opaque};
    use gpui::WindowBackgroundAppearance;
    use windows::Win32::Graphics::Dwm::DwmFlush;

    if next == Opaque && previous != Opaque {
        // The opaque frame has been submitted. Wait for queued DirectX work
        // before removing the backdrop; an input-event delay cannot establish
        // this ordering. This is a one-off barrier, not a per-frame operation.
        unsafe { DwmFlush() }
            .map_err(|error| format!("Could not synchronize the opaque frame: {error}"))?;
    }
    transition_background(
        previous,
        next,
        system_backdrops,
        |mode| {
            let appearance = match mode {
                Opaque => WindowBackgroundAppearance::Opaque,
                Blurred => WindowBackgroundAppearance::Blurred,
                Mica => WindowBackgroundAppearance::MicaBackdrop,
            };
            window.set_background_appearance(appearance);
        },
        |mode| WindowOwner::from_window(window).and_then(|owner| set_system_backdrop(owner, mode)),
    )?;
    // The existing frame is opaque (or this is startup). Install the
    // material before drawing translucent pixels. Flush queued work once;
    // DwmFlush is not an acknowledgement of material appearance.
    if previous == Opaque
        && next != Opaque
        && let Err(error) = unsafe { DwmFlush() }
    {
        eprintln!("Could not synchronize the new window backdrop: {error}");
    }
    Ok(())
}

/// Windows 11 build 22621+ exposes Desktop Acrylic and Mica through the
/// same supported attribute. Keep legacy acrylic confined to older builds.
#[cfg(windows)]
pub(crate) fn set_system_backdrop(
    owner: WindowOwner,
    mode: crate::settings::BackgroundMode,
) -> Result<(), String> {
    use crate::settings::BackgroundMode;
    use windows::Win32::{
        Foundation::HWND,
        Graphics::Dwm::{
            DWMSBT_MAINWINDOW, DWMSBT_NONE, DWMSBT_TRANSIENTWINDOW, DWMWA_SYSTEMBACKDROP_TYPE,
            DwmSetWindowAttribute,
        },
    };
    let backdrop = match mode {
        BackgroundMode::Opaque => DWMSBT_NONE,
        BackgroundMode::Blurred => DWMSBT_TRANSIENTWINDOW,
        BackgroundMode::Mica => DWMSBT_MAINWINDOW,
    };
    unsafe {
        DwmSetWindowAttribute(
            HWND(owner.native_handle() as _),
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&raw const backdrop).cast(),
            std::mem::size_of_val(&backdrop) as u32,
        )
    }
    .map_err(|error| error.to_string())
}

/// Release builds have no console, so also show recoverable startup errors natively.
#[cfg(windows)]
pub(crate) fn report_startup_error(message: &str) {
    use std::ptr;
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};

    eprintln!("{message}");
    let message: Vec<u16> = message.encode_utf16().chain([0]).collect();
    let title: Vec<u16> = "Apollo".encode_utf16().chain([0]).collect();
    // Both NUL-terminated strings remain valid for the synchronous native dialog.
    unsafe {
        MessageBoxW(
            ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR,
        );
    }
}

/// Capture the actual client origin rather than minimized/maximized placement.
#[cfg(windows)]
pub(crate) fn normal_window_bounds(
    window: &impl HasWindowHandle,
) -> Option<(u64, i32, i32, i32, i32)> {
    use windows::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONULL, MonitorFromWindow},
        UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsZoomed},
    };
    let hwnd = HWND(WindowOwner::from_window(window).ok()?.native_handle() as _);
    // The HWND is owned by the live GPUI window on this thread.
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return None;
        }
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL);
        if monitor.is_invalid() {
            return None;
        }
        let mut origin = POINT::default();
        let mut rect = RECT::default();
        GetClientRect(hwnd, &mut rect).ok()?;
        ClientToScreen(hwnd, &mut origin).as_bool().then_some((
            monitor.0 as u64,
            origin.x,
            origin.y,
            rect.right - rect.left,
            rect.bottom - rect.top,
        ))
    }
}

/// Correct GPUI's initial placement against the current physical monitor work area.
/// SetWindowPlacement uses workspace coordinates on Windows; SetWindowPos uses screen coordinates.
#[cfg(windows)]
pub(crate) fn fit_startup_window(
    owner: WindowOwner,
    display: u64,
    work_width: f32,
    placement: crate::settings::window::Placement,
) -> Result<(), String> {
    use windows::Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            ClientToScreen, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
            MonitorFromWindow,
        },
        UI::WindowsAndMessaging::{
            GetClientRect, GetWindowRect, IsIconic, IsZoomed, SWP_NOACTIVATE, SWP_NOZORDER,
            SetWindowPos,
        },
    };
    let hwnd = HWND(owner.native_handle() as _);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut rect = RECT::default();
    let mut client = POINT::default();
    let mut client_rect = RECT::default();
    // These calls only read the selected live display/window and adjust this window's frame.
    unsafe {
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            return Ok(());
        }
        // The display can disappear between enumeration and opening the window.
        let selected_display = GetMonitorInfoW(HMONITOR(display as _), &mut info).as_bool();
        if !selected_display
            && !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info)
                .as_bool()
        {
            return Err(format!(
                "Could not locate the startup display: {}",
                io::Error::last_os_error()
            ));
        }
        if !ClientToScreen(hwnd, &mut client).as_bool() {
            return Err(format!(
                "Could not locate the startup window: {}",
                io::Error::last_os_error()
            ));
        }
        GetWindowRect(hwnd, &mut rect).map_err(|e| e.to_string())?;
        GetClientRect(hwnd, &mut client_rect).map_err(|e| e.to_string())?;
        let work = info.rcWork;
        let work_px_width = work.right - work.left;
        let work_px_height = work.bottom - work.top;
        if work_px_width <= 0 || work_px_height <= 0 || work_width <= 0. {
            return Err("The startup display has no usable work area.".to_owned());
        }
        let scale = work_px_width as f32 / work_width;
        let (x, y, width, height) = if selected_display {
            let frame_width = rect.right - rect.left - (client_rect.right - client_rect.left);
            let frame_height = rect.bottom - rect.top - (client_rect.bottom - client_rect.top);
            (
                work.left + (placement.x * scale).round() as i32 - (client.x - rect.left),
                work.top + (placement.y * scale).round() as i32 - (client.y - rect.top),
                (placement.width * scale).round() as i32 + frame_width,
                (placement.height * scale).round() as i32 + frame_height,
            )
        } else {
            (
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            )
        };
        let width = width.clamp(1, work_px_width);
        let height = height.clamp(1, work_px_height);
        let x = x.clamp(work.left, work.right - width);
        let y = y.clamp(work.top, work.bottom - height);
        if (x, y, width, height)
            != (
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
            )
        {
            SetWindowPos(
                hwnd,
                None,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | SWP_NOZORDER,
            )
            .map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(windows)]
pub(crate) fn set_always_on_top(owner: WindowOwner, enabled: bool) -> Result<(), String> {
    use windows::Win32::{
        Foundation::HWND,
        UI::WindowsAndMessaging::{
            HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetWindowPos,
        },
    };
    let hwnd = HWND(owner.native_handle() as _);
    let position = if enabled {
        HWND_TOPMOST
    } else {
        HWND_NOTOPMOST
    };
    // Change only the native z-order; do not move, resize or steal focus.
    unsafe {
        SetWindowPos(
            hwnd,
            Some(position),
            0,
            0,
            0,
            0,
            SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
        )
    }
    .map_err(|error| format!("Could not change Always on top: {error}"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn backdrop_switch_uses_one_system_request_without_touching_renderer() {
        use crate::settings::BackgroundMode::{Blurred, Mica, Opaque};
        use std::cell::RefCell;

        for (previous, next, expected) in [
            (
                Opaque,
                Blurred,
                vec![("renderer", Mica), ("system", Blurred)],
            ),
            (Opaque, Mica, vec![("renderer", Mica), ("system", Mica)]),
            (Blurred, Mica, vec![("system", Mica)]),
            (Mica, Blurred, vec![("system", Blurred)]),
            (Mica, Opaque, vec![("system", Opaque), ("renderer", Opaque)]),
            (
                Blurred,
                Opaque,
                vec![("system", Opaque), ("renderer", Opaque)],
            ),
            (Opaque, Opaque, vec![]),
            (Blurred, Blurred, vec![]),
            (Mica, Mica, vec![]),
        ] {
            let calls = RefCell::new(Vec::new());
            super::transition_background(
                previous,
                next,
                true,
                |mode| calls.borrow_mut().push(("renderer", mode)),
                |mode| {
                    calls.borrow_mut().push(("system", mode));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(calls.into_inner(), expected, "{previous:?} -> {next:?}");
        }
    }

    #[test]
    fn opaque_windows_only_release_backdrops_after_the_replacement_frame() {
        use super::BackdropLifecycle;
        use crate::settings::BackgroundMode::{Blurred, Mica, Opaque};
        use std::cell::RefCell;

        for material in [Blurred, Mica] {
            let mut lifecycle = BackdropLifecycle::default();
            let calls = RefCell::new(Vec::new());
            let apply = |previous, next| {
                calls.borrow_mut().push((previous, next));
                Ok(())
            };

            lifecycle.reconcile(Opaque, apply).unwrap();
            assert!(!lifecycle.schedule_release_after_opaque_frame());
            assert!(
                calls.borrow().is_empty(),
                "opaque startup must not install a material"
            );

            lifecycle.reconcile(material, apply).unwrap();
            assert_eq!(*calls.borrow(), [(Opaque, material)]);
            lifecycle.reconcile(Opaque, apply).unwrap();
            // Even a callback before the opaque frame is rendered must not
            // retire the material or expose the previous translucent frame.
            lifecycle.release_after_frame(Opaque, apply).unwrap();
            assert_eq!(*calls.borrow(), [(Opaque, material)]);
            assert!(lifecycle.schedule_release_after_opaque_frame());
            assert!(!lifecycle.schedule_release_after_opaque_frame());
            lifecycle.release_after_frame(Opaque, apply).unwrap();
            assert_eq!(*calls.borrow(), [(Opaque, material), (material, Opaque)]);
            lifecycle.reconcile(Opaque, apply).unwrap();
            assert!(!lifecycle.schedule_release_after_opaque_frame());

            // Re-enabling after release requires a real material request.
            lifecycle.reconcile(material, apply).unwrap();
            assert_eq!(calls.borrow().last(), Some(&(Opaque, material)));
        }
    }

    #[test]
    fn reenable_supersedes_pending_backdrop_release() {
        use super::BackdropLifecycle;
        use crate::settings::BackgroundMode::{Blurred, Mica, Opaque};
        use std::cell::RefCell;

        let mut lifecycle = BackdropLifecycle::default();
        let calls = RefCell::new(Vec::new());
        let apply = |previous, next| {
            calls.borrow_mut().push((previous, next));
            Ok(())
        };
        lifecycle.reconcile(Blurred, apply).unwrap();
        lifecycle.reconcile(Opaque, apply).unwrap();
        assert!(lifecycle.schedule_release_after_opaque_frame());
        lifecycle.reconcile(Mica, apply).unwrap();
        lifecycle.release_after_frame(Mica, apply).unwrap();
        assert_eq!(*calls.borrow(), [(Opaque, Blurred), (Blurred, Mica)]);

        // An earlier callback cannot retire the newer material before its
        // own opaque replacement frame has been rendered.
        lifecycle.reconcile(Opaque, apply).unwrap();
        lifecycle.release_after_frame(Opaque, apply).unwrap();
        assert_eq!(*calls.borrow(), [(Opaque, Blurred), (Blurred, Mica)]);
        assert!(lifecycle.schedule_release_after_opaque_frame());
        lifecycle.release_after_frame(Opaque, apply).unwrap();
        assert_eq!(calls.borrow().last(), Some(&(Mica, Opaque)));
    }

    #[test]
    fn failed_release_preserves_applied_material_for_explicit_retry() {
        use super::BackdropLifecycle;
        use crate::settings::BackgroundMode::{Blurred, Opaque};

        let mut lifecycle = BackdropLifecycle::default();
        lifecycle.reconcile(Blurred, |_, _| Ok(())).unwrap();
        lifecycle.reconcile(Opaque, |_, _| unreachable!()).unwrap();
        assert!(lifecycle.schedule_release_after_opaque_frame());
        assert!(
            lifecycle
                .release_after_frame(Opaque, |_, _| Err("unavailable".into()))
                .is_err()
        );
        assert!(
            !lifecycle.schedule_release_after_opaque_frame(),
            "no continuous native retries"
        );
        lifecycle.reconcile(Opaque, |_, _| unreachable!()).unwrap();
        assert!(lifecycle.schedule_release_after_opaque_frame());
        lifecycle
            .release_after_frame(Opaque, |previous, next| {
                assert_eq!((previous, next), (Blurred, Opaque));
                Ok(())
            })
            .unwrap();
        assert!(!lifecycle.schedule_release_after_opaque_frame());
    }

    #[test]
    fn legacy_blur_does_not_request_unsupported_system_backdrops() {
        use crate::settings::BackgroundMode::{Blurred, Opaque};
        let mut modes = Vec::new();
        for (previous, next) in [(Opaque, Blurred), (Blurred, Opaque)] {
            super::transition_background(
                previous,
                next,
                false,
                |mode| modes.push(mode),
                |_| panic!("Legacy Windows must not request a system backdrop"),
            )
            .unwrap();
        }
        assert_eq!(modes, [Blurred, Opaque]);
    }

    #[test]
    fn failed_system_switch_never_clears_the_existing_material() {
        use crate::settings::BackgroundMode::{Blurred, Mica, Opaque};
        let mut requests = Vec::new();
        let result = super::transition_background(
            Blurred,
            Mica,
            true,
            |_| panic!("A material switch must not reset the renderer"),
            |mode| {
                requests.push(mode);
                Err("unavailable".to_owned())
            },
        );
        assert!(result.is_err());
        assert_eq!(requests, [Mica]);

        let mut renderer = Vec::new();
        let mut requests = Vec::new();
        let result = super::transition_background(
            Opaque,
            Blurred,
            true,
            |mode| renderer.push(mode),
            |mode| {
                requests.push(mode);
                if mode == Blurred {
                    Err("unavailable".to_owned())
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err());
        assert_eq!(renderer, [Mica, Opaque]);
        assert_eq!(requests, [Blurred, Opaque]);
    }

    #[test]
    fn output_actions_validate_at_activation_and_keep_the_published_file() {
        use super::OutputAction;
        use std::io;

        let root = tempfile::tempdir().unwrap();
        let output = root.path().join("export (1).mkv");
        std::fs::write(&output, b"published").unwrap();
        for action in [OutputAction::Open, OutputAction::Reveal] {
            action
                .run_with(&output, |received, path| {
                    assert_eq!(received, action);
                    assert_eq!(path, output);
                    Ok(())
                })
                .unwrap();
            let failure = action
                .run_with(&output, |_, _| {
                    Err(io::Error::other("shell rejected the action"))
                })
                .unwrap_err();
            assert_eq!(failure.to_string(), "shell rejected the action");
            assert_eq!(std::fs::read(&output).unwrap(), b"published");
            for missing in [root.path().join("missing.mkv"), root.path().to_path_buf()] {
                assert_eq!(
                    action
                        .run_with(&missing, |_, _| panic!("must not launch without a file"))
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::NotFound
                );
            }
        }
    }
}
