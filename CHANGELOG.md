# Changelog

## [Unreleased]

## [0.9.0] - 2026-12-17

### Added

- Single-file imports open the source workspace immediately. You can edit output settings, Upscale options and Frame Capture timestamps and step counts while Apollo inspects the file. Track selection and preview still require media details.
- Retry a failed inspection from the workspace or Queue without adding the file again.
- In Frame Capture, Copy frame changes to Retry copy after a clipboard failure.
- Queue explains why Start is unavailable and identifies the jobs that need attention.

### Changed

- Apollo reuses valid inspection results, cancels obsolete checks and starts the next file as soon as an inspection slot opens.
- Queue checks files and output folders, prepares jobs and finalizes outputs in the background. Retry, Open output and Show in folder also check files in the background.
- Large queues update changed rows and skip drawing offscreen controls while preserving keyboard navigation.
- Apollo discovers media tools and saves settings in the background. The theme reload button shows progress while themes load.
- Frame Capture releases cached neighboring frames when switching sources and uses faster PNG compression for clipboard copies.

### Fixed

- Processing percentages use complete FFmpeg progress reports. Audio Extract uses the selected track’s duration when it differs from the file’s duration.
- Audio output controls stay in place as tracks load, and Upscale settings remain editable when the selected format blocks export.
- Frame Capture waits for playback to stop before admitting a job to the queue.

## [0.8.1] - 2026-12-11

Apollo 0.8.1 refines Queue reordering, startup and Home interactions.

### Added

- Drag-and-drop reordering for pending and waiting jobs using a dedicated row handle. The existing move controls remain available.

### Changed

- Open files from the central Home surface, including the drop instruction and surrounding space. The Queue footer and its surrounding gutter remain separate from the file picker.
- Home uses a subtle entrance fade on startup and when returning from another page, respecting animation speed and reduced motion preferences.
- Tooltips appear after a short hover delay and switch immediately between nearby controls while a tooltip is active or has just closed.
- Removed Edit all from Queue. Edit each pending or waiting job independently in its source workspace.
- Repository tooling uses simpler shared CLI helpers and release metadata handling. `just review` was removed in favor of Git commands; `just test-scripts` and required CI now run both tooling test suites. Coverage remains available on demand rather than running automatically.

### Fixed

- The native window is initialized before activation to avoid showing an empty window frame on startup.
- Queue drag previews and placeholders preserve the original row typography and measured height. Row dividers use tighter, symmetric spacing.

## [0.8.0] - 2026-12-11

Apollo 0.8.0 rebuilds the Windows interface with GPUI, unifies single-file and batch processing in Queue, and introduces customizable appearance and operation defaults.

### Added

- Frame Capture playback with play/pause, custom frame steps from 1 to 100, and tenfold step controls. Pausing retains the selected frame for capture or clipboard copying.
- Appearance settings for light, dark and system modes, built-in theme families, custom JSON theme import and export, typeface, font size, UI zoom, density, corner radius and five icon packs.
- Motion preferences for animation speed and reduced motion, plus native Blur and Mica translucency with live preview and independent contrast adjustment. Windows High Contrast is respected without discarding saved preferences.
- Interface settings for startup page, default operation, window geometry and optional content-width constraint; editable keyboard shortcuts and persistent defaults for all five operations and output destinations.
- Queue actions to duplicate jobs, remove pending or waiting jobs, retry failed or cancelled jobs, open completed outputs and reveal them in File Explorer.

### Changed

- Replaced the egui/eframe interface with GPUI, including the title bar, shared controls, operation forms, Queue, Settings and native dialogs. All five media operations remain available.
- Every imported file enters Queue immediately. Single-file intake opens the source workspace; multi-file intake opens Queue. Start validates and admits the unfinished set together, without a separate Add to queue or Batch setup step.
- Edit individual waiting jobs in the normal source workspace, or use Edit all for compatible operations. Shared edits preserve per-file overrides by default; replacement requires confirmation.
- Queue history remains available across navigation during the current session. Waiting work can be reordered or removed without interrupting the active job; Clear finished removes terminal records only.
- Output publication selects numbered filenames when ordinary destinations already exist, without overwriting source media or previous outputs. Retries retain exact destination requirements and reject collisions.
- Frame Capture uses a persistent preview decoder with bounded frame read-ahead and cached timing data. Playback uses sequential decoding and retains recent frames for subsequent navigation.
- Base media-tool discovery no longer waits for optional NVIDIA capability checks; CPU processing remains available while those checks run.

### Fixed

- Retired source and editor sessions reject obsolete inspection, frame navigation, preview and clipboard results.
- Queue cancellation, stop-after-current and removal preserve active-job ownership until execution and output cleanup settle. Changed source files and conflicting destinations are revalidated before launch.
- Removed redundant initial source inspection status text while retaining the centered loading indicator.

## [0.7.0] - 2026-09-16

Apollo 0.7.0 turns Frame Capture into a precise still-frame selection workflow with live previews, scrubber navigation, actual-frame stepping, and full-resolution clipboard copying.

### Added

- A live still-frame preview that follows valid Frame Capture positions while keeping the last valid frame visible during updates.
- A horizontal position scrubber with an editable `HH:MM:SS.mmm` current position and direct source-duration context.
- Actual-frame previous and next controls with 1, 2, 5, and 10-frame step sizes, including precise navigation for variable-frame-rate sources.
- A secondary `Copy frame` action that places the selected full-resolution frame on the Windows clipboard without creating an output file.

### Changed

- Preview, Capture frame, and Copy frame now use the same authoritative selected frame, including positions reached through exact frame stepping.
- Queue Frame Capture edits and per-file Batch overrides now provide the same live preview, scrubber, and frame controls as the normal source workspace.
- Preview updates are debounced during rapid position changes, cancel obsolete work, and reuse a bounded set of recent frames.

### Fixed

- Preview status updates retain stable layout space instead of shifting the preview while text appears and disappears.
- Older preview or frame-navigation results can no longer replace a newer source or position after rapid edits.
- Frames that exceed the safe clipboard allocation limit now show an actionable Copy error instead of leaving Copy frame silently disabled.

## [0.6.0] - 2026-09-14

Apollo 0.6.0 adds a sequential in-application queue and a hybrid multi-file Batch workflow while preserving Apollo's source-first editing model and safe output publication.

### Added

- A sequential media queue that runs one FFmpeg operation at a time, retains progress and terminal results, and advances after success, failure, or `Cancel current`.
- Waiting-job reordering and fixed-source editing from both Queue-row `Edit` and the loaded-source queued-item selector. Each queued job remains independently addressable by its queue identity, including multiple operations or outputs for one source.
- Explicit `Stop after current` and `Cancel queue` controls alongside `Cancel current`, with Waiting work preserved or cancelled according to the selected intent.
- Hybrid multi-file Batch setup with shared operation defaults, bounded concurrent inspection, per-file readiness, Include/Exclude, individual Review or Override, source appending, and atomic enqueue.

### Changed

- Successful `Add to queue` keeps the current source and operation open, updates the pending Queue count, and shows inline confirmation.
- Completed and Cancelled jobs remain visible for immediate review, then are removed when leaving Queue or starting Add files. Failed jobs are retained until explicitly cleared.
- Queue and Batch layouts now use aligned wide columns and predictable narrow stacking, with compact headers, legible reorder controls, bounded diagnostics, and active progress tied to the running job.

### Fixed

- Queue enqueue failures remain local to the operation that requested them and distinguish a destination reserved by another queued job from an output file that already exists.
- Batch append-picker failures remain visible within Batch setup, and inspection failures no longer expose actions that cannot succeed.
- The populated Running Queue footer retains left-owned Back navigation alongside its right-owned process controls.

## [0.5.0] - 2026-09-11

Apollo 0.5.0 includes the media tools needed to use the Windows installer and portable package without a separate FFmpeg installation.

### Added

- FFmpeg and FFprobe 7.0.2 in both Windows packages, including CPU H.264/H.265 encoders and the distribution's license material.

### Changed

- Apollo uses the complete FFmpeg/FFprobe pair beside the application before searching PATH. PATH fallback remains available when neither bundled tool is present.
- An incomplete or invalid bundled pair produces a recovery message instead of mixing bundled tools with another installation.

NVIDIA encoding still requires a compatible GPU and driver. The bundled build uses NVENC API 12.2 and was tested on an RTX 3060 Laptop GPU with Windows driver 566.14; this is not a minimum-driver claim. Auto uses CPU when the real NVIDIA encoding check fails.

## [0.4.0] - 2026-09-09

### Added

- Custom Upscale width and height boundaries alongside 1440p, 4K, and 8K presets, with a calculated output preview that preserves the source aspect ratio.
- Auto, CPU, and NVIDIA NVENC encoder selection for H.264 and H.265. Auto uses NVENC when its runtime check succeeds, otherwise CPU; explicit unavailable NVENC shows the failure reason instead of silently switching encoders.
- Numeric Upscale quality controls, with separate values retained for each codec and encoder backend.

### Changed

- Upscale explicitly preserves supported pixel formats and available color signaling, including supported 10-bit H.265 paths. Unsupported format combinations are rejected rather than silently reduced to 8-bit. Full HDR metadata preservation is not guaranteed.

## [0.3.2] - 2026-09-01

Apollo 0.3.2 makes file selection and normal window interaction more responsive, and adds visual confirmation for completed frame captures.

### Changed

- Native Open and Browse dialogs now reuse one persistent service, reopen without whole-window dimming, and remember source and output directories separately.
- Idle intake and loaded-source workspaces no longer run periodic Apollo repaint loops or repeat media and filesystem work solely because the window repainted.
- Running operations now keep progress readable while bounding rapid visual updates, with cancellation and terminal results still appearing immediately.
- Successful Frame Capture results now show an aspect-ratio-preserving preview while keeping the published full-resolution image unchanged. Preview failures do not invalidate a successful capture.

## [0.3.1] - 2026-09-01

Apollo 0.3.1 reorganizes the existing media tools into a persistent source workspace with direct operation switching and consistent controls.

### Changed

- A loaded source now stays visible and active while switching between Audio Mix, Upscale, Remux, Audio Extract, and Frame Capture.
- `Change file` replaces the current source only after the new file is selected and inspected, while `Close source` explicitly returns to the empty intake screen.
- Every operation now shares the same source header, operation switcher, scrollable configuration area, and bottom-anchored primary action.
- Output controls now use a consistent selector, editable filename, extension, and Browse layout across all five operations.
- Operation changes, conditional controls, and button hover states now use short restrained fades without moving or resizing controls.

### Fixed

- Cancelling or failing a source replacement keeps the current workspace intact and now leaves replacement errors visible until the source lifecycle changes.
- The selected operation remains visually distinct while workspace controls are temporarily disabled.
- Button hover shading now fades smoothly both when the pointer enters and when it leaves.

## [0.3.0] - 2026-08-31

Apollo 0.3.0 adds Remux, Audio Extract, and Frame Capture as focused media utilities alongside Audio Mix and Video Upscale.

### Added

- Remux can copy every compatible source stream into MKV or MP4 without re-encoding, while preserving source metadata and chapters.
- Audio Extract can save one selected audio track as an original MKA copy, 256 kbps AAC, or lossless FLAC.
- Frame Capture can save one timestamped still image as lossless PNG or high-quality JPEG.

### Changed

- Remux now identifies the first incompatible stream before processing and recommends another supported container only when the complete source is compatible with it.
- Audio Extract preserves known track titles and languages, and generated names identify the selected stream when a source has multiple audio tracks.
- Frame Capture generated names include the selected timestamp, known source duration is shown beside the timestamp field, and captures at or beyond the source end are rejected.

### Fixed

- Frame Capture now treats an empty FFmpeg result as a failure instead of publishing a misleading successful output.

## [0.2.0] - 2026-08-30

Apollo 0.2.0 adds user-controlled Audio Mix processing with per-track gain, optional loudness normalization, stable mix levels, and deterministic mixed-audio output.

### Added

- Every selected Audio Mix track now has an independent gain control from -60.0 dB to +12.0 dB, with stored values preserved when tracks are deselected or reselected.
- Optional output loudness normalization now exposes configurable integrated loudness, maximum true peak, and loudness range targets.
- Audio Mix now includes dedicated controls for resetting track gains and normalization targets without changing the selected tracks or output settings.

### Changed

- Audio Mix no longer reduces every selected track based on the number of inputs; configured gains remain stable and non-normalized mixes receive final peak protection.
- Mixed audio now uses an explicit mono or stereo layout independent of selected-track order, with unsupported wider layouts reported before processing.
- Mixed tracks are encoded consistently as AAC at 320 kbps and 48 kHz and receive the title `Mixed Audio` in MP4 and MKV outputs.
- The Audio Mix ready surface now groups track selection, gain, loudness normalization, and output controls into clearer aligned sections.

## [0.1.2] - 2026-08-29

Apollo 0.1.2 is a corrective Windows release that improves interface responsiveness, removes terminal-backed file selection, and makes installed Apollo builds easier to discover and manage.

### Changed

- Media-tool discovery and media inspection now initialize in the background and wake the interface when results are ready instead of blocking normal window interaction.
- Destination filesystem checks now run at execution preflight rather than during ready-surface rendering, while existing output-safety rules remain authoritative.
- The Windows installer now uses a conventional Welcome, License, install-location, component, install, and Finish flow with an optional desktop shortcut and direct post-install launch.
- Installed builds now register Apollo through the current-user Start Menu, App Paths, and Installed Apps entries while preserving the established per-user upgrade and uninstall identity.
- Windows release executables now expose Cargo-derived file and product version metadata alongside the Apollo application icon.

### Fixed

- Open and Browse now use Apollo-owned native Windows file dialogs without PowerShell or WinForms startup, and stale dialog results cannot change a replacement or running tool session.
- FFmpeg and FFprobe background processes no longer open visible console windows during discovery, inspection, Audio Mix, or Video Upscale work.
- Ready and intake surfaces avoid repeated presentation and layout work when their underlying media or error state has not changed.

## [0.1.1] - 2026-08-29

Apollo 0.1.1 is a corrective Windows release that improves standalone startup, external media-tool detection, and application branding.

### Changed

- Apollo now uses its own application icon in native windows, the portable executable, the installer and uninstaller, Start Menu shortcuts, and Installed Apps.

### Fixed

- Installed and portable builds now carry the required IBM Plex Sans and Fira Code fonts inside `Apollo.exe`, so startup no longer depends on font files from the source repository.
- Existing system FFmpeg and FFprobe installations are now discovered using native Windows executable-search behavior, with resolution, launch, timeout, and validation failures reported distinctly.

## [0.1.0] - 2026-08-28

Apollo 0.1.0 is the first public Windows release, bringing focused Audio Mix and Video Upscale workflows in a compact native interface.

### Added

- Audio Mix for selecting embedded audio tracks, mixing the selection into one AAC stream, preserving the source video without re-encoding, and writing MP4 or MKV output.
- Video Upscale with 1440p, 4K, and 8K targets, aspect-ratio-preserving Lanczos scaling, H.264 or H.265 output, and compatible audio preservation without unnecessary re-encoding.
- Editable output filenames and native destination browsing for both workflows, with required output extensions kept consistent with the selected format.
- Native progress, cancellation, completion, and failure states for both media operations.
- A per-user Windows installer that creates a Start Menu shortcut and Installed Apps entry without requiring elevation.
- A portable Windows ZIP for users who prefer to run Apollo without installing it.

### Changed

- The interface adapts ready surfaces, option lists, output rows, and actions across narrow, normal, wide, tall, and fullscreen layouts.
- Media inspection runs without blocking the interface and shows an `Inspecting media…` state while the selected tool can still be changed.
- Drag and drop accepts one source at a time and reports multi-file drops instead of silently processing only the first file.
- Apollo is distributed under the GNU General Public License v3.0 only, with third-party notices included in release packages.

### Fixed

- Outputs are staged safely and published only after successful FFmpeg completion; failed or cancelled operations do not leave a misleading completed file.
- Output validation catches same-source destinations, unavailable output folders, existing output files, unusable filenames, and Audio Mix format-extension mismatches before processing starts.
- Windows output paths keep their normal user-selected representation through staging and completion instead of leaking canonical verbatim path forms.
- Missing optional FFprobe metadata falls back to usable media and track labels instead of preventing intake or selection.
- Upscale sizing preserves the source aspect ratio within the selected target boundary without default cropping, stretching, or black padding.

[Unreleased]: https://github.com/TommyMoonn/apollo/compare/v0.9.0...HEAD
[0.9.0]: https://github.com/TommyMoonn/apollo/compare/v0.8.1...v0.9.0
[0.8.1]: https://github.com/TommyMoonn/apollo/compare/v0.8.0...v0.8.1
[0.8.0]: https://github.com/TommyMoonn/apollo/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/TommyMoonn/apollo/compare/v0.6.0...v0.7.0
[0.6.0]: https://github.com/TommyMoonn/apollo/compare/v0.5.0...v0.6.0
[0.5.0]: https://github.com/TommyMoonn/apollo/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/TommyMoonn/apollo/compare/v0.3.2...v0.4.0
[0.3.2]: https://github.com/TommyMoonn/apollo/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/TommyMoonn/apollo/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/TommyMoonn/apollo/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/TommyMoonn/apollo/compare/v0.1.2...v0.2.0
[0.1.2]: https://github.com/TommyMoonn/apollo/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/TommyMoonn/apollo/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/TommyMoonn/apollo/releases/tag/v0.1.0
