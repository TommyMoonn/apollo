set shell := ["pwsh", "-NoLogo", "-NoProfile", "-Command"]

# List available commands.
default:
    @just --list

# Run the application with optimized interactive rendering.
[group("development")]
run:
    cargo run --locked -p apollo --profile interactive

# Build the application.
[group("development")]
build:
    cargo build --locked -p apollo

# Check compilation without producing a binary.
[group("development")]
check:
    cargo check --locked --workspace

# Format Rust source.
[group("verification")]
fmt:
    cargo fmt --all

# Check Rust formatting without writing files.
[group("verification")]
fmt-check:
    cargo fmt --all --check

# Run Clippy across supported targets and features; deny warnings.
[group("verification")]
lint:
    cargo clippy --locked --workspace --all-targets --all-features -- -D warnings

# Run the Rust tests.
[group("verification")]
test:
    cargo test --locked --workspace --all-targets

# Generate optional, on-demand Rust coverage diagnostics.
[group("verification")]
coverage:
    pwsh -NoProfile -File scripts/coverage-rust.ps1

# Test repository tooling and release policy in disposable fixtures.
[group("verification")]
test-scripts:
    pwsh -NoProfile -File tests/scripts/run.ps1
    pwsh -NoProfile -File tests/scripts/ReleasePolicy.Tests.ps1

# Run all local checks once, stopping on the first failure.
[group("verification")]
verify: fmt-check lint test build check-release test-scripts

# Export the current workspace; optional --project and --output.
[group("workspace")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
zip *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/zip-project.ps1 --mode workspace @args

# Export committed source; optional --project and --output.
[group("workspace")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
zip-repo *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/zip-project.ps1 --mode repo @args

# Apply a changed-files ZIP; optional --zip and --dry-run.
[group("workspace")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
apply *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/apply-changes.ps1 @args

# Review the working tree and check whitespace with Git.
[group("workspace")]
review:
    git status --short --untracked-files=all
    git --no-pager diff --stat HEAD
    git diff --check HEAD
    git diff --cached --check
    git diff --check

# Package a named change set; optional --tracked-only.
[group("workspace")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
package name="changes" *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/package-changes.ps1 --name @args

# Restore an import backup; optional --backup and --dry-run.
[group("workspace")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
restore *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/restore-changes.ps1 @args

# Clean Rust target/; use --dry-run to preview or --force for tracked content.
[group("workspace")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
clean *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/clean-generated.ps1 @args

# Update release version metadata.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
set-version version *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/set-version.ps1 @args

# Validate version metadata; optional --tag and --require-changelog.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
check-release *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/check-release.ps1 @args

# Detect a release candidate without modifying GitHub or creating tags.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
detect-release-candidate sha repo *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/detect-release-candidate.ps1 @args

# Build the Windows release executable.
[group("release")]
build-release:
    cargo build --locked -p apollo --release --target x86_64-pc-windows-msvc

# Stage the pinned media payload without building Apollo.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
stage-media-tools *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/stage-media-tools.ps1 @args

# Build the Windows installer from an existing executable.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
build-installer *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/build-windows-installer.ps1 @args

# Stage Windows release artifacts without rebuilding Apollo.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
stage-release *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/stage-windows-release.ps1 @args

# Verify a staged or downloaded Windows artifact set.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
verify-release *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/verify-windows-release.ps1 @args

# Run installed and portable acceptance against verified artifacts in an isolated user.
[group("release")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
smoke-installer *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/smoke-windows-installer.ps1 @args

# Run the real media harness against a staged pair (no installation).
[group("verification")]
[positional-arguments]
[script("pwsh", "-NoProfile", "-File")]
[extension(".ps1")]
test-media *flags:
    $ErrorActionPreference = 'Stop'
    & ./scripts/smoke-windows-installer.ps1 --media-only @args
