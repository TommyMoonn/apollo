# Apollo Testing

> [!IMPORTANT]
> All of the documentation here are written by LLMs.

Use the smallest check that proves the change works. Windows x64 is the supported platform and the target of the CI workflows. A Linux check can catch Rust regressions but does not establish native Windows behavior.

## Local verification

Run commands from the repository root with the pinned Rust toolchain. See [Development](DEVELOPMENT.md) for setup.

| Command | Purpose |
| --- | --- |
| `just fmt-check` | Check formatting without changing files. |
| `just lint` | Run Clippy on all targets and features with warnings denied. |
| `just check` | Check compilation. |
| `just test` | Run all non-ignored Rust tests across all targets. |
| `just build` | Build the application. |
| `just check-release` | Validate version metadata without modifying files. |
| `just verify` | Run formatting, lint, tests, build and metadata validation in order; stop at the first failure. |
| `just test-scripts` | Optional local PowerShell tooling smoke check. |

CI runs Rust formatting, strict Clippy, locked tests, a locked application build and read-only metadata validation on Windows. The aggregate `CI Gate` requires all four validation jobs to succeed; see [Continuous integration](DEVELOPMENT.md#continuous-integration) for the job and branch-protection contract. Windows build and release workflows separately validate the actual artifacts. The optional tooling smoke runner is independent of CI, `just verify` and release packaging. The local gate does not build an installer or run GPU acceptance.

## Test locations

Unit tests live alongside the Rust implementation. Integration tests live under `tests/`.

| Test target | Coverage |
| --- | --- |
| `audio_mix` | Track selection, mixing and command construction. |
| `upscale` | Sizing, quality, backend resolution and format policy, plus opt-in real encodes. |
| `remux` | Stream-copy mapping and compatibility. |
| `audio_extract` | Selected-stream validation and output formats. |
| `frame_capture` | Frame selection and image output requests. |
| `media_probe` | FFprobe fixture parsing and shared media models. |
| `bundled_media_tools` | Media-tool discovery and installed/portable acceptance harness. |

Operation draft tests live under each operation’s `draft.rs`; they cover typed request construction, defaults, hydration, output naming and readiness. Form interaction and feedback tests remain in `src/ui/`. The legacy adapter tests exercise normal, queue and batch submission using independent draft snapshots. Queue state, intake identity, output publication, process lifecycle, UI state and settings also have unit tests. The application core has renderer-independent navigation, media-tool discovery, source-session, queue notification and batch workflow tests. Batch core tests cover partial inspection failure, append identity, edit cancellation, per-item readiness, stale results and atomic admission. Queue application regressions live in `src/ui/legacy/tests/queue.rs`; cross-surface navigation and execution arbitration remain with their integration tests. Source inspection tests use completion notifications and existing FFprobe fixtures; the legacy adapter tests retain source replacement, picker cancellation, drag/drop and draft retention coverage. The legacy adapter tests cover editor return flows, root update behavior and pending encoder capability presentation. Choose the module or integration target that owns the behavior.

Interactive Frame Capture tests cover editor identity, preview and index generations, and retirement. Playback tests cover bounded stream parsing, timestamp pairing, exact forward selection, presentation-mailbox coalescing, bounded decoded history, scrub deadline coalescing and decoder lifecycle. Opt-in real-media tests use disposable generated media and FFmpeg/FFprobe on PATH to verify variable-rate timing, decoder completion without foreground consumption, cached navigation and a cold forward jump without a timing query. Adapter regressions in `src/ui/legacy/tests/frame_capture.rs` cover exact stepping, debounce, cache reuse, temporary navigation and texture reuse. Clipboard tests coordinate decode and publication through explicit notifications, including retirement before publication.

Dialog request and settlement tests in `src/app/dialogs/` cover typed formats, input identity, multi-file order and editor isolation. The dialog backend seam covers single-flight ownership, cancellation, failure and publication before notification. Settings tests use disposable directories to check first launch, independent directory history, Unicode paths, malformed data, fallback and failed atomic publication. Native folder tests reject missing paths before starting the shell. On Windows, verify that the picker is modal to Apollo, repeated activation is blocked, Cancel restores focus and leaves drafts intact, multi-select and save return the intended paths, preferences survive restart, and folder opening reports errors. Use disposable files and do not modify a real user preference file during automated testing.

```powershell
cargo test --locked --test remux
cargo test --locked --lib queue::
cargo test --locked --lib ui::queue::
cargo test --locked --lib app::
cargo test --locked --lib ui::legacy::tests::
```

Add a name filter to narrow a test run further. Use existing fixtures where possible. Test observable outcomes and failure handling, not exact error text, incidental implementation details or duplicated assertions. Prefer explicit completion conditions with bounded waits over fixed sleeps. Use disposable media and temporary directories; never use the user's media library as a test fixture.

For concurrency tests, hold work at a controlled boundary and release it explicitly. Use completion callbacks to verify results are available before notification without requiring a renderer. Check completion, identity and ordering, not the time a worker takes to run. For command construction, assert external command semantics and connected filter stages rather than incidental labels or whole-string snapshots. Remove tests that duplicate coverage without protecting a distinct behavior.

For application and UI tests, drive lifecycle events with explicit timestamps or completion signals. Check interaction, selection, focus, clipping, non-overlap and reachability at narrow and normal widths; avoid exact paint snapshots, copied theme constants and incidental pixel geometry. Retain renderer-specific regressions until their replacement proves the same behavior.

For filesystem and processing changes, verify that cancellation, output collisions, failed processes and stale results preserve existing files and cannot publish an incomplete result. Shared execution and process tests cover child and reader settlement, terminal notifications, bounded diagnostics and cleanup after owner disposal. Output tests cover publication failure and repeat settlement. Queue execution tests compare the staged launch arguments with the domain command builders; queue tests also exercise a destination removed after admission and preserve typed preparation failures. For queue changes, cover job transitions, numbered output publication and atomic batch insertion at their owning layer. Admission tests distinguish stale, missing and unrelated sources, reject unverifiable inspection identities and invalid requests, preserve equivalent paths, and check that rejected submissions consume no IDs or staging files.

## Real media tests

The normal Rust gate covers sizing, encoder resolution, quality bounds, command construction, and format validation without requiring GPU hardware. Opt-in tests exercise real CPU/NVENC encoding and FFprobe verification:

```powershell
cargo test --locked --test upscale real_cpu_upscale -- --ignored --nocapture
cargo test --locked --test upscale real_nvenc_upscale -- --ignored --nocapture
```

These require FFmpeg/FFprobe, FFV1 fixture generation, and the corresponding working encoders. They check controlled 8-bit H.264/H.265 and 10-bit H.265 PQ/HLG output dimensions, bit depth, and color signaling. They do not replace native-window review or quality comparisons.

The discovery subprocess is an ignored harness entry point, not a standalone passing test. The Windows discovery and release acceptance callers select it explicitly and verify that the scenario completes. Launch-failure fixtures remove the resolved tool before attempting to start it; never execute text placeholders with an `.exe` extension, which can trigger modal Windows compatibility dialogs.

For the real Windows tool-discovery test, stage the pinned pair as described in [Development](DEVELOPMENT.md#pinned-media-tools-for-development):

```powershell
$env:APOLLO_TEST_MEDIA_TOOLS_DIR = (Resolve-Path .scratch/dev-media).Path
cargo test --locked --test bundled_media_tools real_pair_ -- --ignored --nocapture
```

Set PATH to the staged media directory in the shell used for the real Upscale tests. The GPU tests require working NVIDIA encoders; compiled encoder inventory alone does not prove a successful encode.

## Native interface checks

Run `just run` on Windows when changing interaction, native dialogs, clipboard behavior or layout. Check affected views at narrow, default and wide window sizes. Confirm applicable loading, empty, failure, cancellation and success states, keyboard access and focus. Rust state tests cannot establish the rendered layout or native interaction.

For the GPUI shell, exercise cold startup (the file picker landing screen must appear without a media-tool discovery spinner), missing/partial bundle errors and Retry. Verify that source intake is available while encoder discovery continues and that a corrupt executable is reported on use rather than during path discovery. Select or drop a single source, retry a failed probe, replace an accepted source and navigate away while probing. Verify the old source remains during replacement, cancelled or stale results cannot reopen a route, picker cancellation restores focus and no busy control activates twice. Open a multi-file selection and confirm the indicator disappears when inspection settles, even when files fail. Queue and Settings remain available during independent background work. The queue slot stays the same height for idle, waiting, unknown progress, measured progress and cancellation; stopped waiting jobs must not spin. Confirm shutdown has one loading region and retains failure acknowledgement.

Compare idle, pending and settled geometry at 1152 × 768, 820 × 540 and 400 × 260 logical px, with long labels and Windows scaling of 100%, 125%, 150% and 200%. Inspect the actual button bounds, wordmark, spinner center, reserved progress slot, fixed header/footer positions and scroll reachability. Click text, icon, quiet, selected, primary and destructive buttons, then move the pointer away; no keyboard focus border should remain. Use Tab and Shift+Tab to verify visible focus, Enter/Space activation and stable control bounds. Text inputs must still show focus during pointer-initiated editing. Check reduced motion by disabling Windows animation effects before launching Apollo. Use keyboard and assistive technology to verify action names, progress descriptions, disabled activation and focus restoration. Controlled owner events and component tests cover state selection and measured-fraction fallback; they do not establish native GPUI layout, animation or UI Automation behavior.

For icon changes, verify embedded SVGs against each pinned source and retain its notices. Run `cargo test --locked --lib ui::icons::tests` on Windows; test live pack selection, keyboard activation, restart, and Reset appearance in the responsive picker. In both themes, verify the button glyphs, dropdown chevrons, centered state icons, spinner, and terminal outcome icons at normal and elevated DPI; disabled icons must retain their palette tint. Check that the spinner still respects reduced motion and that icon-only action names and tooltips remain available.

For shared surface geometry, compare source configuration, Queue, queue editing, Settings and batch setup at the same window size. Check that the shared back icon, identity row, content inset and header rule align wherever the same toolbar structure is present. Switch Queue from empty to waiting, running, settling and terminal-only history; the status and count changes must not move the header or footer. Check that the empty queue icon, title and guidance are centered in the available body, not the entire window, and that loading and unavailable panels remain centered without clipping long guidance. Compare the initial failed-intake Retry/Open files action and a failed replacement, verifying the latter keeps its accepted source and inline error. At minimum height and width, check scroll reachability and whole-group reflow; do not reserve dummy actions or force different content to the same height. Confirm the queue editor's Back icon discards the draft just like Cancel edit, without changing the retained job.

For queue changes, exercise empty and mixed-state queues, each job state and long paths at the affected window sizes. Check the Queue header and counts, section order, stable job identities, output path truncation and full output path access, scroll boundaries and Back/Add files keyboard access. Check that the ghost Back arrow uses the shared tooltip and preserves focus restoration. Verify the scheduler dot and text agree for Idle (including terminal-only history), Stopped with waiting jobs, Running, Checking encoders, Finishing current job, Cancelling and Start unavailable; verify readability in both palettes and at minimum width. Verify Add files uses the native picker, retains a suspended batch, and returns to the real origin on Back. Exercise Start, Stop after current, Cancel job and confirmed Cancel queue; decline with Keep queue or Escape and check focus restoration. During cancellation, verify the active row and shell count remain until settlement and conflicting controls cannot repeat. Check the compact scheduler action slot, status/count alignment, and job actions beside their identity at reference and maximum width and stacked at minimum width. Verify no redundant Processing or Waiting row labels, output filename plus full destination tooltip/accessible description, separators only between jobs and sections, measured media time and percentage above the track, and left-aligned spinners for unknown progress, finalizing and cancellation without layout shifts. Navigate away while the queue advances. Move and remove waiting jobs while stopped, running and stopping after current. Check both reorder boundaries, cancellation settlement, the next launch order and focus retention after moves/removal. Verify the four square waiting-action icons and folder reveal icon use shared tooltips, contextual accessible names and visible keyboard focus; disabled actions cannot activate. Confirm removing a job leaves its source file intact, and the compact action groups reflow without clipping at minimum width. Confirm active and terminal rows cannot be moved or removed and that stale actions cannot mutate another job. Exercise Completed, Failed and Cancelled records with long names. Check that Details stays beside Failed at minimum width, expanding it shows the full reason and bounded raw diagnostics, and Copy details preserves the retained text. The Open button and Show in folder icon must use the actual numbered output; remove a disposable output and confirm the action reports an error without clearing history. Retry failed/cancelled jobs with valid, changed and missing sources and conflicting destinations; repeated activation must not duplicate pending work or start a stopped queue. Clear finished with mixed states and verify that active and waiting jobs and published bytes survive; focus returns to Back.

Verify that Edit settings is disabled with an explanation while running or settling and for each unmigrated form. When the first form is ported, test Queue entry with same-source duplicate jobs and different sources: the retained source and operation are fixed, failed saves preserve the draft and request, successful saves keep the job ID and position, and Save and Cancel return to Queue and preserve its Back origin. Retained queued media opens without FFprobe. Successful single-item enqueue keeps its source workspace with `Added to queue` feedback and an updated pending count.

For U06.1 batch changes, run `cargo test --locked --lib batch`. Exercise native multi-select and drop from intake, source workspace and Queue, then Add files and drop into Batch setup. Check repeated-source notices, mixed pending/ready/failed/skipped rows, alert-circle reason tooltips and Skip/Include; the list appears before inspection completes. Verify that hovering either the status label or reason icon (including the gap between them) shows the current full reason without expanding the row, including after operation changes. Rows without reasons have no icon. Check that clicking the status group does not change the row, Tab skips the group, the accessible row description includes the reason, stable row height on hover, measured columns and toggle widths at reference/minimum sizes, native picker parenting and return focus, and full long Unicode path access. Append, cancel, fail the picker, leave while inspecting and re-enter; confirm retained drafts and queue state survive and each inspection session never exceeds two concurrent probes. Atomic enqueue is exercised through the GPUI batch action and the application owner.

For U06.2, use the same focused batch test filter. In Windows, open Edit shared settings during inspection and after settlement for all five operations. Verify only common controls are visible, including a timestamp-only Frame Capture editor; no source-specific controls or preview requests occur. Exercise incompatible and excluded first sources, invalid timestamps and custom bounds, available/unavailable encoders, mixed durations and dimensions, and multi-track extraction. Apply refreshes per-item readiness and error tooltips without replacing overrides; Cancel, Back and Escape discard the draft. Check that operation-switch confirmation overlays the retained table without moving rows or resetting scroll. Verify that Cancel is initially focused, Tab and Shift+Tab remain inside the modal, Escape and Cancel preserve settings and restore selector focus, and Change operation applies exactly once. Verify that clicks, scrolling and file drops on the backdrop cannot affect the batch, and that the modal stays readable and its actions reachable at minimum window size. Confirm that closing the window while the modal is open follows the normal shutdown contract.

For U06.3, run `cargo test --locked --lib batch` and `cargo test --locked --lib frame_capture`. Open Edit settings for ready and reviewable rows, including skipped files, and check disabled actions and their reasons for pending or incompatible sources. Exercise all five forms and verify that the displayed source and operation match the selected row. Check Audio Mix gains and selection, explicit multi-track extraction, remux compatibility, Upscale dimensions and encoder settings, and Frame Capture playback, exact stepping and timestamp validation. Exercise Browse with success, cancellation and failure; verify stale session completions cannot change another item. Save changes updates only the selected row and preserves inclusion; Cancel, Back and Escape retain the prior configuration. Reopen and verify saved values, change shared defaults, and confirm custom overrides remain unchanged. Use shared settings resets only that item; an ambiguous extraction becomes reviewable again. Confirm Frame Capture support retires on exit and no processing, enqueue or clipboard controls appear. Check scroll and focus restoration with a long batch at normal and minimum window sizes. Native rendering and keyboard behavior require Windows acceptance.

For U06.4, run `cargo test --locked --lib batch` and the focused queue admission tests in `src/queue/execution.rs`. Verify the footer count and blocked reason for empty, checking, failed, incompatible, review-required and ready batches. Exercise all five operations with mixed valid and invalid media, excluded failures, duplicate destinations within the batch, destinations reserved by waiting or active jobs, and a source changed after inspection. Confirm admission failure retains every row and consumes no job IDs; the mapped error must identify the correct included row even when earlier rows are excluded. On success, verify source order, ordinary Waiting jobs, preserved terminal history and return origin. Test enqueue while the queue is Stopped, Running and StoppingAfterCurrent; batch admission must never start or otherwise change the scheduler run state. Activate submission repeatedly and confirm only one batch is retained. On Windows, exercise each operation through the real batch UI, then inspect produced outputs with the existing media acceptance assertions. Verify Back, Queue return, failed submission recovery and queue close behavior. Run `just verify` and the applicable nonpublishing release-media acceptance path.

Use disposable media for the completed A02 acceptance pass. Exercise Process now (Capture frame for Frame Capture), Add to queue, mixed batch submission, navigation, Start, Cancel job, Stop after current, Cancel queue, waiting reorder/removal, edit/retry, output actions, frame preview, clipboard and failure recovery across the five operations. Check that only the queue launches file-producing work and that reopening Apollo does not restore jobs.

Close an empty queue and a queue with terminal-only history without a queue confirmation. With waiting or active work, including stopping or cancellation already in progress, dismiss the exit confirmation and verify that the queue and draft are retained. Confirm exit and verify that waiting jobs do not launch, the active child exits, its owned staging is removed and existing output bytes remain intact before the window disappears. Repeat close requests during settlement; the confirmation must not recur. Verify that a completion racing cancellation retains its published output and that cleanup failure is reported, not silently labelled Cancelled. Close while a native dialog, inspection or Frame Capture support worker is active and verify that no new work is started during shutdown. The automated shutdown tests exercise viewport commands and controlled process settlement; native Windows closure still requires this manual check. Forced OS termination is outside the graceful-close guarantee.

Exercise repeated queued destinations and existing files: verify numbered publication, the actual completed filename and unchanged original bytes. Also check invalid requests, changed or missing sources, and short and long diagnostics. For operation errors keep concise corrective guidance visible without opening Details. Queue failures use the inline Details action to expand the full reason; raw diagnostics use only the required height up to the shared maximum.

For Upscale changes, exercise preset and custom sizing, CPU and both NVENC codecs where available, Auto fallback, explicit unavailable NVENC and supported or unsupported pixel formats. Check output dimensions and color metadata with FFprobe. Inspect representative output for visual regressions; metadata alone does not establish visual fidelity or full HDR preservation.

## Windows artifact acceptance

Use a clean Windows x64 user or VM, PowerShell 7, the pinned Rust toolchain, and an authenticated GitHub CLI with read access to Apollo's public releases. Run from the checkout matching the staged artifacts. Neither the original application build nor the cached FFmpeg archive is needed.

```powershell
just smoke-installer --local --expected-version 0.7.0
```

For a downloaded CI artifact, use its recorded version and SHA with `just smoke-installer --artifacts-dir <path> --expected-sha <sha> --expected-version X.Y.Z`. The command independently verifies the artifact set before installation and builds the existing discovery harness once. Use `--discovery-harness <path>` to reuse a harness already built from the matching checkout. Pass `--upgrade-only` to require a strictly older published release.

The smoke run refuses existing Apollo registration, shortcuts, the default installation directory or a running Apollo process. It uses a unique `.scratch/release-smoke-*` directory, verifies installed file digests against the portable payload, and runs the same CPU and unavailable-NVIDIA cases against each distribution. It checks installed version, registration, shortcut targets, uninstall ownership and preservation of unrelated files. PATH is cleared only for child processes.

After clean installation acceptance, the script downloads the official prior published installer and its checksum from GitHub. It installs that version in another isolated directory, creates unrelated files, runs the candidate without an installation-directory override, and checks the resulting version, location, payload, registration, previously enabled desktop shortcut and retained file contents before uninstalling. For a manual build of the currently published version, the test is a same-version reinstall. If no checksum-verified predecessor is available, upgrade acceptance fails with an explicit blocked reason; it does not substitute an unrelated installer. Scratch files are removed after the run; if ownership of unexpected registration cannot be established, cleanup refuses to delete it and retains the scratch directory for investigation.

For media-only acceptance without an installation or release artifact, stage the pinned pair and run:

```powershell
just test-media
just test-media --media-dir 'C:/Media Tools' --require-nvenc
```

The default pair location is `.scratch/dev-media`. The command copies the selected pair into disposable scratch space and uses the same production media acceptance harness. It does not modify the original media-tool directory, download a predecessor or touch installer registration. Generated fixtures are removed after the check. Both commands are outside `just verify`.

For both portable and installed payloads, the harness uses Apollo's production discovery, probe, queue execution for all five file-producing operations, mixed-batch admission and output publication with a one-second 320x180/two-audio-track source:

| Acceptance | Required result |
| --- | --- |
| Probe | One H.264 video and two AAC tracks |
| Audio Mix | One AAC track, unchanged video codec/dimensions; gain and normalized variants |
| CPU Upscale | H.264 and H.265, 640x360, 8-bit, both audio tracks retained |
| Remux | MKV with the source stream-kind/codec inventory |
| Audio Extract | Original MKA, AAC and FLAC, exactly one audio stream |
| Frame Capture | PNG and JPEG at 500 ms, source dimensions, no audio |
| Mixed batch | Atomic admission and sequential completion of Remux, Audio Extract and Frame Capture |
| Real NVENC failure | Fresh child with `CUDA_VISIBLE_DEVICES=-1`; compiled encoders fail real probes, both Auto encodes resolve to CPU and complete; explicit NVENC refuses with the retained reason |

This failure fixture uses the unmodified pinned binary. It proves no-device initialization failure handling, not behavior on a particular obsolete driver. Native-window interaction, image quality and full-length source coverage remain separate manual checks. Do not describe this command-level evidence as a rendered UI review.

### NVIDIA baseline

The [build acceptance record](../distribution/media-tools-acceptance.md) identifies the tested baseline: driver 566.14 on an RTX 3060 Laptop GPU, with `ffnvcodec n12.2.72.0-1-g9934f17` defining NVENC API 12.2. This is not the oldest supported driver measurement and does not certify other GPUs. Encoder inventory and `ffmpeg -version` alone cannot establish this baseline.

On that baseline, rerun the same artifact check with mandatory GPU success, substituting the actual version and artifact identity:

```powershell
nvidia-smi --query-gpu=name,driver_version --format=csv,noheader
just smoke-installer --local --expected-version 0.7.0 --require-nvenc
```

This adds both successful real NVENC probes, explicit H.264/H.265 Upscale at CQ 16, and Auto choosing NVENC for each codec. Every output is probed for codec/dimensions, and process failure is fatal. Confirm there is no required-NVENC-API-newer-than-driver failure. If a deliberately incompatible-driver machine is available, also record its explicit NVENC diagnostic and Auto CPU result; do not alter a user's driver merely to obtain that evidence.

Complete applicable manual GPU acceptance before approving the release preparation PR, and record any unavailable hardware or unresolved limitations for owner review. Neither hosted CI nor automatic publication verifies successful NVENC on real hardware. A pre-merge build provides acceptance evidence for its own bytes only; repeat the hardware check on rebuilt artifacts when verifying the published distribution.

For pin changes, repeat the relevant checks in [the media-tool acceptance record](../distribution/media-tools-acceptance.md) and review redistribution obligations for the exact binaries. Retain the required license and notice material. Artifact tests do not establish corresponding-source compliance by themselves.

## Optional tooling smoke check

`just test-scripts` runs `tests/scripts/run.ps1` in disposable repositories. It checks PowerShell syntax, snapshot export, review, change transfer and rollback, unsafe archive rejection and cleanup protection. Keep this runner small and local-only; it must not gate application CI or packaging.

## Reporting results

Record the commands, platform, actual results and any skipped or unavailable cases. For artifact acceptance, record the date, revision and local changes, Windows build, artifact and executable hashes, and media-tool manifest hash; include GPU and driver information for NVIDIA checks. Do not report an ignored test, simulated process or an earlier artifact's results as current runtime acceptance.

### GPUI Remux (U03.1)

Run `cargo test --locked --lib remux` and `cargo test --locked --test remux` for draft, admission, dialog and stream-copy coverage. On Windows, verify normal and queue-edit forms at reference and minimum widths, container changes, Unicode text entry and selection, native Browse acceptance/cancellation, invalid stems, compatibility feedback, both submission modes and Save/Cancel without losing the original source draft. Verify that mouse-initiated Browse leaves no focus border after accepting or cancelling, keyboard-initiated Browse restores its focus, and IME entry works on the native window. Switch between MP4 and MKV with the same filename and confirm that the filename and Browse positions stay fixed. Verify the dropdown uses flat rows, a neutral selection fill, a left-aligned trigger label and a right-aligned, vertically centered chevron. Switch between short and long labels in the Encoder and Output format dropdowns and confirm both alignments and the trigger width stay fixed. Check selection by mouse and keyboard, visible keyboard focus, Escape and outside-click dismissal, Tab traversal, popup placement when resized, and the destination tooltip. Check the ghost source back arrow, Change file, Queue and Settings gear in the source header, including their tooltips, accessible names, keyboard activation and visible focus. Verify source paths are absent from routine headers and Queue source labels, the action groups wrap without clipping at minimum width, and the bottom bar contains only submission actions.


### GPUI Audio Mix tracks (U03.2)

Run `cargo test --locked --lib audio_mix` for track presentation, gain parsing, request construction and source session mutation coverage. On Windows open sources with zero, one and many audio streams, duplicate or missing titles and varying layouts. Switch between Audio Mix, Remux and Audio Extract and verify that the first heading and content start at the same height. Compare the Mix and Extract track rows in both themes: equal padding, aligned titles and metadata, a single full-row highlight, and square or circular indicators with a filled center when selected. Check independent selection and gain interactions, Select all, Clear, Reset gains, keyboard traversal, arrow stepping, invalid text, clamping, focus loss, scrolling and long labels at minimum and default widths. Switch operations and return, then replace and close the source. Verify the original draft survives navigation and a new source starts with default gains and selection. Verify normal and waiting-job edit modes preserve separate drafts.

### GPUI Audio Mix completion (U03.3)

Run `cargo test --locked --lib audio_mix`, `cargo test --locked --lib remux`, `cargo test --locked --test audio_mix --test remux` and the F03 real-media acceptance path. On Windows, verify normalization toggling, target defaults, bounds, arrow steps, reset and hidden-target traversal; switch containers and edit generated/custom filenames; exercise Browse, invalid output, rejected admission, Process now, Add to queue, and waiting-job Save/Cancel. Verify that output and busy controls behave like Remux and that the action bar stays visible while the mixer body scrolls. Check minimum, default and maximized layouts at applicable DPI scales. Verify Reset targets aligns with Reset gains. Check the normalization switch in both themes: thumb position and contrast distinguish On and Off, pointer activation leaves no focus border, and Tab plus Enter/Space exposes focus and toggles the state. Check the switch name and state with Windows accessibility tools, and ensure disabled switches cannot activate. Hover the switch, header icons, Browse and truncated labels: tooltips appear below their triggers, center where space permits, flip above near the bottom edge, stay within the window and dismiss on pointer exit or click. Check resize and scroll while a tooltip is visible. With normalization On and Off, check that dividers separate Audio tracks, Loudness normalization and Output, not headings from their content. The track footer belongs to the track section; the action bar retains its divider.

### GPUI Audio Extract (U04.1)

Run `cargo test --locked --lib audio_extract` and `cargo test --locked --test audio_extract`. Run the F03 real-media acceptance path for Original, AAC and FLAC. On Windows, verify zero, one and multiple audio tracks, duplicate titles, keyboard selection, long lists and minimum window size. Verify format labels and fixed extensions, generated and customized filenames, Browse cancellation, Unicode destinations, invalid filenames, Process now and Add to queue. Edit a stopped waiting job, change track and format, save or cancel, and check that rejected saves preserve the job and draft.

### GPUI Upscale resolution (U04.2)

Run `cargo test --locked --lib upscale` and `cargo test --locked --test upscale` for sizing, draft retention and source-session coverage. On Windows check landscape, portrait, ultrawide and odd-sized sources; compare target boundary with actual output. Enter empty, nonnumeric, zero, odd and too-small custom values, switch presets and operations, and return to Custom. Verify invalid values remain visible with a reason and no stale actual dimensions. Replace the source and verify fresh defaults. Check keyboard navigation and stacked fields at minimum width and scaled DPI.

### GPUI Upscale encoding (U04.3)

Run `cargo test --locked --lib upscale`, `cargo test --locked --lib app::discovery`, and `cargo test --locked --test upscale`. Controlled discovery tests cover pending CPU edits, codec-specific Auto resolution, stale completions and quality edits, and unavailable explicit NVENC without GPU hardware. Verify CRF/CQ bounds and independent values across codec/backend changes. On Windows check the shared spinner, explicit CPU during discovery, unavailable NVENC diagnostics, 10-bit H.264 rejection, keyboard selection and dismissal of both dropdowns, invalid integer input, codec-specific recommendations, and stable control widths at narrow widths. Verify that recommendations are absent while discovery is pending or the automatic backend cannot preserve the source format.

### GPUI Upscale output and queue editing (U04.4)

Run `cargo test --locked --lib upscale` and `cargo test --locked --test upscale`. Exercise a generated name, custom Unicode stem, invalid name and Browse cancellation; submit deferred and immediate jobs, then edit a stopped waiting job and check save, conflict and cancel. Verify the retained request, job ID, order and current capability policy. Run `just verify` and the F03 nonpublishing media acceptance route, including CPU upscale and extraction; NVENC requires compatible hardware. Check native dialog, keyboard focus and normal/minimum-width layout on Windows.

### U05.1 GPUI position acceptance (Windows)

Open Frame Capture with landscape, portrait, audio-only and unknown-duration sources. Verify the preview reservation, no-video state and shared source navigation at default and minimum window sizes. Enter valid, incomplete, malformed, negative and end-boundary timestamps; invalid text remains visible and does not schedule extraction. With a usable duration, drag and release the scrubber, click near both endpoints, and use arrow keys, Page Up/Down and Home/End; the draft and field stay synchronized, release settles promptly, and the last valid millisecond is strictly before the source duration. Enter or blur commits the existing text without rounding an exact indexed position into a manual one. Switch tools or navigate to Queue and back repeatedly, replace the source, and confirm stale actions and results cannot mutate the new session. Verify the timestamp and duration stay together, the scrubber is below the preview, and the transport/step groups align at wide widths and stack without clipping at narrow widths. Exercise single and double chevrons on CFR and VFR sources, including the first and last frames. Verify the timestamp and source dimensions in the preview corners remain legible for portrait and small sources. Check that cached steps preserve exact positions, rapid steps remain available while pending, initial preview loading shows one spinner, retained previews remain unobstructed, unchanged timestamp blur does not cancel a step, and manual seeking or navigation retires obsolete work. Check disabled actions, failure recovery, keyboard activation and tooltips. Image presentation is covered by the next acceptance section; file capture and queue editing are covered by U05.4.


### U05.2 GPUI preview acceptance (Windows)

Use representative landscape and portrait media, including distinct red/blue regions and alpha where supported. Verify correct orientation, color channels, aspect containment and stable bounds from first loading to ready. Seek rapidly with text and scrubber, and pause/release; the latest accepted image replaces the prior image while old completions are ignored. During a later seek, invalid text or recoverable failure, the previous image remains with its own timestamp overlay and any terminal failure feedback. The shared upper-center spinner appears only when no preview is retained or clipboard work is pending; no additional index or clipboard spinner appears. Seek again to recover, including back to a cached position. Compare default and minimum window sizes and reduced motion. Switch operations, open Queue, replace the source, and close during extraction/decode; no retired preview may appear in another editor. Confirm unrelated repaints do not recreate the RenderImage or trigger another extraction, and that retired atlas entries are released. Renderer-independent tests cover RGBA/BGRA conversion, request attribution and cache reuse. The Windows-only handle regression covers recent-image reuse, bounded eviction and editor retirement without opening a window; actual image painting requires native verification. The retained egui texture adapter serves regression coverage.


### U05.3 GPUI indexed navigation acceptance (Windows)

Run `cargo test --locked --lib frame_capture` and `cargo test --locked --test frame_capture`. On CFR and representative VFR media, choose each of 1, 2, 5 and 10 frames, then custom 3 and 100, and use both directions with mouse and keyboard. Verify the double chevrons move ten times the selected count, including a 1,000-frame jump when sufficient indexed coverage is available. Try empty, fractional, negative and out-of-range custom input; stepping is disabled and the position stays unchanged. Play and Pause use the source presentation timestamps; exercise both on high-frame-rate and variable-rate sources. After pausing, step in both directions and scrub within recently decoded coverage; check that cached images settle without restarting decoding. Drag continuously and verify the preview updates during the drag rather than only after release. Check continuous stepping during an outstanding seek and alternating directions; confirm each accepted step settles in order. Compare resolved positions to indexed timestamps, including sub-millisecond neighbors; verify the generated name and preview follow the accepted position. Exercise the outer tenfold steps without changing the selected increment. Check dynamic tooltip counts and disabled boundary actions. The controls retain their geometry as the shared preview status overlay appears or disappears. Verify a cancelled, out-of-range or coverage-limited jump leaves the original selection intact. Seek outside cached coverage, retry after an index failure, manually seek during a pending step, and switch operations or sources before settlement. The last accepted image and editable timestamp remain usable, and stale completions cannot move the selection. File capture is covered by U05.4 and clipboard capture by U05.5. The retained egui precision renderer supports regression coverage.


### U05.4 GPUI file capture and queue editing acceptance (Windows)

Run `cargo test --locked --lib frame_capture`, `cargo test --locked --test frame_capture` and the queue regression tests. Capture distinguishable frames as PNG and JPEG, including an indexed VFR position, and inspect the actual output pixels, dimensions and codec. Check that the generated stem follows position changes while a custom stem survives seeking, stepping and format changes. Browse from an invalid filename, cancel, and verify the remembered directory and fixed format extension. Try invalid timestamps, pending steps, a stale retained image and a recoverable preview/index failure; only an invalid selection, output or launch guard should prevent otherwise valid capture. Verify Capture frame opens Queue and starts exactly once; Add to queue does not start a stopped queue. Edit a waiting frame job, preserve its exact position and ID, change format and output, reject a reserved destination or changed source, and confirm Cancel edit leaves the original request and order untouched. Leave the editor during pending preview/index work and reopen it to check session isolation. Verify native dialogs, keyboard focus, responsive layout, cancellation and staged-output cleanup. Clipboard capture is covered by U05.5.


### U05.5 GPUI clipboard capture acceptance (Windows)

Run `cargo test --locked --lib frame_capture`, `cargo test --locked --test frame_capture`, `cargo test --locked --lib queue`, and `just verify`. Run the F03 nonpublishing release build and media acceptance route. Copy a distinguishable indexed frame from disposable media, paste into an image editor and verify the full source resolution, exact frame content, orientation and colors. Change output format, destination and filename (including an invalid filename); Copy frame must remain independent of the file draft and produce neither an output file nor a queue record. Verify the leading Copy icon, stable button slot and single shared preview spinner; success appears only after native publication. Check actionable failure feedback and retry. With a waiting-only queue, copy remains available; while copying or retiring a copy, starting file processing is blocked. With an active queue, copying is disabled. Rapidly seek, step, switch operations, open Queue, enter/leave a queue editor, change sources and close during extraction or decode; stale work must not publish or update another editor, and a native write already claimed may finish. Verify no clipboard action is present in queue editing, plus keyboard activation, focus, narrow windows and DPI scaling. Native clipboard verification requires Windows and a disposable clipboard environment.


## U08.8 interface preferences

Run the focused `settings::tests`, `app::navigation::tests`, `app::source::tests`, `queue_round_trip_preserves_batch_inspection_and_return_origin`, and `ui::icons::tests` library filters. On Windows, verify both startup views on restart and Queue's Back destination; test each fixed operation and Last used with single-source and batch intake, including a source published while Settings or Queue is open. Verify changing the default leaves an existing source workspace, batch settings, and queued job unchanged. With operation icons enabled, inspect all five labels at normal and narrow widths and verify keyboard focus and active styling. Verify Reduced and Off affect only optional help, including upscale hints and reset-to-shared help, while validation errors, full paths, warning indicators and icon-only labels remain discoverable. Hide source metadata and check normal, queue-edit and batch-item headers; filenames, required media properties in operation forms and all errors remain visible. Confirm reset and restart preserve appearance, history and remembered directories. Scrollbar settings are not exposed because there is no shared visible scrollbar owner.

## U07.1 appearance settings

Use isolated temporary settings paths. Verify missing theme defaults to Dark, Dark/Light/System round-trip, unknown and non-string theme values fall back without losing valid remembered directories, and reset preserves both directory histories. Exercise failed settings writes and confirm the prior valid file remains intact. Verify the shared palette resolver for explicit Dark/Light and both System appearances. On Windows, switch System appearance while selected, verify explicit choices ignore subsequent OS changes, restart to confirm persistence, and navigate to Settings from landing, queue and batch without changing the underlying work or draft.

## Surface treatment (U08.7)

Run `cargo test --locked --lib surface_treatment` and the existing `settings::tests` and `ui::design::tests` filters. On Windows, compare the three cards at 100% window opacity, then set the slider to 80% and 60% over contrasting desktop backgrounds. Switch Solid, Tinted and Glass using mouse and keyboard; confirm only ordinary fills change, the slider value and native blur stay unchanged, and text, selected/hover/pressed/disabled controls, primary actions, menus, tooltips and media previews stay readable. Verify both Apollo palettes and at least one custom theme per polarity, including System appearance changes. Inspect Settings, operation forms, Queue and batch controls at normal and narrow widths. Restart, return to 100%, and relaunch with `GPUI_DISABLE_DIRECT_COMPOSITION=1`; the chosen treatment must remain saved, the window must be opaque, and the hint must explain inactivity. Re-enable composition and lower opacity to recover the selection. Reset appearance must restore Tinted and 100% opacity without deleting themes or directory history. Native appearance and acrylic blur require Windows acceptance.

## Native window opacity and blur (U07.8)

Run `cargo test --locked --lib settings::tests` for defaults, persistence, reset and background mode selection. On Windows, drag the opacity slider to 80% in both themes over a patterned desktop. Blur must activate automatically below 100% and clear at 100%, including with an older saved `window_blur: false` preference. Check mouse release outside the track, arrow keys, Page Up/Down, Home/End and the stable percentage readout. Verify that the backdrop changes immediately without compromising foreground rendering. Check focus, resizing, dropdowns, native dialogs, active jobs, restart and Reset appearance. With `GPUI_DISABLE_DIRECT_COMPOSITION=1` at launch, the slider must be disabled and the backing opaque; relaunch without it to recover the saved opacity. Pinned GPUI does not report whether its acrylic request succeeded, so the native visual checks remain necessary.
