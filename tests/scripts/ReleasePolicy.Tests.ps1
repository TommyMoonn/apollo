#requires -Version 7.0
# Offline release-policy fixtures. Native executable and staging checks are opt-in.
param([switch]$NativeArtifacts)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
$repo = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$validator = Join-Path $repo 'scripts/check-release.ps1'
$updater = Join-Path $repo 'scripts/set-version.ps1'
. $validator

function Assert-Check([bool]$Condition, [string]$Message) {
    if (-not $Condition) { throw $Message }
}

function Assert-Rejected([scriptblock]$Action, [string]$Case) {
    try { & $Action | Out-Null } catch { return }
    throw "Unexpectedly accepted: $Case"
}

function Initialize-ReleaseFixtureRepository([string]$Path, [string]$Repository) {
    $null = Invoke-RepositoryGit -ProjectRoot $Path -Arguments @('init', '--initial-branch=main', '--template=')
    foreach ($setting in @{
        'user.name' = 'Release fixture'; 'user.email' = 'fixture@example.invalid'
        'commit.gpgsign' = 'false'; 'tag.gpgsign' = 'false'; 'core.autocrlf' = 'false'
        'core.hooksPath' = (Join-Path $Path '.git/no-hooks')
    }.GetEnumerator()) {
        $null = Invoke-RepositoryGit -ProjectRoot $Path -Arguments @('config', $setting.Key, $setting.Value)
    }
    if ($Repository) {
        $null = Invoke-RepositoryGit -ProjectRoot $Path -Arguments @('remote', 'add', 'origin', "https://github.com/$Repository.git")
    }
}

# Recompute outer artifact digests without changing the expected ZIP payload records.
function Write-ReleaseFixtureProvenance([string]$Directory, $Provenance) {
    $lines = foreach ($name in @('Apollo-Setup-x64.exe','Apollo-windows-x64.zip')) {
        $Provenance.assets[$name] = Get-ReleaseFileRecord (Join-Path $Directory $name)
        "$($Provenance.assets[$name].sha256)  $name"
    }
    $sumPath = Join-Path $Directory 'SHA256SUMS.txt'
    [IO.File]::WriteAllText($sumPath, (($lines -join "`n") + "`n"))
    $Provenance.assets['SHA256SUMS.txt'] = Get-ReleaseFileRecord $sumPath
    [IO.File]::WriteAllText((Join-Path $Directory 'release-provenance.json'), ($Provenance | ConvertTo-Json -Depth 8))
}

$fixture = Join-Path ([IO.Path]::GetTempPath()) ('apollo-release-policy-' + [guid]::NewGuid().ToString('N'))
$environment = @{}
foreach ($name in @('GITHUB_REF', 'GITHUB_REF_TYPE', 'GITHUB_REF_NAME', 'GITHUB_REPOSITORY', 'GH_TOKEN', 'CARGO_NET_OFFLINE', 'CARGO_HOME')) {
    $environment[$name] = [Environment]::GetEnvironmentVariable($name)
}
try {
    foreach ($name in @('GITHUB_REF', 'GITHUB_REF_TYPE', 'GITHUB_REF_NAME', 'GITHUB_REPOSITORY')) {
        [Environment]::SetEnvironmentVariable($name, $null)
    }
    $env:CARGO_NET_OFFLINE = 'true'
    $env:CARGO_HOME = Join-Path $fixture 'cargo-home'
    # Fixtures must never inherit a real publication credential.
    $env:GH_TOKEN = 'apollo-fixture-not-a-token'
    $current = Invoke-ReleaseValidation -ProjectRoot $repo
    $null = Invoke-ReleaseValidation -ProjectRoot $repo -Tag "v$($current.Version)" -RequireChangelog
    Write-Host 'PASS current repository metadata and canonical note'

    # Release triggers and CI evidence lookups match display names, so a rename silently stops releases.
    $workflowDirectory = Join-Path $repo '.github/workflows'
    $ciWorkflow = [IO.File]::ReadAllText((Join-Path $workflowDirectory 'ci.yml'))
    $releaseWorkflow = [IO.File]::ReadAllText((Join-Path $workflowDirectory 'release.yml'))
    $ciName = [regex]::Match($ciWorkflow, '(?m)\Aname:[ \t]*(?<name>\S[^\r\n]*?)[ \t]*\r?$').Groups['name'].Value
    Assert-Check ($ciName.Length -gt 0) 'CI workflow has no top-level name.'
    Assert-Check ($releaseWorkflow -cmatch ('(?m)^\s+workflows:[ \t]*\[' + [regex]::Escape($ciName) + '\][ \t]*\r?$')) "Release does not trigger on the '$ciName' workflow."
    Assert-Check ([regex]::Matches($ciWorkflow, '(?m)^\s+name:[ \t]*ci gate[ \t]*\r?$').Count -eq 1) "CI has no single 'ci gate' job."
    foreach ($name in @('release.yml', 'windows-build.yml')) {
        $text = [IO.File]::ReadAllText((Join-Path $workflowDirectory $name))
        $gateNames = @([regex]::Matches($text, 'select\(\.name == "(?<job>[^"]+)"') | ForEach-Object { $_.Groups['job'].Value })
        Assert-Check ($gateNames.Count -gt 0 -and @($gateNames | Where-Object { $_ -cne 'ci gate' }).Count -eq 0) "$name does not look up the 'ci gate' job."
    }
    Write-Host 'PASS release workflow references to CI names'

    $null = New-Item -ItemType Directory -Path $fixture, (Join-Path $fixture 'crates/apollo/src'), (Join-Path $fixture 'release-notes') -Force
    Copy-Item -LiteralPath (Join-Path $repo 'rust-toolchain.toml') -Destination $fixture
    $manifestPath = Join-Path $fixture 'Cargo.toml'
    $lockPath = Join-Path $fixture 'Cargo.lock'
    $changelogPath = Join-Path $fixture 'CHANGELOG.md'
    $notePath = Join-Path $fixture 'release-notes/v1.2.3.md'
    $manifest = @'
[workspace]
resolver = "3"
members = ["crates/apollo"]
default-members = ["crates/apollo"]
[workspace.package]
version = "1.2.3"
edition = "2024"
'@
    $singleMemberManifestPath = Join-Path $fixture 'crates/apollo/Cargo.toml'
    [IO.File]::WriteAllText($manifestPath, "$manifest`n")
    [IO.File]::WriteAllText($singleMemberManifestPath, "[package]`nname = `"apollo`"`nversion.workspace = true`nedition.workspace = true`n")
    [IO.File]::WriteAllText((Join-Path $fixture 'crates/apollo/src/main.rs'), 'fn main() {}')
    Push-Location -LiteralPath $fixture
    try {
        & cargo generate-lockfile --offline --manifest-path $manifestPath
        if ($LASTEXITCODE -ne 0) { throw 'Could not generate the fixture lockfile.' }
    } finally { Pop-Location }
    $originalLock = [IO.File]::ReadAllText($lockPath)
    $originalManifest = [IO.File]::ReadAllText($manifestPath)
    $hashes = { @(Get-FileHash -LiteralPath $manifestPath, $lockPath, $singleMemberManifestPath | ForEach-Object Hash) -join ':' }
    $originalHashes = & $hashes

    # Only historical first-parent parsing accepts the pre-workspace format.
    [IO.File]::WriteAllText($manifestPath, "[package]`nname = `"apollo`"`nversion = `"1.2.3`"`n")
    try { Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $fixture } 'single-package current checkout' }
    finally { [IO.File]::WriteAllText($manifestPath, $originalManifest) }
    & $validator --project $fixture
    Assert-Check ((& $hashes) -ceq $originalHashes) 'Metadata validation modified version files.'
    Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $fixture -Tag 'v1.2.30' } 'partial tag'
    Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $fixture -RequireChangelog } 'candidate without tag'
    foreach ($version in @('0.0.0', '65535.65535.65535')) { Assert-StableReleaseVersion $version }
    foreach ($version in @('01.2.3', '1.2', '1.2.3-rc.1', '1.2.3+build', '65536.0.0', '1.65536.0', '1.2.65536', '999999999999999999.0.0')) {
        Assert-Rejected { Assert-StableReleaseVersion $version } $version
    }
    foreach ($badLock in @(
        $originalLock.Replace('version = "1.2.3"', 'version = "1.2.4"'),
        ($originalLock + "`n[[package]]`nname = `"apollo`"`nversion = `"1.2.3`"`n"),
        $originalLock.Replace('version = "1.2.3"', "version = `"1.2.3`"`nversion = `"1.2.3`"")
    )) {
        [IO.File]::WriteAllText($lockPath, $badLock)
        Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $fixture } 'invalid root lock entry'
    }
    [IO.File]::WriteAllText($lockPath, $originalLock)
    $env:GITHUB_REF_TYPE = 'tag'
    $env:GITHUB_REF_NAME = 'v1.2.3'
    $env:GITHUB_REF = 'refs/tags/v1.2.3'
    Assert-Check ((Invoke-ReleaseValidation -ProjectRoot $fixture).Tag -ceq 'v1.2.3') 'Inherited tag not used.'
    Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $fixture -Tag 'v1.2.4' } 'explicit tag conflict'
    $env:GITHUB_REF = 'refs/tags/v1.2.4'
    Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $fixture } 'inherited tag conflict'
    foreach ($name in @('GITHUB_REF', 'GITHUB_REF_TYPE', 'GITHUB_REF_NAME')) {
        [Environment]::SetEnvironmentVariable($name, $null)
    }
    Write-Host 'PASS stable version bounds, lock identity, exact tags and read-only validation'

    $heading = '## [1.2.3] - 2028-02-29'
    $link = '[1.2.3]: https://github.com/TommyMoonn/apollo/compare/v1.2.2...v1.2.3'
    $changelog = "$heading`n`n$link`n"
    $note = @'
## Downloads

- [Installer](https://github.com/TommyMoonn/apollo/releases/download/v1.2.3/Apollo-Setup-x64.exe)
- [Portable](https://github.com/TommyMoonn/apollo/releases/download/v1.2.3/Apollo-windows-x64.zip)

## Changes

- Preserve the user's media.
'@
    $note = ($note -replace '\r?\n', "`r`n") + "`r`n`r`n"
    $candidate = { Invoke-ReleaseValidation -ProjectRoot $fixture -Tag 'v1.2.3' -RequireChangelog }
    [IO.File]::WriteAllText($changelogPath, $changelog)
    Assert-Rejected $candidate 'missing note'
    [IO.File]::WriteAllText($notePath, $note)
    $result = & $candidate
    Assert-Check ($result.Note.Body -ceq $note -and $result.Note.Date -ceq '2028-02-29') 'Canonical body or date changed during parsing.'
    & $validator --project $fixture --tag v1.2.3 --require-changelog
    foreach ($invalid in @(
        "$link`n", "$heading`n", "$heading`n$changelog", "$changelog$link`n",
        $changelog.Replace('2028-02-29', '2027-02-29'), $changelog.Replace('...v1.2.3', '...v1.2.30')
    )) {
        [IO.File]::WriteAllText($changelogPath, $invalid)
        Assert-Rejected $candidate 'invalid changelog'
    }
    [IO.File]::WriteAllText($changelogPath, $changelog)
    foreach ($invalid in @(
        '', $note.Replace('## Changes', '## Other'), $note.Replace("- Preserve the user's media.", ''),
        $note.Replace('/v1.2.3/', '/v1.2.30/'), $note.Replace('Apollo-windows-x64.zip', 'Apollo-Setup-x64.exe'),
        $note.Replace('TommyMoonn/apollo', 'other/apollo'), $note.Replace("Preserve the user's media.", '{{change}}'),
        "$note## Changes`n- Duplicate", "# v1.2.3`n$note"
    )) {
        [IO.File]::WriteAllText($notePath, $invalid)
        Assert-Rejected $candidate 'invalid release note'
    }
    [IO.File]::WriteAllText($notePath, $note)
    Write-Host 'PASS candidate changelog, exact asset destinations and unchanged note body'

    # Use real Git commits and local tag objects. Substitute only the remote
    # transport: ls-remote reads the fixture itself, and gh returns fixture JSON.
    & {
        . (Join-Path $repo 'scripts/publish-release.ps1')
        . (Join-Path $repo 'scripts/stage-windows-release.ps1')
        $history = Join-Path $fixture 'candidate-history'
        $null = New-Item -ItemType Directory -Path $history, (Join-Path $history 'release-notes'), (Join-Path $history 'crates/apollo') -Force
        $identity = 'apollo-release-fixture/apollo'
        $candidateFixtureState = @{ calls = 0; exact = $null; records = @(); fail = $false; malformed = $false; listFailure = $false; invalidList = $false; gitFailure = $false }
        function GitFixture([string[]]$Arguments) {
            (Invoke-RepositoryGit -ProjectRoot $history -Arguments $Arguments).StdOut.Trim()
        }
        function Read-CandidateGit([string]$ProjectRoot, [string[]]$Arguments) {
            if ($Arguments[0] -ceq 'ls-remote') {
                $remotePath = if ($candidateFixtureState.gitFailure) { Join-Path $history "missing-remote.git" } else { $history }
                $Arguments = @($Arguments[0], $Arguments[1], $remotePath) + $Arguments[3..($Arguments.Count - 1)]
            }
            (Invoke-RepositoryGit -ProjectRoot $ProjectRoot -Arguments (@('--no-optional-locks', '--no-replace-objects') + $Arguments)).StdOut
        }
        function gh {
            $candidateFixtureState.calls++
            $global:LASTEXITCODE = 0
            if ($args[0] -cne 'api' -or $args[1] -cne '--hostname' -or $args[2] -cne 'github.com') {
                throw 'Unexpected GitHub command in read-only fixture.'
            }
            if ($candidateFixtureState.fail) { $global:LASTEXITCODE = 1; 'HTTP 401'; return }
            if ($args[3] -ceq 'graphql' -and $args -ccontains '--method' -and $args -ccontains 'POST' -and
                $args -ccontains 'tag=v0.10.0' -and @($args | Where-Object { $_ -clike 'query=query(*' }).Count -eq 1) {
                if ($candidateFixtureState.malformed) { '{'; return }
                @{ data = @{ repository = @{ nameWithOwner = $identity; release = $candidateFixtureState.exact } } } | ConvertTo-Json -Depth 8 -Compress
            }
            elseif ($args -ccontains 'GET' -and $args -ccontains '--paginate' -and $args -ccontains '--slurp' -and
                $args -ccontains "repos/$identity/releases?per_page=100") {
                if ($candidateFixtureState.listFailure) { $global:LASTEXITCODE = 1; 'HTTP 403'; return }
                if ($candidateFixtureState.invalidList) { '{}'; return }
                ConvertTo-Json -InputObject (,@($candidateFixtureState.records)) -Depth 8 -Compress
            }
            else { throw 'Unexpected GitHub operation; no writes are permitted in this fixture.' }
        }
        function Write-FixtureVersion([string]$Version) {
            [IO.File]::WriteAllText((Join-Path $history 'Cargo.toml'), "[workspace]`nresolver = `"3`"`nmembers = [`"crates/apollo`"]`n[workspace.package]`nversion = `"$Version`"`n")
            [IO.File]::WriteAllText((Join-Path $history 'crates/apollo/Cargo.toml'), "[package]`nname = `"apollo`"`nversion.workspace = true`n")
            [IO.File]::WriteAllText((Join-Path $history 'Cargo.lock'), "version = 4`n`n[[package]]`nname = `"apollo`"`nversion = `"$Version`"`n")
        }
        function Commit-Fixture([string]$Message) {
            $null = GitFixture @('add', '-A')
            $null = GitFixture @('commit', '--allow-empty', '-m', $Message)
            GitFixture @('rev-parse', 'HEAD')
        }
        Initialize-ReleaseFixtureRepository $history $identity
        foreach ($name in @('LICENSE','THIRD_PARTY_NOTICES.md','rust-toolchain.toml','distribution/media-tools.json')) {
            $destination = Join-Path $history $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
            Copy-Item -LiteralPath (Join-Path $repo $name) -Destination $destination
        }
        Write-FixtureVersion '0.9.0'
        $rootCommit = Commit-Fixture 'root'
        Assert-Rejected { Find-ReleaseCandidate $history $rootCommit $identity } 'root commit'
        $ordinary = Commit-Fixture 'ordinary change'
        # Without its tag, 0.9.0 is still pending and must carry complete release metadata.
        Assert-Rejected { Find-ReleaseCandidate $history $ordinary $identity } 'unpublished version without release metadata'
        $null = GitFixture @('tag', 'v0.9.0', $rootCommit)
        $outputPath = Join-Path $fixture 'candidate-output.txt'
        $oldOutput = $env:GITHUB_OUTPUT
        try {
            $env:GITHUB_OUTPUT = $outputPath
            $result = Invoke-DetectReleaseCandidateCli @($ordinary, $identity, '--project', $history) | ConvertFrom-Json
            Assert-Check (-not $result.candidate -and $result.version -ceq '0.9.0' -and $result.sha -ceq $ordinary -and $result.reason) 'Ordinary commit was not skipped.'
            $lines = Get-Content -LiteralPath $outputPath
            Assert-Check (($lines -join "`n") -ceq "candidate=false`nversion=0.9.0`nsha=$ordinary`nreason=$($result.reason)") 'Noncandidate machine outputs differ from JSON.'
            Assert-Check ($candidateFixtureState.calls -eq 0) 'Unchanged version contacted GitHub.'
        } finally { $env:GITHUB_OUTPUT = $oldOutput }
        Assert-Rejected { Find-ReleaseCandidate $history $rootCommit $identity } 'wrong checkout SHA'
        Assert-Rejected { Find-ReleaseCandidate $history 'abc' $identity } 'short SHA'
        Assert-Rejected { Find-ReleaseCandidate $history $ordinary 'owner/repo/extra' } 'invalid repository'
        Assert-Rejected { Find-ReleaseCandidate $history $ordinary 'other/apollo' } 'wrong repository'
        Write-FixtureVersion '0.10.0'
        Assert-Rejected { Find-ReleaseCandidate $history $ordinary $identity } 'dirty checkout'
        $badMetadata = Commit-Fixture 'version without release metadata'
        Assert-Rejected { Find-ReleaseCandidate $history $badMetadata $identity } 'missing candidate metadata'
        $null = GitFixture @('reset', '--hard', $ordinary)
        $null = GitFixture @('switch', '-c', 'release')
        Write-FixtureVersion '0.10.0'
        [IO.File]::WriteAllText((Join-Path $history 'CHANGELOG.md'), "## [0.10.0] - 2028-02-29`n`n[0.10.0]: https://github.com/TommyMoonn/apollo/compare/v0.9.0...v0.10.0`n")
        [IO.File]::WriteAllText((Join-Path $history 'release-notes/v0.10.0.md'), $note.Replace('v1.2.3', 'v0.10.0'))
        $null = Commit-Fixture 'release branch'
        $null = GitFixture @('switch', 'main')
        $null = Commit-Fixture 'main branch change'
        $null = GitFixture @('merge', '--no-ff', '--no-edit', 'release')
        $sha = GitFixture @('rev-parse', 'HEAD')
        $detect = { Find-ReleaseCandidate $history $sha $identity }
        $before = GitFixture @('show-ref')
        $oldOutput = $env:GITHUB_OUTPUT
        try {
            $env:GITHUB_OUTPUT = $outputPath
            [IO.File]::WriteAllText($outputPath, '')
            $candidate = Invoke-DetectReleaseCandidateCli @($sha, $identity, '--project', $history) | ConvertFrom-Json
            Assert-Check ($candidate.candidate -and $candidate.version -ceq '0.10.0' -and $candidate.sha -ceq $sha) 'Numeric increase on merge first parent was not detected.'
            Assert-Check (((Get-Content -LiteralPath $outputPath) -join "`n") -ceq "candidate=true`nversion=0.10.0`nsha=$sha`nreason=") 'Candidate machine outputs differ from JSON.'
        } finally { $env:GITHUB_OUTPUT = $oldOutput }
        Assert-Check ((GitFixture @('show-ref')) -ceq $before) 'Detection changed Git refs.'
        Assert-Check ((GitFixture @('status', '--porcelain')).Length -eq 0) 'Detection changed the checkout.'
        $null = GitFixture @('tag', 'v0.10.0', $ordinary)
        Assert-Rejected $detect 'wrong remote tag target'
        $null = GitFixture @('tag', '-d', 'v0.10.0')
        $null = GitFixture @('tag', 'v0.10.0', $sha)
        Assert-Check ((& $detect).candidate) 'Matching lightweight tag was rejected.'
        $null = GitFixture @('tag', '-d', 'v0.10.0')
        $null = GitFixture @('tag', '-a', 'v0.10.0', '-m', 'fixture tag', $sha)
        $candidateFixtureState.exact = @{ databaseId = 42; isDraft = $true }
        $record = @{ id = 42; draft = $true; tag_name = 'untagged-aabb'; name = 'v0.10.0'; target_commitish = $sha }
        $candidateFixtureState.records = @($record)
        Assert-Check ((& $detect).candidate) 'Matching annotated tag and pending draft were rejected.'
        $candidateFixtureState.records = @($record, @{ id = 43; draft = $true; tag_name = 'untagged-bbcc'; name = 'Apollo v0.10.0'; target_commitish = $sha })
        Assert-Rejected $detect 'ambiguous draft'
        $candidateFixtureState.records = @($record)
        $record.target_commitish = $ordinary
        Assert-Rejected $detect 'conflicting draft commit'
        $record.target_commitish = $sha
        $candidateFixtureState.exact = $null
        Assert-Rejected $detect 'unresolved draft'
        $candidateFixtureState.exact = @{ databaseId = 42; isDraft = $false }
        $record.draft = $false
        $record.tag_name = 'v0.10.0'
        Assert-Check ((& $detect).candidate) 'Matching published release replay was rejected.'
        $null = GitFixture @('tag', '-d', 'v0.10.0')
        Assert-Rejected $detect 'release without matching tag'
        $candidateFixtureState.exact = $null
        $candidateFixtureState.records = @()
        $candidateFixtureState.fail = $true
        Assert-Rejected $detect 'authentication failure'
        $candidateFixtureState.fail = $false
        $candidateFixtureState.malformed = $true
        Assert-Rejected $detect 'malformed GitHub JSON'
        $candidateFixtureState.malformed = $false
        $candidateFixtureState.listFailure = $true
        Assert-Rejected $detect 'failed release enumeration'
        $candidateFixtureState.listFailure = $false
        $candidateFixtureState.invalidList = $true
        Assert-Rejected $detect 'malformed release list'
        $candidateFixtureState.invalidList = $false
        $candidateFixtureState.gitFailure = $true
        Assert-Rejected $detect 'failed Git tag lookup'
        $candidateFixtureState.gitFailure = $false
        Assert-Check ((& $detect).candidate) 'Confirmed missing tag and release were rejected.'
        # Exercise the actual publisher with a real checkout, ZIP, checksums and provenance.
        # Replace only GitHub transport and native PE inspection for the synthetic executable.
        & {
            # Mock functions run in the caller's dynamic scope. Keep expected values and
            # remote state distinct from production parameters (especially $Body).
            $publisherFixtureSha = $sha
            $publisherFixtureRepository = $identity
            $publisherFixturePreviousSha = $ordinary
            $publisherFixtureHistory = $history
            $publisherFixtureVersion = '0.10.0'
            $publisherFixtureTag = "v$publisherFixtureVersion"
            $publisherFixtureNote = Read-CandidateGit $publisherFixtureHistory @('show', "${publisherFixtureSha}:release-notes/$publisherFixtureTag.md")
            $publisherFixtureArtifacts = Join-Path $fixture 'publisher-artifacts'
            $payloadDirectory = Join-Path $fixture 'publisher-payload'
            $publisherFixtureRemoteDirectory = Join-Path $fixture 'publisher-remote'
            foreach ($dir in @($publisherFixtureArtifacts, $payloadDirectory, $publisherFixtureRemoteDirectory)) { [void][IO.Directory]::CreateDirectory($dir) }
            $mediaPath = Join-Path $publisherFixtureHistory 'distribution/media-tools.json'
            $manifest = Read-MediaToolsManifest $mediaPath
            $sources = [ordered]@{}
            foreach ($name in (Get-WindowsPayloadPaths $manifest)) {
                $path = Join-Path $payloadDirectory $name
                [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
                switch -CaseSensitive ($name) {
                    'LICENSE' { Copy-Item -LiteralPath (Join-Path $publisherFixtureHistory $name) -Destination $path }
                    'THIRD_PARTY_NOTICES.md' { Copy-Item -LiteralPath (Join-Path $publisherFixtureHistory $name) -Destination $path }
                    'licenses/ffmpeg/media-tools.json' { Copy-Item -LiteralPath $mediaPath -Destination $path }
                    default { [IO.File]::WriteAllText($path, "synthetic payload: $name") }
                }
                $sources[$name] = $path
            }
            function Assert-ApolloResourceVersion([string]$Path, [string]$Version) {
                Assert-Check ($Version -ceq '0.10.0' -and [IO.File]::ReadAllText($Path) -ceq 'synthetic payload: Apollo.exe') 'Wrong synthetic executable supplied to resource inspection.'
            }
            New-WindowsReleaseZip -ZipPath (Join-Path $publisherFixtureArtifacts 'Apollo-windows-x64.zip') -PayloadSources $sources
            [IO.File]::WriteAllText((Join-Path $publisherFixtureArtifacts 'Apollo-Setup-x64.exe'), 'synthetic installer')
            $payloadRecords = [ordered]@{}
            foreach ($name in $sources.Keys) { $payloadRecords[$name] = Get-ReleaseFileRecord $sources[$name] }
            $sumPath = Join-Path $publisherFixtureArtifacts 'SHA256SUMS.txt'
            $provenancePath = Join-Path $publisherFixtureArtifacts 'release-provenance.json'
            $provenance = [ordered]@{
                schemaVersion = 1; candidateSha = $publisherFixtureSha; version = $publisherFixtureVersion
                target = 'x86_64-pc-windows-msvc'; rustVersion = Get-ReleaseRustPin $publisherFixtureHistory; nsisVersion = '3.11'
                mediaArchive = [ordered]@{ filename = $manifest.archive.filename; url = $manifest.archive.url; sha256 = $manifest.archive.sha256; buildIdentity = $manifest.buildIdentity }
                assets = [ordered]@{}; payload = $payloadRecords
            }
            Write-ReleaseFixtureProvenance $publisherFixtureArtifacts $provenance
            $zipPath = Join-Path $publisherFixtureArtifacts 'Apollo-windows-x64.zip'
            $installerPath = Join-Path $publisherFixtureArtifacts 'Apollo-Setup-x64.exe'
            $pristineZip = Join-Path $fixture 'pristine.zip'
            Copy-Item -LiteralPath $zipPath -Destination $pristineZip
            $verify = { Assert-WindowsReleaseArtifacts -ProjectRoot $publisherFixtureHistory -ArtifactsDirectory $publisherFixtureArtifacts -ExpectedSha $publisherFixtureSha -ExpectedVersion $publisherFixtureVersion }
            & $verify
            $originalJson = [IO.File]::ReadAllText($provenancePath)
            foreach ($field in @('candidateSha','version','target','schemaVersion','rustVersion','nsisVersion')) {
                $original = $provenance[$field]
                $provenance[$field] = 'invalid'
                [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 8))
                Assert-Rejected $verify "wrong provenance $field"
                $provenance[$field] = $original
            }
            foreach ($json in @('{', ('{"schemaVersion":1,' + $originalJson.TrimStart().Substring(1)))) {
                [IO.File]::WriteAllText($provenancePath, $json)
                Assert-Rejected $verify 'malformed or duplicate-key provenance'
            }
            [IO.File]::WriteAllText($provenancePath, $originalJson)
            $provenance.candidateSha = $null
            [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 8))
            Assert-Rejected $verify 'local provenance presented as a candidate'
            Assert-WindowsReleaseArtifacts -ProjectRoot $publisherFixtureHistory -ArtifactsDirectory $publisherFixtureArtifacts -ExpectedVersion $publisherFixtureVersion -Local
            $provenance.candidateSha = $publisherFixtureSha
            [IO.File]::WriteAllText($provenancePath, $originalJson)
            $extra = Join-Path $publisherFixtureArtifacts 'unrelated.txt'
            [IO.File]::WriteAllText($extra, 'keep')
            Assert-Rejected $verify 'extra artifact'
            Assert-Rejected { Assert-SafeStagingDirectory -ProjectRoot $publisherFixtureHistory -ExecutablePath $sources['Apollo.exe'] -OutputPath $publisherFixtureArtifacts } 'unrelated staging content'
            Assert-Check ([IO.File]::ReadAllText($extra) -ceq 'keep') 'Unrelated file changed.'
            Remove-Item -LiteralPath $extra
            Move-Item -LiteralPath $installerPath -Destination (Join-Path $fixture 'saved-installer')
            Assert-Rejected $verify 'missing artifact'
            Move-Item -LiteralPath (Join-Path $fixture 'saved-installer') -Destination $installerPath
            $originalSums = [IO.File]::ReadAllText($sumPath)
            foreach ($sums in @($originalSums.Replace('  Apollo-', ' Apollo-'), ($originalSums + $originalSums.Split("`n")[0] + "`n"))) {
                [IO.File]::WriteAllText($sumPath, $sums)
                $provenance.assets['SHA256SUMS.txt'] = Get-ReleaseFileRecord $sumPath
                [IO.File]::WriteAllText($provenancePath, ($provenance | ConvertTo-Json -Depth 8))
                Assert-Rejected $verify 'malformed or duplicate checksum'
            }
            foreach ($case in @('duplicate','case collision','traversal','rooted','missing license','corrupt payload')) {
                Copy-Item -LiteralPath $pristineZip -Destination $zipPath -Force
                $archive = [IO.Compression.ZipFile]::Open($zipPath, [IO.Compression.ZipArchiveMode]::Update)
                try {
                    switch ($case) {
                        'duplicate' { $null = $archive.CreateEntry('Apollo.exe') }
                        'case collision' { $null = $archive.CreateEntry('apollo.exe') }
                        'traversal' { $null = $archive.CreateEntry('../outside.txt') }
                        'rooted' { $null = $archive.CreateEntry('/outside.txt') }
                        'missing license' { $archive.GetEntry('licenses/ffmpeg/LICENSE').Delete() }
                        'corrupt payload' {
                            $entry = $archive.GetEntry('ffmpeg.exe')
                            $stream = $entry.Open()
                            try { $stream.WriteByte(0) } finally { $stream.Dispose() }
                        }
                    }
                } finally { $archive.Dispose() }
                # Update the outer hashes, not payload records, to reach the ZIP checks.
                Write-ReleaseFixtureProvenance $publisherFixtureArtifacts $provenance
                Assert-Rejected $verify $case
            }
            Copy-Item -LiteralPath $pristineZip -Destination $zipPath -Force
            Write-ReleaseFixtureProvenance $publisherFixtureArtifacts $provenance
            & $verify
            # Reuse the restored, valid fixture for the publication tests below.
            $json = [IO.File]::ReadAllText($provenancePath)
            $sums = [IO.File]::ReadAllText($sumPath)
            Write-Host 'PASS independent artifact identity, checksum coverage and ZIP payload rejection'
            $publisherFixtureRemote = @{ release = $null; other = @(); mode = ''; writes = [Collections.Generic.List[string]]::new(); nextAsset = 100; downloads = 0 }
            function Reset-PublisherFixture {
                if ((GitFixture @('tag','--list',$publisherFixtureTag)) -ceq $publisherFixtureTag) { $null = GitFixture @('tag','-d',$publisherFixtureTag) }
                $publisherFixtureRemote.release = $null; $publisherFixtureRemote.other = @(); $publisherFixtureRemote.mode = ''
                $publisherFixtureRemote.writes.Clear(); $publisherFixtureRemote.downloads = 0
            }
            function New-PublisherDraft {
                return @{ id = 42; draft = $true; prerelease = $false; tag_name = 'untagged-aabb'; name = $publisherFixtureTag; body = $publisherFixtureNote; target_commitish = $publisherFixtureSha; assets = @() }
            }
            function Add-RemoteFixtureAsset([string]$Path) {
                $name = [IO.Path]::GetFileName($Path)
                if (@($publisherFixtureRemote.release.assets | Where-Object { $_.name -ceq $name }).Count) { throw 'Fixture refuses replacement.' }
                $id = $publisherFixtureRemote.nextAsset
                $publisherFixtureRemote.nextAsset++
                $destination = Join-Path $publisherFixtureRemoteDirectory "$id.bin"
                Copy-Item -LiteralPath $Path -Destination $destination
                $record = Get-ReleaseFileRecord $destination
                $publisherFixtureRemote.release.assets += @{ id = $id; name = $name; size = $record.size; digest = "sha256:$($record.sha256)"; state = 'uploaded' }
            }
            function Invoke-CandidateGitHub([string[]]$Arguments) {
                if ($publisherFixtureRemote.mode -ceq 'api-error') { throw 'Fixture API unavailable.' }
                if ($Arguments[0] -ceq 'graphql') {
                    $exact = if ($null -ne $publisherFixtureRemote.release) { @{ databaseId = $publisherFixtureRemote.release.id; isDraft = $publisherFixtureRemote.release.draft } } else { $null }
                    return (ConvertTo-Json -InputObject @{ data = @{ repository = @{ nameWithOwner = $publisherFixtureRepository; release = $exact } } } -Depth 8 -Compress)
                }
                if ($Arguments -ccontains '--slurp' -and $Arguments -ccontains "repos/$publisherFixtureRepository/releases?per_page=100") {
                    if ($publisherFixtureRemote.mode -ceq 'bad-list') { return '{}' }
                    $records = @($publisherFixtureRemote.other)
                    if ($null -ne $publisherFixtureRemote.release) { $records += $publisherFixtureRemote.release }
                    return (ConvertTo-Json -InputObject (,@($records)) -Depth 12 -Compress)
                }
                # All mutation payloads come from the actual script's temporary JSON input.
                if ($Arguments.Count -ne 5 -or $Arguments[1] -cne '--method' -or $Arguments[3] -cne '--input') { throw 'Unexpected GitHub request in publication fixture.' }
                $request = Get-Content -Raw -LiteralPath $Arguments[4] | ConvertFrom-Json -AsHashtable
                switch -CaseSensitive ("$($Arguments[2]) $($Arguments[0])") {
                    "POST repos/$publisherFixtureRepository/git/refs" {
                        Assert-Check ($request.ref -ceq "refs/tags/$publisherFixtureTag" -and $request.sha -ceq $publisherFixtureSha) 'Incorrect tag mutation.'
                        $publisherFixtureRemote.writes.Add('tag')
                        if ($publisherFixtureRemote.mode -ceq 'tag-before') { throw 'Tag request failed before creation.' }
                        $null = GitFixture @('tag',$publisherFixtureTag,$publisherFixtureSha)
                        if ($publisherFixtureRemote.mode -ceq 'tag-after') { throw 'Tag response lost.' }
                    }
                    "POST repos/$publisherFixtureRepository/releases" {
                        Assert-Check ($request.tag_name -ceq $publisherFixtureTag) 'Incorrect draft tag.'
                        Assert-Check ($request.target_commitish -ceq $publisherFixtureSha) 'Incorrect draft target commit.'
                        Assert-Check ($request.draft -is [bool] -and $request.draft -and $request.prerelease -is [bool] -and -not $request.prerelease) 'Incorrect draft or prerelease status.'
                        Assert-Check ($request.body -is [string] -and $request.body -ceq $publisherFixtureNote) 'Incorrect draft release-note body.'
                        Assert-Check ($request.name -ceq $publisherFixtureTag) 'Incorrect draft title.'
                        Assert-Check ($null -eq $publisherFixtureRemote.release) 'Duplicate draft creation.'
                        $publisherFixtureRemote.writes.Add('draft')
                        $publisherFixtureRemote.release = New-PublisherDraft
                        if ($publisherFixtureRemote.mode -ceq 'draft-after') { throw 'Draft response lost.' }
                        return (ConvertTo-Json -InputObject $publisherFixtureRemote.release -Depth 8 -Compress)
                    }
                    "PATCH repos/$publisherFixtureRepository/releases/42" {
                        Assert-Check ($publisherFixtureRemote.release.draft -and $request.draft -eq $false -and $request.tag_name -ceq $publisherFixtureTag -and $publisherFixtureRemote.release.assets.Count -eq 3) 'Unsafe publication mutation.'
                        $publisherFixtureRemote.writes.Add('publish')
                        $publisherFixtureRemote.release.draft = $false; $publisherFixtureRemote.release.tag_name = $publisherFixtureTag
                        if ($publisherFixtureRemote.mode -ceq 'publish-after') { throw 'Publication response lost.' }
                        return (ConvertTo-Json -InputObject $publisherFixtureRemote.release -Depth 8 -Compress)
                    }
                    default { throw 'Unexpected/destructive mutation in publication fixture.' }
                }
                return '{}'
            }
            function Send-PublicationAsset([string]$Repository, [long]$ReleaseId, [string]$Path) {
                Assert-Check ($Repository -ceq $publisherFixtureRepository -and $ReleaseId -eq 42 -and $publisherFixtureRemote.release.draft) 'Wrong upload destination.'
                $publisherFixtureRemote.writes.Add("upload:$([IO.Path]::GetFileName($Path))")
                if ($publisherFixtureRemote.mode -ceq 'upload-before') { throw 'Upload failed before creation.' }
                Add-RemoteFixtureAsset $Path
                if ($publisherFixtureRemote.mode -ceq 'upload-after') { throw 'Upload response lost.' }
                if ($publisherFixtureRemote.mode -ceq 'bad-upload') { $publisherFixtureRemote.release.assets[-1].digest = 'sha256:wrong' }
                if ($publisherFixtureRemote.mode -ceq 'moved-tag') {
                    # Simulate an external writer; the publisher must not repair the tag.
                    $null = GitFixture @('tag','-f',$publisherFixtureTag,$publisherFixturePreviousSha)
                }
            }
            function Get-PublicationAssetDigest([string]$Repository, [long]$AssetId) {
                Assert-Check ($Repository -ceq $publisherFixtureRepository) 'Wrong download repository.'
                $publisherFixtureRemote.downloads++
                return Get-ReleaseFileRecord (Join-Path $publisherFixtureRemoteDirectory "$AssetId.bin")
            }
            $publish = { Invoke-ReleasePublication $publisherFixtureHistory $publisherFixtureSha $publisherFixtureVersion $publisherFixtureRepository $publisherFixtureArtifacts }
            function Assert-PublisherNoWrites([scriptblock]$Action, [string]$Case) {
                $before = $publisherFixtureRemote.writes.Count
                Assert-Rejected $Action $Case
                Assert-Check ($publisherFixtureRemote.writes.Count -eq $before) "$Case attempted a remote write."
            }
            function Assert-PublisherComplete {
                Assert-Check ($null -ne $publisherFixtureRemote.release -and -not $publisherFixtureRemote.release.draft -and $publisherFixtureRemote.release.assets.Count -eq 3 -and (GitFixture @('rev-list','-n','1',$publisherFixtureTag)) -ceq $publisherFixtureSha) 'Expected a complete published release at the candidate commit.'
            }

            Reset-PublisherFixture
            Assert-PublisherNoWrites { Invoke-ReleasePublication $publisherFixtureHistory $publisherFixturePreviousSha $publisherFixtureVersion $publisherFixtureRepository $publisherFixtureArtifacts } 'wrong SHA'
            Assert-PublisherNoWrites { Invoke-ReleasePublication $publisherFixtureHistory $publisherFixtureSha '0.10.1' $publisherFixtureRepository $publisherFixtureArtifacts } 'wrong version'
            $null = GitFixture @('checkout','--detach',$publisherFixturePreviousSha)
            # A pending commit whose version another commit already tagged has nothing to publish.
            Invoke-ReleasePublication $publisherFixtureHistory $publisherFixturePreviousSha '0.9.0' $publisherFixtureRepository $publisherFixtureArtifacts
            Assert-Check ($publisherFixtureRemote.writes.Count -eq 0) 'Superseded pending candidate wrote remote state.'
            $null = GitFixture @('checkout','main')
            [IO.File]::WriteAllText($sumPath, 'bad checksum')
            Assert-PublisherNoWrites $publish 'invalid checksums'
            [IO.File]::WriteAllText($sumPath, $sums)
            [IO.File]::WriteAllText($provenancePath, $json.Replace($publisherFixtureSha,$publisherFixturePreviousSha))
            Assert-PublisherNoWrites $publish 'wrong provenance SHA'
            [IO.File]::WriteAllText($provenancePath, $json)
            $null = GitFixture @('tag',$publisherFixtureTag,$publisherFixturePreviousSha)
            Assert-PublisherNoWrites $publish 'conflicting tag'
            Reset-PublisherFixture
            foreach ($mode in @('api-error','bad-list')) {
                $publisherFixtureRemote.mode = $mode
                Assert-PublisherNoWrites $publish $mode
            }
            Reset-PublisherFixture
            $publisherFixtureRemote.other = @(@{ id = 77; draft = $false; prerelease = $false; tag_name = 'v0.11.0'; name = 'Apollo v0.11.0'; target_commitish = $publisherFixturePreviousSha })
            Assert-PublisherNoWrites $publish 'higher stable version already published'

            foreach ($mode in @('', 'tag-after', 'draft-after')) {
                Reset-PublisherFixture
                $publisherFixtureRemote.mode = $mode
                & $publish
                Assert-PublisherComplete
                Assert-Check ($publisherFixtureRemote.writes.Count -eq 6) 'Expected only tag, draft, three assets and publication.'
                $publisherFixtureRemote.writes.Clear()
                & $publish
                Assert-Check ($publisherFixtureRemote.writes.Count -eq 0) 'Matching published replay performed writes.'
            }
            # Even if a newer release exists, a byte-identical published replay is a no-op.
            $publisherFixtureRemote.other = @(@{ id = 77; draft = $false; prerelease = $false; tag_name = 'v0.11.0'; name = 'Apollo v0.11.0'; target_commitish = $publisherFixturePreviousSha })
            & $publish
            Assert-Check ($publisherFixtureRemote.writes.Count -eq 0) 'Older matching published replay wrote remote state.'
            $publisherFixtureRemote.release.body += 'untracked change'
            Assert-PublisherNoWrites $publish 'conflicting published body'
            $publisherFixtureRemote.release.body = $publisherFixtureNote
            $publisherFixtureRemote.release.assets[0].digest = 'sha256:wrong'
            Assert-PublisherNoWrites $publish 'conflicting published asset'

            Reset-PublisherFixture
            $publisherFixtureRemote.mode = 'tag-before'
            Assert-Rejected $publish 'interrupted tag creation before write'
            Assert-Check ($null -eq $publisherFixtureRemote.release -and $publisherFixtureRemote.writes.Count -eq 1) 'Failed tag creation continued to draft creation.'
            $publisherFixtureRemote.mode = ''
            & $publish
            Assert-PublisherComplete

            foreach ($mode in @('upload-before','upload-after','publish-after')) {
                Reset-PublisherFixture
                $publisherFixtureRemote.mode = $mode
                Assert-Rejected $publish $mode
                Assert-Check ($null -ne $publisherFixtureRemote.release) 'Interrupted operation discarded the release.'
                $priorAssets = @($publisherFixtureRemote.release.assets | ForEach-Object { $_.id })
                $publisherFixtureRemote.mode = ''; $publisherFixtureRemote.writes.Clear()
                & $publish
                Assert-PublisherComplete
                foreach ($id in $priorAssets) { Assert-Check ($id -in @($publisherFixtureRemote.release.assets | ForEach-Object { $_.id })) 'Retry replaced an existing asset.' }
                if ($mode -ceq 'publish-after') { Assert-Check ($publisherFixtureRemote.writes.Count -eq 0) 'Lost publication response caused further writes.' }
            }

            Reset-PublisherFixture
            $publisherFixtureRemote.mode = 'moved-tag'
            Assert-Rejected $publish 'tag moved after upload'
            Assert-Check ($publisherFixtureRemote.release.draft -and (GitFixture @('rev-list','-n','1',$publisherFixtureTag)) -ceq $publisherFixturePreviousSha -and $publisherFixtureRemote.writes -cnotcontains 'publish') 'Publisher repaired a conflicting tag or published after the tag moved.'
            $publisherFixtureRemote.mode = ''
            Assert-PublisherNoWrites $publish 'stale tag on retry'

            Reset-PublisherFixture
            $publisherFixtureRemote.mode = 'bad-upload'
            Assert-Rejected $publish 'uploaded digest failed verification'
            Assert-Check ($publisherFixtureRemote.release.draft -and $publisherFixtureRemote.release.assets.Count -eq 1 -and $publisherFixtureRemote.writes -cnotcontains 'publish') 'Failed verification published a draft.'
            $publisherFixtureRemote.mode = ''
            Assert-PublisherNoWrites $publish 'conflicting partial upload'

            Reset-PublisherFixture
            $null = GitFixture @('tag','-a',$publisherFixtureTag,'-m','fixture tag',$publisherFixtureSha)
            $publisherFixtureRemote.release = New-PublisherDraft
            Add-RemoteFixtureAsset (Join-Path $publisherFixtureArtifacts 'Apollo-Setup-x64.exe')
            $publisherFixtureRemote.release.assets[0].digest = $null
            $publisherFixtureRemote.release.assets += @{ id = 999; name = 'unexpected.bin'; size = 1; state = 'uploaded'; digest = 'sha256:wrong' }
            Assert-PublisherNoWrites $publish 'extra draft asset'
            $publisherFixtureRemote.release.assets = @($publisherFixtureRemote.release.assets[0])
            $publisherFixtureRemote.release.assets[0].state = 'starter'
            Assert-PublisherNoWrites $publish 'incomplete starter asset'
            $publisherFixtureRemote.release.assets[0].state = 'uploaded'
            $publisherFixtureRemote.release.name = 'Wrong title'
            Assert-PublisherNoWrites $publish 'conflicting draft title'
            $publisherFixtureRemote.release.name = "Apollo $publisherFixtureTag"
            Assert-PublisherNoWrites $publish 'legacy prefixed draft title'
            $publisherFixtureRemote.release.name = $publisherFixtureTag
            $publisherFixtureRemote.other = @(@{ id = 88; draft = $true; prerelease = $false; tag_name = 'untagged-bbcc'; name = "Apollo $publisherFixtureTag"; target_commitish = $publisherFixtureSha })
            Assert-PublisherNoWrites $publish 'ambiguous draft identity'
            $publisherFixtureRemote.other = @()
            & $publish
            Assert-PublisherComplete
            Assert-Check ($publisherFixtureRemote.downloads -gt 0 -and $publisherFixtureRemote.writes.Count -eq 3 -and $publisherFixtureRemote.writes -cnotcontains 'upload:Apollo-Setup-x64.exe') 'Existing digest-less asset was not verified and reused.'
            [IO.File]::WriteAllText((Join-Path $publisherFixtureRemoteDirectory "$($publisherFixtureRemote.release.assets[0].id).bin"), 'corrupt downloaded asset')
            Assert-PublisherNoWrites $publish 'downloaded asset bytes do not match'
            Reset-PublisherFixture
            Write-Host 'PASS publisher state transitions, interrupted operations, asset reconciliation and no-write conflicts'
        }

        # A failed publication followed by a later main commit (such as a workflow fix) at the
        # same version: the later commit publishes the pending version unless another commit owns its tag.
        $pending = Commit-Fixture 'release pipeline fix'
        $detectPending = { Find-ReleaseCandidate $history $pending $identity }
        $result = & $detectPending
        Assert-Check ($result.candidate -and $result.version -ceq '0.10.0' -and $result.sha -ceq $pending) 'Unpublished unchanged version was not a candidate.'
        $null = GitFixture @('tag', 'v0.10.0', $pending)
        Assert-Check ((& $detectPending).candidate) 'Interrupted pending publication at its own tag was not resumable.'
        $null = GitFixture @('tag', '-d', 'v0.10.0')
        $null = GitFixture @('tag', 'v0.10.0', $sha)
        $calls = $candidateFixtureState.calls
        $result = & $detectPending
        Assert-Check (-not $result.candidate -and $result.version -ceq '0.10.0' -and $result.reason) 'Version tagged at another commit was not skipped.'
        Assert-Check ($candidateFixtureState.calls -eq $calls) 'Version tagged at another commit contacted GitHub.'
        $null = GitFixture @('tag', '-d', 'v0.10.0')
        Write-Host 'PASS pending unchanged version publishes from a later commit until tagged'

        Write-FixtureVersion '0.9.0'
        $down = Commit-Fixture 'downgrade'
        Assert-Rejected { Find-ReleaseCandidate $history $down $identity } 'downgrade'
        Write-FixtureVersion '0.11.0-rc.1'
        $invalid = Commit-Fixture 'prerelease'
        Assert-Rejected { Find-ReleaseCandidate $history $invalid $identity } 'prerelease'
        Write-FixtureVersion '0.11.0'
        $invalidParent = Commit-Fixture 'stable after prerelease'
        Assert-Rejected { Find-ReleaseCandidate $history $invalidParent $identity } 'invalid parent version'
        Write-Host 'PASS read-only candidate transitions, first-parent identity, remote conflicts and machine outputs'
    }

    & $updater 1.2.4 --project $fixture
    $expectedLock = $originalLock.Replace('version = "1.2.3"', 'version = "1.2.4"')
    Assert-Check (([IO.File]::ReadAllText($lockPath) -replace '\r\n', "`n") -ceq ($expectedLock -replace '\r\n', "`n")) 'Unrelated lockfile content changed.'
    Assert-Check (([IO.File]::ReadAllText($manifestPath)) -ceq $originalManifest.Replace('version = "1.2.3"', 'version = "1.2.4"')) 'Manifest change was not version-only.'
    $updatedHashes = & $hashes
    & $updater 1.2.4 --project $fixture
    Assert-Check ((& $hashes) -ceq $updatedHashes) 'No-op version update modified files.'

    Assert-Check (([IO.File]::ReadAllText($notePath) -ceq $note) -and ([IO.File]::ReadAllText($changelogPath) -ceq $changelog)) 'Version update modified release prose.'
    Write-Host 'PASS single-member workspace version-only update and no-op'
    # A local package and a registry package share a name. A tiny directory
    # source stands in for the registry, so even an empty Cargo cache works.
    $workspaceRoot = Join-Path $fixture 'workspace'
    $workspaceManifestPath = Join-Path $workspaceRoot 'Cargo.toml'
    $workspaceLockPath = Join-Path $workspaceRoot 'Cargo.lock'
    $apolloManifestPath = Join-Path $workspaceRoot 'crates/apollo/Cargo.toml'
    $localManifestPath = Join-Path $workspaceRoot 'crates/serde/Cargo.toml'
    foreach ($path in @('crates/apollo/src', 'crates/serde/src', 'release-notes')) {
        [void][IO.Directory]::CreateDirectory((Join-Path $workspaceRoot $path))
    }
    $externalVersion = '1.0.0'
    $externalPackage = Join-Path $fixture "fixture-vendor/serde-$externalVersion"
    [void][IO.Directory]::CreateDirectory((Join-Path $externalPackage 'src'))
    [IO.File]::WriteAllText((Join-Path $externalPackage 'Cargo.toml'), "[package]`nname = `"serde`"`nversion = `"$externalVersion`"`nedition = `"2024`"`n")
    [IO.File]::WriteAllText((Join-Path $externalPackage 'src/lib.rs'), '')
    # Cargo directory sources require checksum metadata, including the package
    # checksum recorded in the lockfile. No registry index or download is used.
    $checksums = @{ files = @{}; package = ('a' * 64) }
    foreach ($name in @('Cargo.toml', 'src/lib.rs')) {
        $checksums.files[$name] = (Get-FileHash -LiteralPath (Join-Path $externalPackage $name)).Hash.ToLowerInvariant()
    }
    [IO.File]::WriteAllText((Join-Path $externalPackage '.cargo-checksum.json'), ($checksums | ConvertTo-Json -Depth 3))
    [void][IO.Directory]::CreateDirectory((Join-Path $workspaceRoot '.cargo'))
    [IO.File]::WriteAllText((Join-Path $workspaceRoot '.cargo/config.toml'), @'
[source.crates-io]
replace-with = "fixture-vendor"
[source.fixture-vendor]
directory = "../fixture-vendor"
'@)
    $workspaceManifest = @'
[workspace]
resolver = "3"
members = [
    "crates/apollo", # executable
    "crates/serde",
]
default-members = ["crates/apollo"]

[workspace.package]
version = "1.2.3"
edition = "2024"
[workspace.metadata.release-fixture]
version = "9.9.9"
'@
    $apolloManifest = @"
[package]
name = "apollo"
version.workspace = true
edition.workspace = true
[dependencies]
local-serde = { package = "serde", path = "../serde" }
serde = { version = "=$externalVersion", default-features = false }
[package.metadata.release-fixture]
version = "9.9.9"
"@
    $localManifest = @'
[package]
name = "serde"
version = { workspace = true }
edition.workspace = true
'@
    [IO.File]::WriteAllText($workspaceManifestPath, "$workspaceManifest`n")
    [IO.File]::WriteAllText($apolloManifestPath, "$apolloManifest`n")
    [IO.File]::WriteAllText($localManifestPath, "$localManifest`n")
    [IO.File]::WriteAllText((Join-Path $workspaceRoot 'crates/apollo/src/main.rs'), 'fn main() {}')
    [IO.File]::WriteAllText((Join-Path $workspaceRoot 'crates/serde/src/lib.rs'), '')
    Push-Location -LiteralPath $workspaceRoot
    try {
        & cargo generate-lockfile --offline --manifest-path $workspaceManifestPath
        if ($LASTEXITCODE -ne 0) { throw 'Could not generate the workspace fixture lockfile.' }
    } finally { Pop-Location }
    $workspaceLock = [IO.File]::ReadAllText($workspaceLockPath)
    $workspaceManifest = [IO.File]::ReadAllText($workspaceManifestPath)
    $apolloManifest = [IO.File]::ReadAllText($apolloManifestPath)
    $localManifest = [IO.File]::ReadAllText($localManifestPath)
    $workspaceHashes = { @(Get-FileHash -LiteralPath $workspaceManifestPath, $workspaceLockPath, $apolloManifestPath, $localManifestPath | ForEach-Object Hash) -join ':' }
    $workspaceBefore = & $workspaceHashes
    Assert-Check ((Invoke-ReleaseValidation -ProjectRoot $workspaceRoot).Version -ceq '1.2.3') 'Inherited workspace version was not recognized.'
    Assert-Check ((& $workspaceHashes) -ceq $workspaceBefore) 'Workspace validation modified files.'
    foreach ($invalidRoot in @(
        ($workspaceManifest + "`n[package]`nname = `"apollo`"`nversion = `"1.2.3`"`n"),
        ($workspaceManifest + "`n[workspace.package]`nversion = `"1.2.3`"`n"),
        $workspaceManifest.Replace('"crates/serde",', '"crates/*",'),
        $workspaceManifest.Replace('"crates/serde",', '"crates/apollo",'),
        $workspaceManifest.Replace('"crates/serde",', '"crates/missing",'),
        $workspaceManifest.Replace('version = "1.2.3"', "version = `"1.2.3`"`nversion = `"1.2.3`""),
        $workspaceManifest.Replace('[workspace.package]', '[workspace."package"]')
    )) {
        [IO.File]::WriteAllText($workspaceManifestPath, $invalidRoot)
        Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $workspaceRoot } 'invalid workspace root'
    }
    [IO.File]::WriteAllText($workspaceManifestPath, $workspaceManifest)
    foreach ($invalidMember in @(
        $localManifest.Replace('version = { workspace = true }', 'version = "1.2.3"'),
        $localManifest.Replace('version = { workspace = true }', 'version = "9.9.9"'),
        $localManifest.Replace('workspace = true }', 'workspace = false }'),
        $localManifest.Replace('name = "serde"', 'name = "apollo"')
    )) {
        [IO.File]::WriteAllText($localManifestPath, $invalidMember)
        Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $workspaceRoot } 'invalid member metadata'
    }
    [IO.File]::WriteAllText($localManifestPath, $localManifest)
    foreach ($invalidLock in @(
        [regex]::Replace($workspaceLock, '(?m)(name = "serde"\r?\nversion = )"1\.2\.3"', '${1}"1.2.4"'),
        ($workspaceLock + "`n[[package]]`nname = `"serde`"`nversion = `"1.2.3`"`n"),
        ($workspaceLock + "`n[[package]]`nname = `"undeclared`"`nversion = `"1.2.3`"`n")
    )) {
        [IO.File]::WriteAllText($workspaceLockPath, $invalidLock)
        Assert-Rejected { Invoke-ReleaseValidation -ProjectRoot $workspaceRoot } 'invalid workspace lock metadata'
    }
    [IO.File]::WriteAllText($workspaceLockPath, $workspaceLock)
    & $updater 1.2.4 --project $workspaceRoot
    Assert-Check ((Invoke-ReleaseValidation -ProjectRoot $workspaceRoot).Version -ceq '1.2.4') 'Workspace update did not synchronize both members.'
    Assert-Check (([IO.File]::ReadAllText($workspaceManifestPath)) -ceq $workspaceManifest.Replace('version = "1.2.3"', 'version = "1.2.4"')) 'Workspace authority changed beyond version.'
    Assert-Check (([IO.File]::ReadAllText($apolloManifestPath) -ceq $apolloManifest) -and ([IO.File]::ReadAllText($localManifestPath) -ceq $localManifest)) 'Version updater rewrote an inherited member.'
    $expectedWorkspaceLock = $workspaceLock.Replace('version = "1.2.3"', 'version = "1.2.4"').Replace('"serde 1.2.3",', '"serde 1.2.4",')
    Assert-Check (([IO.File]::ReadAllText($workspaceLockPath) -replace '\r\n', "`n") -ceq ($expectedWorkspaceLock -replace '\r\n', "`n")) 'Workspace update changed unrelated lock records or lost a local dependency reference.'
    $workspaceUpdated = & $workspaceHashes
    & $updater 1.2.4 --project $workspaceRoot
    Assert-Check ((& $workspaceHashes) -ceq $workspaceUpdated) 'Workspace same-version update changed files.'
    foreach ($failure in @('cargo failure', 'external mutation', 'member mutation')) {
        $receipt = @{ Calls = 0 }
        & {
            function cargo {
                $receipt.Calls++
                if ($failure -ceq 'cargo failure') {
                    [IO.File]::AppendAllText($workspaceLockPath, "`n# interrupted update`n")
                    $global:LASTEXITCODE = 1
                } else {
                    if ($args[0] -ceq 'update') {
                        $changed = [IO.File]::ReadAllText($workspaceLockPath).Replace('version = "1.2.4"', 'version = "1.2.5"').Replace('"serde 1.2.4",', '"serde 1.2.5",')
                        if ($failure -ceq 'external mutation') {
                            $changed = $changed.Replace("version = `"$externalVersion`"", 'version = "9.9.9"')
                        } else {
                            [IO.File]::AppendAllText($localManifestPath, "`n# unexpected member edit`n")
                        }
                        [IO.File]::WriteAllText($workspaceLockPath, $changed)
                    }
                    $global:LASTEXITCODE = 0
                }
            }
            Assert-Rejected { & $updater 1.2.5 --project $workspaceRoot } $failure
        }
        Assert-Check ($receipt.Calls -gt 0 -and (& $workspaceHashes) -ceq $workspaceUpdated) 'Workspace rollback failed to restore original bytes.'
    }
    Write-Host 'PASS workspace inheritance, real Cargo local dependency update, external records and rollback'

    # Only local candidate detection is needed here: no GitHub calls. Each fixture
    # repository answers its own remote tag lookups.
    . (Join-Path $repo 'scripts/detect-release-candidate.ps1')
    function Read-CandidateGit([string]$ProjectRoot, [string[]]$Arguments) {
        if ($Arguments[0] -ceq 'ls-remote') { $Arguments = @($Arguments[0], $Arguments[1], $ProjectRoot) + $Arguments[3..($Arguments.Count - 1)] }
        (Invoke-RepositoryGit -ProjectRoot $ProjectRoot -Arguments (@('--no-optional-locks', '--no-replace-objects') + $Arguments)).StdOut
    }
    function WorkspaceGit([string[]]$Arguments) {
        (Invoke-RepositoryGit -ProjectRoot $workspaceRoot -Arguments $Arguments).StdOut.Trim()
    }
    function Commit-WorkspaceFixture([string]$Message) {
        $null = WorkspaceGit @('add', '-A')
        $null = WorkspaceGit @('commit', '-m', $Message)
        WorkspaceGit @('rev-parse', 'HEAD')
    }
    $identity = 'apollo-release-fixture/apollo'
    Initialize-ReleaseFixtureRepository $workspaceRoot $identity
    $updatedWorkspaceManifest = [IO.File]::ReadAllText($workspaceManifestPath)
    $updatedWorkspaceLock = [IO.File]::ReadAllText($workspaceLockPath)
    [IO.File]::WriteAllText($workspaceManifestPath, "[package]`nname = `"apollo`"`nversion = `"1.2.4`"`n")
    [IO.File]::WriteAllText($workspaceLockPath, "version = 4`n`n[[package]]`nname = `"apollo`"`nversion = `"1.2.4`"`n")
    $historical = Commit-WorkspaceFixture 'historical single package'
    $null = WorkspaceGit @('tag', 'v1.2.4', $historical)
    [IO.File]::WriteAllText($workspaceManifestPath, $updatedWorkspaceManifest)
    [IO.File]::WriteAllText($workspaceLockPath, $updatedWorkspaceLock)
    $migration = Commit-WorkspaceFixture 'same-version workspace migration'
    $result = Get-LocalReleaseCandidate $workspaceRoot $migration $identity
    Assert-Check (-not $result.candidate -and $result.version -ceq '1.2.4' -and $result.sha -ceq $migration) 'Workspace migration triggered a release.'
    # Even when git status hides a modification, the tracked member blob check must reject it.
    $null = WorkspaceGit @('update-index', '--assume-unchanged', 'crates/serde/Cargo.toml')
    try {
        [IO.File]::AppendAllText($localManifestPath, "`n# changed member`n")
        Assert-Rejected { Get-LocalReleaseCandidate $workspaceRoot $migration $identity } 'dirty workspace member'
    } finally {
        [IO.File]::WriteAllText($localManifestPath, $localManifest)
        $null = WorkspaceGit @('update-index', '--no-assume-unchanged', 'crates/serde/Cargo.toml')
    }
    & $updater 1.2.5 --project $workspaceRoot
    [IO.File]::WriteAllText((Join-Path $workspaceRoot 'CHANGELOG.md'), "## [1.2.5] - 2028-02-29`n`n[1.2.5]: https://github.com/TommyMoonn/apollo/compare/v1.2.4...v1.2.5`n")
    [IO.File]::WriteAllText((Join-Path $workspaceRoot 'release-notes/v1.2.5.md'), $note.Replace('v1.2.3', 'v1.2.5'))
    $increment = Commit-WorkspaceFixture 'workspace release increment'
    $result = Get-LocalReleaseCandidate $workspaceRoot $increment $identity
    Assert-Check ($result.candidate -and $result.version -ceq '1.2.5' -and $result.sha -ceq $increment) 'Workspace version increase not detected.'
    & $updater 1.2.4 --project $workspaceRoot
    $downgrade = Commit-WorkspaceFixture 'workspace downgrade'
    Assert-Rejected { Get-LocalReleaseCandidate $workspaceRoot $downgrade $identity } 'workspace downgrade'
    Write-Host 'PASS historical package parent, unchanged workspace migration, member tracking and later version transitions'

    # Exercise the actual checked-in manifest and lockfile in a disposable Git
    # history with the previous root-package shape. The fixture's own tag marks the
    # current version as released, so no GitHub operation is needed.
    $actualMigrationRoot = Join-Path $fixture 'actual-migration'
    [void][IO.Directory]::CreateDirectory($actualMigrationRoot)
    function ActualMigrationGit([string[]]$Arguments) {
        (Invoke-RepositoryGit -ProjectRoot $actualMigrationRoot -Arguments $Arguments).StdOut.Trim()
    }
    Initialize-ReleaseFixtureRepository $actualMigrationRoot $identity
    [IO.File]::WriteAllText((Join-Path $actualMigrationRoot 'Cargo.toml'), "[package]`nname = `"apollo`"`nversion = `"$($current.Version)`"`n")
    Copy-Item -LiteralPath (Join-Path $repo 'Cargo.lock') -Destination $actualMigrationRoot
    $null = ActualMigrationGit @('add', '-A')
    $null = ActualMigrationGit @('commit', '-m', 'pre-workspace root package')
    $null = ActualMigrationGit @('tag', "v$($current.Version)", 'HEAD')
    foreach ($relative in $current.Manifest.ManifestPaths) {
        $destination = Join-Path $actualMigrationRoot $relative
        [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
        Copy-Item -LiteralPath (Join-Path $repo $relative) -Destination $destination -Force
    }
    $null = ActualMigrationGit @('add', '-A')
    $null = ActualMigrationGit @('commit', '-m', 'actual workspace metadata')
    $actualMigrationSha = ActualMigrationGit @('rev-parse', 'HEAD')
    $actualMigrationResult = Get-LocalReleaseCandidate $actualMigrationRoot $actualMigrationSha $identity
    Assert-Check (-not $actualMigrationResult.candidate -and $actualMigrationResult.version -ceq $current.Version) 'Actual workspace metadata migration triggered a release.'
    Write-Host 'PASS actual workspace metadata migration is not a release'

    # Use a real built Apollo executable for PE/resource checks. The other fixture
    # bytes only exercise artifact integrity; they are not installer/media acceptance.
    . (Join-Path $repo 'scripts/stage-windows-release.ps1')
    $mediaManifestPath = Join-Path $repo 'distribution/media-tools.json'
    $media = Read-MediaToolsManifest $mediaManifestPath
    $badCache = Join-Path $fixture 'corrupt-cache'
    [void][IO.Directory]::CreateDirectory($badCache)
    [IO.File]::WriteAllText((Join-Path $badCache $media.archive.filename), 'corrupt archive')
    $mediaDestination = Join-Path $fixture 'media-output'
    Assert-Rejected { Publish-MediaTools -ManifestPath $mediaManifestPath -CachePath $badCache -OutputPath $mediaDestination -Offline } 'corrupt cached media archive'
    Assert-Check (-not (Test-Path -LiteralPath $mediaDestination)) 'Corrupt cache published a payload.'
    Write-Host 'PASS corrupt media cache cannot publish a payload'

    # Exercise the smoke policy with disposable files, not a real installation or registry.
    . (Join-Path $repo 'tests/scripts/WindowsRelease.Smoke.ps1')
    $smokeRoot = Join-Path $fixture 'smoke-policy'
    [void][IO.Directory]::CreateDirectory($smokeRoot)
    $fakeInstaller = Join-Path $smokeRoot 'Apollo-Setup-x64.exe'
    $fakeSums = Join-Path $smokeRoot 'SHA256SUMS.txt'
    [IO.File]::WriteAllText($fakeInstaller, 'installer fixture')
    $sum = (Get-ReleaseFileRecord $fakeInstaller).sha256
    [IO.File]::WriteAllText($fakeSums, "$sum  Apollo-Setup-x64.exe`n")
    $assets = @(@{ name = 'Apollo-Setup-x64.exe'; state = 'uploaded'; size = (Get-Item $fakeInstaller).Length },
        @{ name = 'SHA256SUMS.txt'; state = 'uploaded'; size = (Get-Item $fakeSums).Length })
    $releases = @(@{ tag_name = 'v0.6.0'; draft = $false; prerelease = $false; assets = $assets },
        @{ tag_name = 'v0.7.0'; draft = $false; prerelease = $false; assets = $assets },
        @{ tag_name = 'v0.8.0'; draft = $true; prerelease = $false; assets = $assets })
    $selected = Get-SmokePredecessor $releases '0.7.0'
    Assert-Check ($selected.tag_name -ceq 'v0.7.0') 'Current published version must exercise reinstall.'
    Assert-Check ((Get-SmokePredecessor $releases '0.7.0' -UpgradeOnly).tag_name -ceq 'v0.6.0') 'Upgrade must select an older published version.'
    Assert-Check ((Get-SmokePredecessor $releases '0.8.0' -UpgradeOnly).tag_name -ceq 'v0.7.0') 'Draft must not be a predecessor.'
    Assert-Rejected { Get-SmokePredecessor $releases '0.6.0' -UpgradeOnly } 'missing predecessor'
    $null = Assert-SmokePredecessorChecksum $smokeRoot $selected
    [IO.File]::WriteAllText($fakeInstaller, 'installer fixturE')
    Assert-Rejected { Assert-SmokePredecessorChecksum $smokeRoot $selected } 'corrupt predecessor'
    $releases[1].assets = @()
    Assert-Rejected { Get-SmokePredecessor $releases '0.7.0' } 'missing checksum on selected release must not silently fall back'

    $payloadRoot = Join-Path $smokeRoot 'payload'
    [void][IO.Directory]::CreateDirectory($payloadRoot)
    $payloadPath = Join-Path $payloadRoot 'Apollo.exe'
    [IO.File]::WriteAllText($payloadPath, 'payload fixture')
    $payload = [ordered]@{ 'Apollo.exe' = Get-ReleaseFileRecord $payloadPath }
    Assert-SmokePayload $payloadRoot $payload
    $sentinels = New-SmokeSentinels $payloadRoot
    Assert-SmokePayload $payloadRoot $payload -ExtraFiles @($sentinels.Keys)
    Assert-SmokeSentinels $payloadRoot $sentinels
    [IO.File]::WriteAllText((Join-Path $payloadRoot 'keep.txt'), 'changed user content')
    Assert-Rejected { Assert-SmokeSentinels $payloadRoot $sentinels } 'modified user sentinel'
    [IO.File]::WriteAllText($payloadPath, 'wrong payload')
    Assert-Rejected { Assert-SmokePayload $payloadRoot $payload -ExtraFiles @($sentinels.Keys) } 'wrong installed bytes'
    Assert-Rejected { Assert-SmokeCleanState @() @() $payloadRoot } 'existing installation directory'
    Assert-Check (Test-Path -LiteralPath $payloadPath) 'Clean-state rejection removed pre-existing files.'
    if ($IsWindows) {
        $hostExecutable = (Get-Process -Id $PID).Path
        Invoke-SmokeProcess $hostExecutable '-NoProfile -NonInteractive -Command "exit 0"' -Scratch $smokeRoot
        Assert-Rejected { Invoke-SmokeProcess $hostExecutable '-NoProfile -NonInteractive -Command "exit 17"' -Scratch $smokeRoot } 'failed installer process'
        $timedOut = $false
        try {
            Invoke-SmokeProcess $hostExecutable '-NoProfile -NonInteractive -Command "[Threading.ManualResetEvent]::new($false).WaitOne()"' -Scratch $smokeRoot -TimeoutMilliseconds 500
        } catch [TimeoutException] { $timedOut = $true }
        Assert-Check $timedOut 'Blocked child did not trigger the bounded timeout.'
    }
    Write-Host 'PASS predecessor policy, checksum, payload, sentinel and clean-state rejection; Windows process checks when available'

    $builtExecutable = Join-Path $repo 'target/x86_64-pc-windows-msvc/release/apollo.exe'
    if (-not $NativeArtifacts) {
        Write-Host 'SKIP native artifact fixtures: use -NativeArtifacts after just build-release on Windows.'
    } else {
        if (-not $IsWindows -or -not (Test-Path -LiteralPath $builtExecutable -PathType Leaf)) {
            throw 'Native artifact fixtures require a Windows release build. Run just build-release first.'
        }
        Assert-ApolloResourceVersion -Path $builtExecutable -Version $current.Version
        # Inspect the actual PE icon group, not a shell fallback icon. Loading as
        # a resource/data file cannot execute Apollo's entry point.
        if (-not ('ApolloReleaseFixture.NativeResources' -as [type])) {
            Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace ApolloReleaseFixture {
    public static class NativeResources {
        [DllImport("kernel32.dll", EntryPoint = "LoadLibraryExW", CharSet = CharSet.Unicode, ExactSpelling = true, SetLastError = true)]
        public static extern IntPtr LoadLibraryEx(string path, IntPtr file, uint flags);
        [DllImport("kernel32.dll", EntryPoint = "FindResourceW", ExactSpelling = true, SetLastError = true)]
        public static extern IntPtr FindResource(IntPtr module, IntPtr name, IntPtr type);
        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern uint SizeofResource(IntPtr module, IntPtr resource);
        [DllImport("kernel32.dll", SetLastError = true)]
        public static extern bool FreeLibrary(IntPtr module);
    }
}
'@
        }
        $resourceModule = [ApolloReleaseFixture.NativeResources]::LoadLibraryEx($builtExecutable, [IntPtr]::Zero, 0x22)
        Assert-Check ($resourceModule -ne [IntPtr]::Zero) 'Could not load the built executable as a resource file.'
        try {
            # Resource ID 1, RT_GROUP_ICON (14), as declared in assets/apollo.rc.
            $iconGroup = [ApolloReleaseFixture.NativeResources]::FindResource($resourceModule, [IntPtr]1, [IntPtr]14)
            Assert-Check ($iconGroup -ne [IntPtr]::Zero -and [ApolloReleaseFixture.NativeResources]::SizeofResource($resourceModule, $iconGroup) -gt 0) 'Apollo icon group is missing from the built PE.'
        } finally {
            $null = [ApolloReleaseFixture.NativeResources]::FreeLibrary($resourceModule)
        }
        Write-Host 'PASS built executable version, GUI subsystem and embedded icon group'
        $sourceRoot = Join-Path $fixture 'artifact-source'
        $payloadRoot = Join-Path $fixture 'artifact-payload'
        $artifactRoot = Join-Path $fixture 'artifact-output'
        foreach ($dir in @($sourceRoot, $payloadRoot, $artifactRoot, (Join-Path $sourceRoot 'distribution'))) {
            [void][IO.Directory]::CreateDirectory($dir)
        }
        foreach ($name in @($current.Manifest.ManifestPaths) + @('Cargo.lock','rust-toolchain.toml','LICENSE','THIRD_PARTY_NOTICES.md','distribution/media-tools.json')) {
            $destination = Join-Path $sourceRoot $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($destination))
            Copy-Item -LiteralPath (Join-Path $repo $name) -Destination $destination
        }
        Initialize-ReleaseFixtureRepository $sourceRoot
        $null = Invoke-RepositoryGit -ProjectRoot $sourceRoot -Arguments @('add','--all')
        $null = Invoke-RepositoryGit -ProjectRoot $sourceRoot -Arguments @('commit','--quiet','-m','fixture')
        $sha = (Invoke-RepositoryGit -ProjectRoot $sourceRoot -Arguments @('rev-parse','HEAD')).StdOut.Trim()
        foreach ($name in (Get-MediaToolPayloadPaths $media)) {
            $path = Join-Path $payloadRoot $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($path))
            if ($name -ceq 'licenses/ffmpeg/media-tools.json') { Copy-Item -LiteralPath $mediaManifestPath -Destination $path }
            else { [IO.File]::WriteAllText($path, "fixture bytes for $name") }
        }
        $sources = Get-WindowsPayloadSources -ProjectRoot $sourceRoot -ExecutablePath $builtExecutable -MediaToolsPath $payloadRoot -MediaManifest $media
        $zipPath = Join-Path $artifactRoot 'Apollo-windows-x64.zip'
        $installerPath = Join-Path $artifactRoot 'Apollo-Setup-x64.exe'
        [IO.File]::WriteAllText($installerPath, 'fixture installer bytes, not executable')
        New-WindowsReleaseZip -ZipPath $zipPath -PayloadSources $sources
        $payloadRecords = [ordered]@{}
        foreach ($name in $sources.Keys) { $payloadRecords[$name] = Get-ReleaseFileRecord $sources[$name] }
        $provenance = [ordered]@{
            schemaVersion = 1; candidateSha = $sha; version = $current.Version
            target = 'x86_64-pc-windows-msvc'; rustVersion = Get-ReleaseRustPin $sourceRoot; nsisVersion = '3.11'
            mediaArchive = [ordered]@{ filename = $media.archive.filename; url = $media.archive.url; sha256 = $media.archive.sha256; buildIdentity = $media.buildIdentity }
            assets = [ordered]@{}; payload = $payloadRecords
        }
        Write-ReleaseFixtureProvenance $artifactRoot $provenance
        $verify = { Assert-WindowsReleaseArtifacts -ProjectRoot $sourceRoot -ArtifactsDirectory $artifactRoot -ExpectedSha $sha -ExpectedVersion $current.Version }
        & $verify
        $otherVersion = if ($current.Version -ceq '0.0.0') { '0.0.1' } else { '0.0.0' }
        Assert-Rejected { Assert-ApolloResourceVersion -Path $builtExecutable -Version $otherVersion } 'incorrect resource version'
        $wrongExe = Join-Path $fixture 'apollo.exe'
        Copy-Item -LiteralPath $builtExecutable -Destination $wrongExe
        $bytes = [IO.File]::ReadAllBytes($wrongExe)
        $offset = [BitConverter]::ToInt32($bytes, 0x3c) + 4
        $bytes[$offset] = 0x4c; $bytes[$offset + 1] = 0x01
        [IO.File]::WriteAllBytes($wrongExe, $bytes)
        Assert-Rejected { Assert-ApolloResourceVersion -Path $wrongExe -Version $current.Version } 'incorrect PE architecture'
        Write-Host 'PASS artifact verification with a real executable and incorrect PE identity rejection'

        $compiler = $null
        try { $compiler = Resolve-NsisCompilerPath -ProjectRoot $repo -Value $null } catch { }
        if ($null -eq $compiler) { Write-Host 'SKIP staging failure fixture: install NSIS 3.11 first.' }
        else {
            $compilerVersion = & $compiler /VERSION
            Assert-Check ($LASTEXITCODE -eq 0 -and "$compilerVersion".Trim() -ceq 'v3.11') 'Staging failure fixture requires NSIS v3.11.'
            $before = @((Get-WindowsArtifactNames) | ForEach-Object { (Get-ReleaseFileRecord (Join-Path $artifactRoot $_)).sha256 }) -join ':'
            Assert-Rejected { Invoke-StageWindowsReleaseCli -Arguments @('--project',$repo,'--executable',$builtExecutable,'--output',$artifactRoot,'--makensis',$compiler,'--media-cache',$badCache,'--offline') } 'failed staging with corrupt cache'
            $after = @((Get-WindowsArtifactNames) | ForEach-Object { (Get-ReleaseFileRecord (Join-Path $artifactRoot $_)).sha256 }) -join ':'
            Assert-Check ($before -ceq $after) 'Failed staging modified the previous set.'
            & $verify
            Write-Host 'PASS failed staging preserved previous output'
        }
    }

}
finally {
    foreach ($name in $environment.Keys) { [Environment]::SetEnvironmentVariable($name, $environment[$name]) }
    if (Test-Path -LiteralPath $fixture) { Remove-Item -LiteralPath $fixture -Recurse -Force }
}
