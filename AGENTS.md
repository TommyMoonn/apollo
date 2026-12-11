# Apollo

Apollo is a local-first Windows x64 desktop media utility built with Rust and GPUI. It uses external FFmpeg and FFprobe processes for Audio Mix, Audio Extract, Remux, Upscale and Frame Capture. All imports enter the queue; single files open their source workspace, while multiple files open Queue. Both surfaces share the same admission and execution workflow.

## Repository map

| Path | Responsibility |
| --- | --- |
| `crates/apollo/` | Native entry point and application composition. |
| `crates/core/` (`app_core`) | Application state, navigation, queue, worker coordination and preferences. |
| `crates/media/` | Typed operation drafts and requests, probing, validation, process execution and output publication. |
| `crates/ui/` | Shared GPUI controls, appearance, typography, themes, motion and assets. |
| `crates/views/` | Feature presentation, shell and native platform adapters. |
| `assets/`, `tests/` | Shared assets, fixtures and tooling tests. |
| `scripts/`, `distribution/`, `installer/` | Repository tooling, media-tool pins and Windows packaging. |

## Engineering rules

- Read the affected implementation, callers, tests and relevant guides before editing. Fix root causes and preserve unrelated behavior and user changes.
- Follow YAGNI. Prefer existing components, standard library facilities and deletion over speculative abstractions, dependencies or duplicated logic.
- Keep core and media independent of GPUI. Keep one application state owner, one queue scheduler and one source of truth for each draft and preference. Views collect input and present state; domain owners validate and execute it.
- Preserve atomic queue admission, immutable admitted requests, independent per-file drafts and session identity. Reuse the existing queue, worker and cancellation paths instead of adding parallel workflows.
- Keep I/O and media processing off the UI thread. Bound background work, reject stale results and preserve orderly shutdown. Rendering must not trigger probing or processing.
- Use typed states and `Result` with useful error context. Avoid unchecked panics, broad lint suppressions and unnecessary `unsafe`. Explain non-obvious invariants rather than restating code.
- Reuse shared PowerShell helpers and pass process arguments separately; never build shell commands from untrusted input.

## User data and UI

- Never overwrite source media or existing destinations. Use `MediaOutput` for temporary staging and non-overwriting publication, including numbered output names. Clean up only operation-owned temporary files on failure or cancellation.
- Validate untrusted paths and media metadata in the owning domain, even after UI validation. Preserve persisted settings compatibility and atomic saves.
- Keep processing local; do not introduce accounts, uploads or network-dependent processing without explicit requirements.
- Reuse the shared design tokens, controls and shell. Preserve existing styling, motion, keyboard access, focus and stable layout. Provide clear feedback and confirm destructive actions.

## Verification

Use `rust-toolchain.toml` and `cargo --locked` for dependency-resolving commands. Local tooling uses PowerShell 7 and Just.

- Prefer focused behavioral tests and existing fixtures. Reproduce bugs when practical; test at the lowest layer that establishes the contract. Avoid implementation-detail assertions, redundant coverage, fixed sleeps and wall-clock timing checks.
- Run `just fmt-check`, `just lint`, `just check` and relevant `cargo test --locked -p <crate>` checks as appropriate. Use `just verify` for full verification and release preparation.
- Verify affected native interactions and layout on Windows. Linux builds, mocks and encoder discovery do not prove native GPUI, real-media or NVENC behavior. Report what was actually tested and any blockers.

## Reference guides

Read the relevant sections, not every guide for every task. Use these documents for detailed contracts rather than duplicating them here.

- [DEVELOPMENT](docs/DEVELOPMENT.md): setup, commands and CI.
- [ARCHITECTURE](docs/ARCHITECTURE.md): module ownership, operation contracts, queue and worker behavior.
- [DESIGN](docs/DESIGN.md): shared components, visual conventions and interaction rules.
- [TESTING](docs/TESTING.md): test standards, media tests and native acceptance.
- [RELEASING](docs/RELEASING.md): versioning, release metadata and distribution verification.
- [Repository scripts](scripts/README.md): workspace and handoff tooling.
- [Media-tool acceptance](distribution/media-tools-acceptance.md): pinned tools and compatibility evidence.

Update documentation when a supported workflow or architectural contract changes. Do not add phase-by-phase implementation notes to this file. Keep technical release history in `CHANGELOG.md` and release bodies in `release-notes/`. A version increase merged to main can trigger automatic publication after CI.

## Workspace and handoff

- `.plans/` holds local plans and evidence, `.project/` holds local references, `.scratch/` holds experiments, and `.agent-work/` holds owner-managed tooling. Leave plans, skills and offline tooling unchanged unless explicitly requested.
- Use `just zip repo` or `just zip workspace` for exports and `just package` for changed-file handoffs. Package only task-owned changes at repository-relative paths; exclude local records, dependencies and generated files. Identify deletions explicitly.
- Review the final diff and report verification results and limitations. Commit, push or open a PR only when authorized. Use concise Conventional Commit subjects.
