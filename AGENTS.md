# Apollo

Apollo is a local-first desktop media utility for Windows x64, built with Rust and GPUI. It runs FFmpeg and FFprobe as external processes for audio mixing, video upscaling, remuxing, audio extraction and frame capture. Every import creates a pending queue entry: one file opens its source workspace, while multiple files open Queue. Start processing or Start queue atomically admits the entire unfinished set and starts the scheduler. Queue exposes Edit all for compatible operation groups through the shared defaults editor.

## Engineering philosophy

Build the simplest solution that fully solves the problem. Challenge assumptions and remove unnecessary complexity.

Follow YAGNI (You Aren't Gonna Need It). Before adding code, ask whether the behavior is needed and whether an existing pattern, standard library, platform capability or installed dependency can handle it. Avoid new dependencies for trivial helpers and abstractions for hypothetical needs.

Prefer deletion and reuse over unnecessary wrappers, single-use traits, configuration for values that never vary and speculative scaffolding. Favor designs that make invalid states unrepresentable and eliminate failure modes. Keep changes focused without overlooking callers or edge cases.

Never sacrifice correctness, input validation, data integrity, error handling, security, accessibility or requested behavior for simplicity.

## Protect user data

Treat source media and existing destination files as user-owned content. Preserve source files and existing destinations. Repeated output names are allowed; publish under the next available numbered filename without overwriting.

Use `MediaOutput` to validate destinations, manage temporary output and publish files without overwriting existing content. Publish results only after the process succeeds. If a job fails or is cancelled, remove only its own temporary output and keep existing files intact.

Treat media paths, FFprobe metadata and process output as untrusted input. Validate them in the relevant media or operation module, even when the UI has already checked them. Preserve settings compatibility in `crates/core/src/settings.rs` and handle changes to persisted formats explicitly.

Media processing stays on the user's machine. Do not add accounts, uploads or network-dependent processing unless the task asks for them.

Apollo targets Windows x64. Check the native implementation and CI before extending platform support or making cross-platform claims.

## Before changing code

Read the relevant implementation, tests and documentation before editing. Trace affected callers, state transitions and execution contracts. Fix bugs at their source rather than patching individual callers.

Use the Rust toolchain selected by `rust-toolchain.toml` and run Cargo with `--locked` for routine builds and checks. Update `Cargo.lock` through Cargo when dependencies change. Repository tooling uses PowerShell 7 and Just. See [the development guide](docs/DEVELOPMENT.md) for setup and commands.

## Where code lives

The virtual root Cargo workspace owns release metadata, profiles, the lockfile and the target directory. The native application member is `crates/apollo`; `crates/core` (library `app_core`) owns application workflows, the scheduler and typed preferences; `crates/media` is the renderer-neutral engine; `crates/ui` owns shared appearance, assets and GPUI controls; `crates/views` owns feature presentation and native adapters. Root `assets/` and `tests/fixtures/` remain shared. The executable depends on `views` and `ui` for composition; `views` depends on `ui`, `app_core` and `media`. UI uses only core appearance preferences and constants; core depends on `media`. Neither core nor media depends on the renderer.

- `crates/apollo/src/main.rs` composes GPUI, embedded assets and startup/exit handling; `crates/views/src/root.rs` constructs the native window and root entity. `crates/core/src/app/` owns renderer-independent application state and route transitions.
- `crates/views/src/root/lifecycle.rs` owns the foreground wake task and graceful close, `root/intake.rs` owns native dialog coordination and drop context, and `root/navigation.rs` owns shell routing and shortcut dispatch. `surface.rs` identifies visible pages independently of return origins. The root retains one `Application` and composes the views.
- `crates/views/src/root/operation_form.rs` owns the shared source-workspace form, session-scoped filename and format controls, Browse focus and Start dispatch. It uses the same typed drafts and admission gate as Queue; bulk defaults reuse format selection without owning a second set of draft values.
- `crates/views/src/root/bulk_edit.rs` owns the live Queue Edit all form, shared timestamp control, confirmation and return-focus handling. It reuses the shared format and operation controls and delegates defaults and override application to core; it never admits jobs.
- `crates/views/src/audio_mix.rs`, `audio_extract.rs` and `remux.rs` own their format mapping and output-readiness presentation. The native `audio_mix/form.rs` owns mixer gain and normalization controls, subscriptions, shared track defaults and session retirement; `audio_extract/form.rs` owns single-track selection and shared track defaults. These are private adapters of the single root entity, not additional workflow or draft owners.
- `crates/views/src/upscale.rs` owns sizing and encoding presentation and output-readiness mapping. The private `upscale/form.rs` owns the session-scoped dimension, codec, encoder and quality controls, their subscriptions, composition readiness and retirement. Core and media retain typed drafts, sizing and encoder policy; shared form and bulk editing reuse the same native controls.
- `crates/views/src/root/settings_view.rs` owns Settings page composition, window-lifetime controls and subscriptions, and geometry save coordination. `root/appearance.rs` owns effective appearance and native material/OS observation; `settings_file.rs` retains only path, save status and retry bookkeeping. Core remains the sole typed preference owner.
- `crates/views/src/` contains operation screens, queue and bulk-edit views, shell layout, operation-specific numeric specifications and icon mapping. `crates/ui/src/` owns shared controls, design tokens, themes, typography, motion and embedded assets.
- `crates/media/src/media/` handles media intake, probing, tool discovery, stream models, child processes, output publication and progress parsing.
- `crates/core/src/queue/` handles queued requests, execution order and job state.
- `crates/media/src/audio_mix/`, `crates/media/src/upscale/`, `crates/media/src/remux/`, `crates/media/src/audio_extract/` and `crates/media/src/frame_capture/` contain editable drafts, operation requests, validation, command construction and execution. Frame Capture also handles frame indexing, previews and bounded clipboard extraction/PNG decoding. `crates/core/src/platform/clipboard.rs` owns background native clipboard publication, DIBV5 conversion and the retirement claim. `crates/core/src/app/frame_capture.rs` owns interactive editor state and worker settlement. The private `crates/views/src/frame_capture/form.rs` owns the native session-scoped timestamp, step and scrubber controls, preview composition, copy action and deadline/wake coordination. `frame_capture.rs` owns format selection and output feedback; `frame_position.rs` owns the scrubber and `frame_preview.rs` owns preview render resources. The root retains one application and delegates interactive settlement to the feature. Keep exact position, session identity and request generation separate from renderer resources.
- `crates/core/src/settings.rs` owns remembered-directory preferences and atomic JSON persistence. `crates/views/src/platform/file_dialog.rs` handles parent-owned native file dialogs on GPUI’s foreground executor; `crates/core/src/app/dialogs.rs` builds and settles typed requests. `crates/core/src/settings/window.rs` owns canonical window dimensions and placement. `crates/views/src/platform/native.rs` owns window handles and native shell launch/validation; the core queue selects the recorded output through `QueueEffect::Output` and receives the launch result through `Application::settle_output_action`. `crates/core/src/progress_wake.rs` coalesces renderer-neutral progress notifications. `crates/core/src/app/background.rs` settles worker results from a bounded GPUI wake channel.
- `crates/media/tests/` contains probe and operation integration tests; `crates/core/tests/` retains the distribution acceptance harness, which exercises the scheduler. Root `tests/fixtures/` holds shared FFprobe fixtures and `tests/scripts/` holds PowerShell tooling checks. Rust unit tests live alongside the implementation.
- `scripts/` contains repository and release tooling. `distribution/` contains media-tool version pins and acceptance records. `installer/` contains Windows installer sources. `docs/` contains engineering guides.

## Keep ownership clear

`Application` owns the route, media-tool discovery, source intake, queue and interactive frame work. The GPUI root owns one core. Keep route transitions and typed return origins in `crates/core/src/app/navigation.rs`; keep renderer-dependent presentation and worker state in the adapter. Each operation owns its typed draft and request construction in `draft.rs`. Normal forms and independent editors reuse these drafts; the adapter retains presentation, lifecycle feedback and action routing. Keep execution validation in the operation validators and preparation functions.

`QueueEntries` in `crates/core/src/app/queue/entries.rs` owns GPUI imports before scheduler admission: stable entry identity, retained source identity, inspection settlement, operation defaults, per-operation override flags and all five typed drafts. The selected pending entry backs the normal source workspace; operation switches preserve the other drafts, and navigation keeps the selected entry and return origin. `MediaIntake` remains responsible for source identity, retained probe results and pending requests. Do not add a second source-draft or inspection owner. `crates/core/src/app/batch.rs` owns the shared defaults editor used by Queue bulk edits; Queue bulk transactions capture stable entry IDs, withdraw admitted waiting jobs before editing and apply defaults atomically without including later imports. `BatchInspectionOwner` manages probing and limits each active inspection session to two concurrent probes. Preserve request identity checks so results from an earlier request cannot replace the current entry or batch state.

`crates/core/src/app/queue.rs` owns queue actions, pending-entry admission, scheduler association and active-job notifications. `crates/views/src/queue.rs` owns the GPUI queue presentation and derives admitted rows from the scheduler and unadmitted rows from `QueueEntries`; the private `crates/views/src/root/queue_view.rs` module owns queue rendering, action dispatch, confirmation targets and row focus handles, while the GPUI root composes the shared shell and native intake. Keep scheduler and history state out of the view. Read queue state through `Application::queue()` and dispatch mutations through scoped application actions; source workspace identity comes from `source_workspace_entry_id()`. Use explicit editor/draft access and the session-checked `shared_defaults_editor_mut` for bulk configuration. `crates/core/src/app/editor.rs` holds the shared fixed-source typed editor. Keep native actions and editor presentation in the adapter. `MediaQueue` owns immutable queued requests, `JobId` values, source revalidation and sequential execution. The source workspace and Queue use one Start command when the scheduler is idle. Validate every pending entry and retained waiting request before admission; an unready entry blocks the entire start set. Unadmitted entries remain editable while other scheduler jobs run, and they require a later explicit Start. Failed admission must not consume IDs or partially admit entries. An admitted entry's execution request is immutable; its editor is read-only apart from supported source-preview interactions. Waiting scheduler jobs can be reordered or removed subject to the queue run state. Edit an admitted waiting job by withdrawing only that request into its existing pending entry before opening the normal source workspace. Reconstruct a draft from the retained request only when no entry exists (such as a retry). Queue bulk editing groups compatible waiting entries by operation and captures the eligible target set when opened; newly imported and incompatible entries are excluded. Preserve per-operation overrides by default and require confirmation before replacing them. Apply validates the full target set before changing any entry. Require the identity retained by inspection for single and batch admission. Validate source equivalence, typed requests and output preflight before retaining jobs. Keep batch insertion atomic. Preserve the difference between cancelling the current job, stopping after it and cancelling the queue. The native shared defaults editor reuses the operation controls and source-independent typed drafts. Native individual edits always use the queue-backed source workspace.

`MediaQueue` is the sole file-operation scheduler; its `MediaExecution` owns the active file operation and settles staged output once. Operation preparation functions produce validated requests and structured commands. Queue launch resolves Upscale encoder policy against current discovered capabilities; pending optional discovery must not authorize NVENC or cause premature CPU fallback. `MediaProcess` owns the child, stream readers and bounded diagnostics; terminal notifications follow reader settlement. On disposal, file execution stops and joins its child worker before cleaning staged output. Normal window close is intercepted in the adapter logic pass; the application enters a closing state only after any required user confirmation. Confirm unfinished work including unadmitted and inspecting entries. Stop queue advancement and block admission, cancel pending entries and request inspection cancellation, then retain the active execution and inspection owner until settlement. Await existing native dialog and active support-work settlement without blocking the UI thread, discard retired read-only results, and report active-job cleanup failures before requesting actual close. Keep interactive worker retirement nonblocking; Drop is defensive, not normal shutdown. Frame preview and clipboard extraction have their own media owners in `crates/media/src/frame_capture/`; the core `FrameCaptureWork` coordinates extraction and the `crates/core/src/platform/clipboard.rs` publication worker through terminal settlement. Extend these execution paths instead of creating competing workers or output publishers.

`MediaToolsDiscovery` in `crates/core/src/app/discovery.rs` owns availability, the active discovery attempt and capability settlement. `crates/media/src/media/tools.rs` resolves FFmpeg and FFprobe without launching version checks and caches encoder capabilities by executable identity. Runtime launch and processing failures belong to the media operation owners. Preserve the adjacent-pair-first discovery policy and explicit NVENC failure behavior described in the [architecture guide](docs/ARCHITECTURE.md).

Give each piece of state one owner. Keep temporary presentation state in its UI or editor, shared application state in the application and processing policy in the relevant operation or media module.

## Write clear Rust and PowerShell

Return `Result` for fallible Rust operations and preserve useful error context. Use enums when states have different valid shapes. Avoid `unwrap()` and `expect()` in fallible production paths. Keep necessary `unsafe` code and lint suppressions narrow, and explain the invariant or constraint that justifies them.

Pass FFmpeg and FFprobe arguments separately to the process. Map streams using probed indexes and preserve the operation's stream-copy and encoding policy. Use the process exit status to determine success; progress reports alone cannot establish success.

Reuse `scripts/Cli.Common.ps1` for argument parsing and CLI output, and `scripts/Repository.Common.ps1` for shared Git and filesystem operations. Resolve paths explicitly and use literal file operations for user-provided paths. Follow the CLI conventions in [the script guide](scripts/README.md).

Prefer early returns and readable control flow. Write comments for invariants and external constraints that the code cannot express. Do not repeat what the code or its names already say.

## Build a consistent, accessible interface

Follow [the UI design guide](docs/DESIGN.md). New GPUI views use `crates/ui/src/design.rs`, `crates/ui/src/components.rs` and the shared page layout in `crates/views/src/shell.rs`.

Handle applicable loading, empty, error, success and cancellation states. Keep dimensions stable when feedback changes. Preserve keyboard access, visible focus, readable labels and appropriate hit areas. Follow the shared motion policy and keep animations restrained.

Check affected source, queue and batch views at supported window sizes when changing shared layout or interaction behavior.

## Keep the app responsive

Keep media discovery, probing, preview decoding and processing off the UI thread. Reuse existing background workers, bound concurrent work and preserve cancellation and stale-result checks when sources, requests or active jobs change.

Do not probe media, access output files or launch processes just because a view repaints. Reuse retained inspection and capability results while they remain valid. Pass completion callbacks to workers and settle their results in the owning application state. Use `MediaProcessWake` and `MediaProgressWakeOwner` for process notifications so progress and terminal results arrive promptly without continuous polling. The GPUI foreground task owns settlement; rendering reads accepted state.

Guard actions that mutate files or start background work against repeated activation. Cancellation must stop only the process owned by the operation and leave its state consistent.

## Test behavior that can break

For bug fixes, reproduce failures in a focused test when practical. Reuse existing cases and fixtures before adding tests. Test at the lowest layer that proves the behavior. Avoid duplicate assertions, tests of implementation details and exact error wording unless the wording is part of the contract. Use explicit events or conditions with bounded waits instead of fixed sleeps. For timed behavior, supply controlled timestamps rather than checking elapsed wall-clock time. Remove brittle or redundant cases during each test review; replace useful coverage before retiring it. UI tests should protect interaction, readable and reachable controls, non-overlap and stable layout, not exact paint shapes, incidental pixel values or copied design constants.

Use temporary directories, disposable media and controlled process fixtures for tests. Cover output collisions, failed or cancelled processing, cleanup, stale results and queue state transitions where relevant.

Prefer focused Cargo tests, such as `cargo test --locked -p media --test remux` or `cargo test --locked --lib <filter>`. Run `just fmt-check`, `just lint` and `just check` as appropriate to the change. Run `just verify` before release preparation or when a full verification pass is requested. The `CI Gate` check requires formatting, strict Clippy, Rust tests, an application build and release metadata validation on Windows for every PR and main push.

`just test-scripts` is an optional local smoke check for repository tooling. Keep it small and independent of application verification, CI and release packaging. Release metadata validation, artifact integrity checks and installed/portable acceptance remain part of the release process.

Follow [the testing guide](docs/TESTING.md) for tests with real FFmpeg, NVENC and native Windows behavior. A Linux build, mocked process or encoder inventory cannot establish Windows, GPU or rendered-interface behavior. Report any checks you could not run.

## Keep documentation useful

Keep setup, architecture and testing guidance in their dedicated guides:

- [Development guide](docs/DEVELOPMENT.md) for setup and local commands.
- [Architecture](docs/ARCHITECTURE.md) for module ownership, media policy and native resources.
- [Testing](docs/TESTING.md) for verification and Windows artifact acceptance.
- [Repository scripts](scripts/README.md) for export, review, transfer, recovery and cleanup.
- [Media-tool acceptance](distribution/media-tools-acceptance.md) for the pinned distribution and compatibility evidence.

Update user documentation when a supported workflow changes. Document architectural decisions and constraints that are hard to recover from the source. Do not document every method or component. Keep technical version history in `CHANGELOG.md` and the canonical GitHub release body in `release-notes/vX.Y.Z.md`. Follow [the releasing guide](docs/RELEASING.md) for version changes and candidate validation. A version increase merged to main can publish automatically after CI; prepare and review release metadata before merging.

## Planning and work artifacts

Keep plans, research, reviews, handoffs and evidence in local, untracked `.plans/`. Use `.project/` for local project reference material and `.scratch/` for disposable experiments. `.agent-work/` holds owner-managed offline tooling and local files. Leave skills and offline preparation tooling unchanged unless the task explicitly asks to update them.

Use `just zip repo` for committed source and `just zip workspace` for current files with eligible local context. Review local records before sharing workspace exports. Use `just package` for changed-file handoffs. Keep local plans, project records, owner-managed skills, offline files and generated output out of those packages. None of these local directories are build prerequisites.

## Git and handoff

- Review the working tree before editing. Preserve unrelated changes and never discard user work without permission.
- Follow the requested Git workflow. Commit, push or create a PR only when directly requested or authorized by an explicitly invoked workflow.
- Use concise Conventional Commit subjects for commits and PR titles. Scopes are optional, e.g., `fix(queue): preserve waiting job order`. PR descriptions should explain the problem, solution and validation.
- Before handoff, review the final diff, run relevant checks and report results and anything unverified. Include only the requested changed files, identify deletions and keep local planning records separate.
