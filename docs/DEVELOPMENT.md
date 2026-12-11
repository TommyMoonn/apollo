# Apollo Development

> [!IMPORTANT]
> All of the documentation here are written by LLMs.

## Prerequisites

Apollo targets Windows as its primary development and validation platform.

Required development tools:

- Git
- Rust toolchain pinned by `rust-toolchain.toml`
- Visual Studio C++ build tools (MSVC x64) and Windows SDK, including the resource compiler and `fxc.exe`
- PowerShell 7 for repository scripts
- Just 1.33 or later for development recipes
- FFmpeg and FFprobe for media inspection, processing, and runtime smoke tests

Rustup is the recommended way to install the pinned Rust toolchain. From the repository root, the toolchain file should select the required version automatically.

### GPUI build requirements

Apollo declares exact `gpui` and `gpui_platform` 0.3.0 versions from the [official standalone GPUI repository (4ad1a22)](https://github.com/zed-industries/gpui/tree/4ad1a2253d014703d73980e5852e36d3a167e356). Both use exact package versions and the same immutable revision. On Windows, `gpui_platform` enables GPUI’s `windows-manifest` feature through its target-specific dependency. Linux GUI backends are not enabled. The application executable targets Windows x64. The workspace pins Rust 1.100.1. Tool discovery and worker settlement run independently of the current view; all five operations use the shared queue admission and execution path.

Before the first Windows build, ensure the pinned Geist Variable file is present as documented in [font assets](../assets/fonts/README.md). The [UI design guide](DESIGN.md) defines the shared presentation contracts.

GPUI compiles HLSL shaders in release builds. Install a Windows SDK with x64 `fxc.exe`. If it is not discoverable by GPUI, set `GPUI_FXC_PATH` to its full path in your development shell. For example, to locate the newest installed SDK compiler:

```powershell
$fxc = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\*\x64\fxc.exe" -File |
    Sort-Object { [version]$_.Directory.Parent.Name } -Descending |
    Select-Object -First 1
if (-not $fxc) { throw 'Install the Windows SDK with the x64 HLSL compiler.' }
$env:GPUI_FXC_PATH = $fxc.FullName
```

The Windows packaging workflow sets this path explicitly before its release build. Debug checks and coverage retain their existing commands. The upstream build embeds the Windows manifest and release shaders; Apollo retains its own icon and version resource.

After changing a GPUI revision, resolve the dependency graph before running the locked recipes. Run `cargo check --workspace --all-targets` without `--locked` to allow Cargo to resolve the changed dependencies while preserving compatible existing lock entries. Review the resulting lockfile diff and inspect `cargo metadata --locked --format-version 1` and `cargo tree --locked --target x86_64-pc-windows-msvc -e normal,build,dev` for a single standalone GPUI family and no old Zed-monorepo source. Then run `just verify` and complete native parity acceptance. Keep the resolved lockfile in version control.

Owner-managed offline bundles must be refreshed after resolving the new lockfile. Include the pinned Rust 1.100.1 toolchain and all locked Cargo sources, including Git-sourced GPUI workspace crates and their transitive dependencies. The previous Zed-monorepo vendor bundle cannot resolve the standalone revision. Regenerate it from the reviewed lockfile; include all newly resolved packages and preserve their source identities. Preserve the Git source-replacement entries emitted by `cargo vendor`. Windows release builds also need the installed Windows SDK; the Rust archive does not supply it.

Apollo is a Cargo workspace with `crates/apollo` (the native application), `crates/core` (application workflows, scheduler and settings, library `app_core`), `crates/media` (the independent media engine), `crates/ui` (shared appearance and GPUI controls) and `crates/views` (feature presentation, root and native adapters). The default member remains `apollo`; workspace verification covers all five. Run commands from the repository root; the root owns the lockfile, toolchain, build profiles and target directory. Shared assets and probe fixtures remain at the root. Use `cargo test --locked -p media --all-targets` for media-only changes and inspect `cargo tree --locked -p media --target x86_64-pc-windows-msvc -e normal,build,dev` to confirm the engine has no GPUI or application dependency.

FFmpeg and FFprobe run as separate processes. The Windows release packages include the pinned pair; `cargo build --locked -p apollo` does not download or copy media tools. Apollo discovers and validates them through one shared application owner rather than feature-specific checks. The queue owns file execution, using operation-specific preparation and shared settlement code; see [Architecture](ARCHITECTURE.md#source-intake-and-execution) for the execution boundaries.

### Pinned media tools for development

`distribution/media-tools.json` owns the exact Windows x64 archive URL, SHA-256, build identity, encoder inventory, redistribution paths and tested compatibility baseline. The pin is FFmpeg 7.0.2, Gyan build `7.0.2-essentials_build-www.gyan.dev`, not an arbitrary 7.0.2 binary.

Stage a verified development pair from the repository root:

```powershell
pwsh -NoProfile -File .\scripts\stage-media-tools.ps1 --output .scratch/dev-media
# A second, new destination can use the existing archive without network access:
pwsh -NoProfile -File .\scripts\stage-media-tools.ps1 --offline --output .scratch/dev-media-offline
```

The default cache is `.scratch/media-tools-cache`; `--cache <path>` selects another cache. A checksum mismatch fails before extraction. Offline cache misses fail without a download. Existing staging destinations are refused. The stager validates both versions and required encoders, but never attempts a GPU encode.

For `just run`, prepend the staged directory to PATH in that development shell, or copy the complete staged payload beside the built Apollo executable. Do not copy just one executable. Apollo prefers a complete valid pair beside the executable. See [Architecture](ARCHITECTURE.md#media-tool-discovery) for discovery and caching rules.

## Local commands

Run `just` or `just --list` from the repository root to discover available recipes. Rust commands use the toolchain pinned in `rust-toolchain.toml` and the checked-in Cargo lockfile.

| Command | Purpose |
| --- | --- |
| `just run` | Start the native application with the optimized interactive profile. |
| `cargo run --locked -p apollo` | Start with the unoptimized dev profile when debugging. |
| `just build` | Build the application. |
| `just check` | Check compilation without producing a binary. |
| `just fmt` / `just fmt-check` | Apply or check Rust formatting. |

The `interactive` Cargo profile follows Sonora's practice of optimizing UI code and dependencies during local development. It retains debug assertions and line tables, and writes to `target/interactive/` rather than `target/debug/`. Its first build compiles a separate set of optimized dependencies; subsequent builds are incremental. The existing check, lint, test, build, coverage and release profiles are unchanged. Use the same profile, window opacity, route, data and display settings when comparing responsiveness; an unoptimized dev binary is not a representative release-performance baseline.

The pinned GPUI `Window::bounds_changed` refreshes the window on native move as well as resize. Apollo retains native caption hit-testing and does not intercept or suppress those events. If moving an optimized window still stutters, compare the same interaction at 100% opacity and at the configured transparent opacity to isolate compositor cost; the app does not change these preferences automatically.

See [Testing](TESTING.md) for focused tests, `just verify`, tooling checks and native Windows acceptance. When changing tests, remove redundant or implementation-coupled cases, preserve meaningful failure coverage and use controlled completion instead of fixed timing assumptions.

## Continuous integration

The `CI` workflow runs the same complete validation for every pull request and every push to `main`. Four independent Windows jobs check formatting, strict Clippy, locked Rust tests followed by a real application build, and read-only release metadata plus tooling fixtures. Lint and test/build use separate Cargo-aware caches keyed by job, Rust compiler and dependency inputs. The test and build steps share a job and Cargo target directory. Formatting and the release metadata job do not restore a compilation cache. The latter installs the pinned minimal Rust toolchain and runs both PowerShell fixture suites without fetching Cargo dependencies, media archives or contacting GitHub release endpoints.

The `ci gate` check succeeds only when all four jobs succeed. It records their results in the run summary, including failed, cancelled or skipped jobs. Superseded pull request runs may be cancelled; each main-push run is kept separate so release validation can find the exact commit's CI result.

`just verify` runs the same checks locally, stopping at the first failure. `just test-scripts` runs both tooling fixture suites and is included in `just verify`. Coverage diagnostics, native artifact fixtures, `just test-media` and `just smoke-installer` remain outside the required gate. See [Testing](TESTING.md#windows-artifact-acceptance) for runtime acceptance and [Releasing](RELEASING.md) for the shared packaging workflow.

For branch protection or rulesets, require the GitHub Actions check named `ci gate`. First observe a hosted run of the updated workflow, add the new required check and confirm it is enforced on a pull request. Only then remove superseded required checks, including the previous `CI Gate` name if configured. Repository settings are owner-managed. The automatic release workflow requires successful push-triggered CI for the exact main commit and publishes only validated version increases. See [Releasing](RELEASING.md) for version preparation and the current publication procedure.

## Rust coverage diagnostics

Coverage is optional and runs separately from `ci gate`, `just verify` and release acceptance. On Windows x64, install the prerequisites explicitly from the repository root:

```powershell
pwsh -NoProfile -File scripts/coverage-rust.ps1 --install
just coverage
```

The installer uses the exact Rust version from `rust-toolchain.toml`, its matching `llvm-tools-preview` component and `cargo-llvm-cov` 0.9.0 with locked dependencies. A normal coverage run checks the prerequisites without installing or upgrading anything.

The command runs the same non-ignored Rust tests as `just test`, targeting `x86_64-pc-windows-msvc` with the checked-in Cargo lockfile. It prints a coverage summary and writes an HTML report and `summary.txt` in a new `.scratch/coverage/<run-id>/` directory. Open the printed `html/index.html` path in a browser. Instrumented binaries and profile data stay under `target/llvm-cov-target/`; `just clean` removes them with ordinary build output. Remove old coverage reports from `.scratch/coverage/` when no longer needed. Neither location belongs in source exports or change packages.

Coverage shows which code was exercised, not whether its behavior was tested well. Use unexercised paths to identify meaningful missing regressions. Ignored real-media tests and platform-inapplicable code are outside the measured run. There is no percentage threshold.

The separate `Coverage diagnostics` workflow runs only by manual dispatch from GitHub Actions. It does not run on pull requests or a schedule. It uses the same script and uploads available reports for seven days. Instrumentation or test failures fail that workflow, not the required CI gate.

## Workspace commands

```powershell
just zip repo
just zip workspace
git status --short --untracked-files=all
git diff --stat HEAD
git diff --check HEAD
just package my-task --tracked-only
just apply --zip 'C:/Downloads/apollo-task-changed-files.zip' --dry-run
just restore --backup 'C:/Backups/apollo import' --dry-run
just clean --dry-run
```

`just clean` removes only the project's `target/` directory. Tracked files require explicit `--force`; invalid roots, links and protected local content are always refused. Offline bundles, local plans and staged release artifacts outside `target/` are not cleanup targets.

See [repository scripts](../scripts/README.md) for all transfer and cleanup options. Offline preparation and maintenance are owner-managed, outside Just.

For module ownership, media policy and native assets, see [Architecture](ARCHITECTURE.md).

For release packaging, use `just build-release`, `just stage-release` and `just verify-release` as described in [Releasing](RELEASING.md). These commands are separate from ordinary verification. `just stage-media-tools` and `just build-installer` support direct diagnostic staging without rebuilding Apollo.

## Local workspace roots

The repository reserves these local roots:

```text
.plans/      local implementation plans
.project/    local project records and reviews
.scratch/    disposable working data
.agent-work/ owner-managed offline tooling and local files
```

They are intentionally ignored by Git and must never become build prerequisites. A clean clone must build and test without them.

Tracked development tooling belongs under `scripts/`. Offline bundle preparation is owner-managed; `.agent-work/`, generated archives and retired local bundle directories are excluded from workspace snapshots. Legacy planning paths remain passively protected by Git ignore rules.

### Renderer dependency boundary

Apollo uses standalone GPUI on Windows; the previous renderer and its dependency graph are retired. The non-Windows build exposes media and scheduler modules, with application and presentation contracts also compiled for unit tests. Use `cargo test --locked -p ui --all-targets` for shared appearance and control contracts; the Windows-specific GPUI controls require Windows verification. Run native `just verify` on Windows before accepting changes to GPUI. For dependency changes, inspect `cargo tree --locked --target x86_64-pc-windows-msvc -e normal,build,dev`, reconcile the third-party inventory, and refresh the offline vendor bundle using the committed lockfile. The retired preferences format remains historical; do not remove settings migration or overwrite old user data.
