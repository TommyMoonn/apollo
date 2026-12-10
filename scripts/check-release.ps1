#requires -Version 7.0

# Adapted from Archeion (GPL-3.0-only), commit 4b711fc2af4c70e321edd8b9072527c08c13fbf2.
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

. (Join-Path $PSScriptRoot 'Cli.Common.ps1')
. (Join-Path $PSScriptRoot 'Repository.Common.ps1')

function Assert-StableReleaseVersion {
    param([Parameter(Mandatory)][string]$Version)

    if ($Version -cnotmatch '\A(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\z') {
        throw "Version '$Version' must be a stable X.Y.Z version."
    }
    foreach ($part in $Version.Split('.')) {
        # VERSIONINFO stores each numeric component in a 16-bit unsigned field.
        [uint16]$number = 0
        if (-not [uint16]::TryParse($part, [ref]$number)) {
            throw "Version '$Version' exceeds the Windows resource component limit (65535)."
        }
    }
}

# Release metadata uses a deliberately restricted TOML shape. Do not resolve Cargo
# dependencies just to inspect a checkout or its historical first parent.
function Get-ReleaseManifestHeaders {
    param([string]$Content)

    # Multiline strings could masquerade as section headers in a line-oriented
    # reader. They are not part of Apollo's release-manifest convention.
    if ($Content.Contains('"""') -or $Content.Contains("'''")) {
        throw 'Multiline strings are not supported in release manifests.'
    }
    foreach ($header in [regex]::Matches($Content, '(?m)^[ \t]*(?<open>\[\[?)(?<name>[^\[\]\r\n]+)(?<close>\]\]?)[ \t]*(?:#[^\r\n]*)?\r?$')) {
        $raw = $header.Groups['name'].Value
        $normalized = $raw -replace '[ \t"'']', ''
        if ($normalized -cmatch '\A(?:package|workspace)(?:\.|\z)' -and
            ($raw -cne $normalized -or $header.Groups['open'].Length -ne 1 -or $header.Groups['close'].Length -ne 1)) {
            throw "Unsupported Cargo metadata table: $($header.Value.Trim())."
        }
        if ($normalized -cmatch '\A(?:package\.(?:name|version|workspace)|workspace\.(?:members|exclude)|workspace\.package\.version)(?:\.|\z)') {
            throw "Unsupported alternate Cargo release authority: $normalized."
        }
        [pscustomobject]@{ Name = $normalized; Match = $header }
    }
}

function Get-ReleaseManifestSection {
    param([string]$Content, [string]$Name, [switch]$Optional)

    $headers = @(Get-ReleaseManifestHeaders $Content)
    $sections = @($headers | Where-Object { $_.Name -ceq $Name })
    if ($sections.Count -eq 0 -and $Optional) { return $null }
    if ($sections.Count -ne 1) { throw "Cargo.toml must contain exactly one [$Name] section." }
    $header = $sections[0].Match
    $start = $header.Index + $header.Length
    $next = @($headers | Where-Object { $_.Match.Index -gt $header.Index } | Select-Object -First 1)
    $end = if ($next.Count) { $next[0].Match.Index } else { $Content.Length }
    return [pscustomobject]@{ Text = $Content.Substring($start, $end - $start); Index = $start }
}

function Get-ReleaseManifestString {
    param($Section, [string]$Key)

    $escaped = [regex]::Escape($Key)
    $keys = [regex]::Matches($Section.Text, "(?m)^[ \t]*(?:$escaped|`"$escaped`"|'$escaped')[ \t]*(?:\.|=)")
    $values = [regex]::Matches($Section.Text, ('(?m)^[ \t]*' + $escaped + '[ \t]*=[ \t]*"(?<value>[^"\\\r\n]+)"[ \t]*(?:#[^\r\n]*)?\r?$'))
    if ($keys.Count -ne 1 -or $values.Count -ne 1) {
        throw "Release metadata must contain exactly one string $Key in its section or lock entry."
    }
    $value = $values[0].Groups['value']
    return [pscustomobject]@{ Value = $value.Value; Index = $Section.Index + $value.Index; Length = $value.Length }
}

function ConvertFrom-CargoManifestPackageInfo {
    param([Parameter(Mandatory)][AllowEmptyString()][string]$Content)

    # Reject alternate encodings of release authority, rather than silently
    # treating a mixed manifest as the historical single-package layout.
    if ($Content -cmatch '(?m)^[ \t]*(?:package|workspace|"package"|"workspace"|''package''|''workspace'')[ \t]*(?:\.|=)' -or
        $Content -cmatch '(?m)^[ \t]*\[[ \t]*package[ \t]*\.[ \t]*version[ \t]*\]') {
        throw 'Unsupported dotted or inline Cargo release metadata.'
    }
    $package = Get-ReleaseManifestSection $Content 'package' -Optional
    $workspace = Get-ReleaseManifestSection $Content 'workspace' -Optional
    $workspacePackage = Get-ReleaseManifestSection $Content 'workspace.package' -Optional
    $workspaceTables = @(Get-ReleaseManifestHeaders $Content | Where-Object { $_.Name -cmatch '\Aworkspace(?:\.|\z)' })
    if ($null -ne $package -and $workspaceTables.Count -eq 0) {
        $name = Get-ReleaseManifestString $package 'name'
        $version = Get-ReleaseManifestString $package 'version'
        return [pscustomobject]@{
            Schema = 'package'; Name = $name.Value; Version = $version.Value
            VersionIndex = $version.Index; VersionLength = $version.Length; Members = @()
        }
    }
    if ($null -ne $package -or $null -eq $workspace -or $null -eq $workspacePackage) {
        throw 'Cargo.toml must use either a single package or a virtual workspace with [workspace.package].'
    }
    # Explicit members only. Globs, exclusions and implicit membership would
    # make read-only validation depend on Cargo's filesystem discovery.
    if ($workspace.Text -cmatch '(?m)^[ \t]*(?:exclude|package|"exclude"|"package"|''exclude''|''package'')[ \t]*(?:\.|=)') {
        throw 'Workspace release metadata requires explicit membership and a separate [workspace.package] section.'
    }
    $memberKeys = [regex]::Matches($workspace.Text, '(?m)^[ \t]*(?:members|"members"|''members'')[ \t]*(?:\.|=)')
    $memberArray = [regex]::Matches($workspace.Text, '(?m)^[ \t]*members[ \t]*=[ \t]*\[(?<items>[^\]]*)\][ \t]*(?:#[^\r\n]*)?\r?$')
    if ($memberKeys.Count -ne 1 -or $memberArray.Count -ne 1) { throw 'Workspace must contain exactly one explicit members array.' }
    $items = $memberArray[0].Groups['items'].Value -replace '(?m)#[^\r\n]*', ''
    if ($items -cnotmatch '\A\s*"[A-Za-z0-9_-]+(?:/[A-Za-z0-9_-]+)*"(?:\s*,\s*"[A-Za-z0-9_-]+(?:/[A-Za-z0-9_-]+)*")*\s*,?\s*\z') {
        throw 'Workspace members must be nonempty explicit relative directory paths.'
    }
    $members = @([regex]::Matches($items, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
    $seen = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    foreach ($member in $members) {
        if (-not $seen.Add($member)) { throw "Duplicate workspace member: $member." }
    }
    $version = Get-ReleaseManifestString $workspacePackage 'version'
    return [pscustomobject]@{
        Schema = 'workspace'; Name = 'apollo'; Version = $version.Value
        VersionIndex = $version.Index; VersionLength = $version.Length; Members = $members
    }
}

function Get-CargoManifestPackageInfo {
    param([Parameter(Mandatory)][string]$ManifestPath)

    return ConvertFrom-CargoManifestPackageInfo -Content ([IO.File]::ReadAllText($ManifestPath))
}

function Get-CargoWorkspaceMemberName {
    param([string]$Content, [string]$Path)

    $section = Get-ReleaseManifestSection $Content 'package'
    if (@(Get-ReleaseManifestHeaders $Content | Where-Object { $_.Name -cmatch '\Aworkspace(?:\.|\z)' }).Count -ne 0 -or
        $Content -cmatch '(?m)^[ \t]*\[[ \t]*package[ \t]*\.[ \t]*version[ \t]*\]' -or
        $section.Text -cmatch '(?m)^[ \t]*(?:workspace|"workspace"|''workspace'')[ \t]*(?:\.|=)') {
        throw "Workspace member '$Path' cannot declare another workspace or alternate version authority."
    }
    $name = (Get-ReleaseManifestString $section 'name').Value
    $versionKeys = [regex]::Matches($section.Text, '(?m)^[ \t]*(?:version|"version"|''version'')[ \t]*(?:\.|=)')
    $inheritance = [regex]::Matches($section.Text, '(?m)^[ \t]*version(?:[ \t]*\.[ \t]*workspace[ \t]*=[ \t]*true|[ \t]*=[ \t]*\{[ \t]*workspace[ \t]*=[ \t]*true[ \t]*\})[ \t]*(?:#[^\r\n]*)?\r?$')
    if ($versionKeys.Count -ne 1 -or $inheritance.Count -ne 1) {
        throw "Workspace member '$Path' must inherit its version from [workspace.package]."
    }
    if ($name -cnotmatch '\A[A-Za-z0-9_-]+\z') { throw "Invalid package name in '$Path'." }
    return $name
}

function Get-ReleaseManifestInfo {
    param([string]$ProjectRoot)

    $manifest = Get-CargoManifestPackageInfo (Join-Path $ProjectRoot 'Cargo.toml')
    $paths = [Collections.Generic.List[string]]::new()
    $paths.Add('Cargo.toml')
    $names = [Collections.Generic.HashSet[string]]::new([StringComparer]::OrdinalIgnoreCase)
    if ($manifest.Schema -ceq 'workspace') {
        foreach ($member in $manifest.Members) {
            $relative = "$member/Cargo.toml"
            $path = Join-Path $ProjectRoot $relative
            Assert-TransferUnlinked -Path $path
            $name = Get-CargoWorkspaceMemberName ([IO.File]::ReadAllText($path)) $relative
            if ($member.Split('/')[-1] -cne $name) { throw "Workspace member '$member' must match package name '$name'." }
            if (-not $names.Add($name)) { throw "Duplicate workspace package name: $name." }
            $paths.Add($relative)
        }
        if (-not ($names -ccontains 'apollo')) { throw 'Workspace must contain an inherited Apollo package named apollo.' }
    }
    else {
        if ($manifest.Name -cne 'apollo') { throw "Cargo.toml package name must be 'apollo', found '$($manifest.Name)'." }
        [void]$names.Add($manifest.Name)
    }
    $manifest | Add-Member -NotePropertyName ManifestPaths -NotePropertyValue ($paths.ToArray())
    $manifest | Add-Member -NotePropertyName PackageNames -NotePropertyValue ([string[]]@($names))
    return $manifest
}

function Get-CargoLockPackages {
    param([string]$Content)

    $blocks = [regex]::Matches($Content, '(?ms)^[ \t]*\[\[package\]\][ \t]*\r?\n(?<body>.*?)(?=^[ \t]*\[\[package\]\]|\z)')
    if ($blocks.Count -eq 0) { throw 'Cargo.lock has no package entries.' }
    $identities = [Collections.Generic.HashSet[string]]::new([StringComparer]::Ordinal)
    foreach ($block in $blocks) {
        $body = $block.Groups['body']
        $section = [pscustomobject]@{ Text = $body.Value; Index = $body.Index }
        $name = Get-ReleaseManifestString $section 'name'
        $version = Get-ReleaseManifestString $section 'version'
        $source = $null
        if ($body.Value -cmatch '(?m)^[ \t]*(?:source|"source"|''source'')[ \t]*(?:\.|=)') {
            $source = (Get-ReleaseManifestString $section 'source').Value
        }
        if (-not $identities.Add("$($name.Value) $($version.Value) $source")) {
            throw "Duplicate Cargo.lock package identity: $($name.Value) $($version.Value)."
        }
        [pscustomobject]@{
            Name = $name.Value; Version = $version.Value; Source = $source
            VersionIndex = $version.Index; VersionLength = $version.Length
        }
    }
}

function Get-ReleaseLockPackages {
    param([string]$LockPath, $Manifest)

    $packages = @(Get-CargoLockPackages ([IO.File]::ReadAllText($LockPath)))
    $local = @($packages | Where-Object { $null -eq $_.Source })
    foreach ($name in $Manifest.PackageNames) {
        $entries = @($local | Where-Object { $_.Name -ceq $name })
        if ($entries.Count -ne 1 -or $entries[0].Version -cne $Manifest.Version) {
            throw "Cargo.lock must contain exactly one source-less '$name' package at version '$($Manifest.Version)'."
        }
    }
    if ($Manifest.Schema -ceq 'workspace') {
        foreach ($entry in $local) {
            if ($entry.Name -cnotin $Manifest.PackageNames) {
                throw "Cargo.lock contains an undeclared local package: '$($entry.Name)'."
            }
        }
    }
    return $local | Where-Object { $_.Name -cin $Manifest.PackageNames }
}

function Get-EffectiveReleaseTag {
    param(
        [AllowNull()]
        $ExplicitTag
    )

    $tagPrefix = 'refs/tags/'
    $isTagRef = $env:GITHUB_REF_TYPE -ceq 'tag' -or (
        -not [string]::IsNullOrWhiteSpace($env:GITHUB_REF) -and
        $env:GITHUB_REF.StartsWith($tagPrefix, [System.StringComparison]::Ordinal)
    )

    $workflowTag = $null
    if ($isTagRef) {
        $refTag = if ($env:GITHUB_REF -and $env:GITHUB_REF.StartsWith($tagPrefix, [System.StringComparison]::Ordinal)) {
            $env:GITHUB_REF.Substring($tagPrefix.Length)
        }
        $workflowTag = if ($env:GITHUB_REF_NAME) { $env:GITHUB_REF_NAME } else { $refTag }
        if ([string]::IsNullOrWhiteSpace($workflowTag)) {
            throw 'GitHub tag context is missing the tag name.'
        }
        if ($refTag -and $refTag -cne $workflowTag) {
            throw 'GitHub tag name and ref disagree.'
        }
    }

    if ($null -ne $ExplicitTag) {
        $explicitTagText = [string]$ExplicitTag
        if ([string]::IsNullOrWhiteSpace($explicitTagText)) {
            throw 'Supplied release tag cannot be empty.'
        }
        if ($null -ne $workflowTag -and $explicitTagText -cne $workflowTag) {
            throw "Supplied release tag '$explicitTagText' does not match GitHub tag '$workflowTag'."
        }
        return $explicitTagText
    }

    return $workflowTag
}

function Get-ReleaseChangelogDate {
    param(
        [Parameter(Mandatory)][string]$ChangelogPath,
        [Parameter(Mandatory)][string]$Version
    )

    $content = [System.IO.File]::ReadAllText($ChangelogPath)
    $escapedVersion = [regex]::Escape($Version)
    $headings = [regex]::Matches($content, "(?m)^##[ \t]+\[$escapedVersion\][^\r\n]*")
    if ($headings.Count -ne 1) {
        throw "CHANGELOG.md must contain exactly one [$Version] release heading."
    }
    $heading = [regex]::Match($headings[0].Value, "\A##[ \t]+\[$escapedVersion\][ \t]+-[ \t]+(?<date>[0-9]{4}-[0-9]{2}-[0-9]{2})[ \t]*\z")
    [datetime]$releaseDate = [datetime]::MinValue
    if (-not $heading.Success -or -not [datetime]::TryParseExact(
        $heading.Groups['date'].Value, 'yyyy-MM-dd',
        [System.Globalization.CultureInfo]::InvariantCulture,
        [System.Globalization.DateTimeStyles]::None, [ref]$releaseDate
    )) {
        throw "CHANGELOG.md requires a valid yyyy-MM-dd release date for [$Version]."
    }

    $links = [regex]::Matches($content, "(?m)^[ \t]*\[$escapedVersion\]:[^\r\n]*")
    if ($links.Count -ne 1) {
        throw "CHANGELOG.md must contain exactly one [$Version] comparison link."
    }
    $comparison = [regex]::Match($links[0].Value, "\A[ \t]*\[$escapedVersion\]:[ \t]+https://github\.com/TommyMoonn/apollo/compare/v(?<previous>[0-9]+\.[0-9]+\.[0-9]+)\.\.\.v$escapedVersion[ \t]*\z")
    if (-not $comparison.Success) {
        throw "CHANGELOG.md [$Version] comparison link must target exactly v$Version in Apollo."
    }
    Assert-StableReleaseVersion -Version $comparison.Groups['previous'].Value
    return $heading.Groups['date'].Value
}

function Read-ReleaseNote {
    param(
        [Parameter(Mandatory)][string]$ProjectRoot,
        [Parameter(Mandatory)][string]$Version
    )

    Assert-StableReleaseVersion -Version $Version
    $date = Get-ReleaseChangelogDate -ChangelogPath (Join-Path $ProjectRoot 'CHANGELOG.md') -Version $Version
    $path = Join-Path $ProjectRoot "release-notes/v$Version.md"
    $body = [System.Text.UTF8Encoding]::new($false, $true).GetString([System.IO.File]::ReadAllBytes($path))
    if ($body -match '\{\{[^}]+\}\}|\bv?X\.[XY]\.[XZ]\b') {
        throw "Release note v$Version contains an unfilled placeholder."
    }
    # The body is published verbatim; section extraction is only for validation.
    $headings = [regex]::Matches($body, '(?m)^#{1,2}[ \t]+[^\r\n]*')
    if ($headings.Count -ne 2 -or $headings[0].Value.TrimEnd() -cne '## Downloads' -or
        $headings[1].Value.TrimEnd() -cne '## Changes' -or $headings[0].Index -ne 0) {
        throw "Release note v$Version must contain Downloads followed by Changes, without an extra header."
    }
    $downloadsStart = $headings[0].Index + $headings[0].Length
    $downloads = $body.Substring($downloadsStart, $headings[1].Index - $downloadsStart)
    $lines = @($downloads -split '\r?\n' | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    $assetUrls = @('Apollo-Setup-x64.exe', 'Apollo-windows-x64.zip') | ForEach-Object {
        "https://github.com/TommyMoonn/apollo/releases/download/v$Version/$_"
    }
    $expected = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($url in $assetUrls) { [void]$expected.Add($url) }
    foreach ($line in $lines) {
        $link = [regex]::Match($line, '\A[-*][ \t]+\[[^\]\r\n]+\]\((?<url>[^\s()]+)\)[ \t]*\z')
        if (-not $link.Success -or -not $expected.Remove($link.Groups['url'].Value)) {
            throw "Release note v$Version contains an invalid or duplicate download link."
        }
    }
    if ($expected.Count -ne 0) {
        throw "Release note v$Version must link to both version-specific Windows assets."
    }
    $changes = $body.Substring($headings[1].Index + $headings[1].Length)
    if ($changes -cnotmatch '(?m)^[-*][ \t]+\S[^\r\n]*') {
        throw "Release note v$Version must contain at least one user-facing change."
    }
    # Also reject conflicting Apollo release download URLs elsewhere in the body.
    foreach ($match in [regex]::Matches($changes, 'https://github\.com/TommyMoonn/apollo/releases/download/[^\s)>]+')) {
        if ($match.Value -cnotin $assetUrls) {
            throw "Release note v$Version contains a mismatched download destination."
        }
    }
    return [pscustomobject]@{ Version = $Version; Date = $Date; Path = $path; Body = $body }
}

function Invoke-ReleaseValidation {
    param(
        [Parameter(Mandatory)]
        [string]$ProjectRoot,

        [AllowNull()]
        $Tag,

        [switch]$ReleaseChangelog,
        [switch]$RequireChangelog
    )

    $resolvedRoot = Resolve-RepositoryRoot -Path $ProjectRoot
    $lockPath = Join-Path $resolvedRoot 'Cargo.lock'
    $manifest = Get-ReleaseManifestInfo -ProjectRoot $resolvedRoot
    Assert-StableReleaseVersion -Version $manifest.Version
    $null = Get-ReleaseLockPackages -LockPath $lockPath -Manifest $manifest

    $effectiveTag = Get-EffectiveReleaseTag -ExplicitTag $Tag
    if ($null -ne $effectiveTag) {
        $expectedTag = "v$($manifest.Version)"
        if ($effectiveTag -cne $expectedTag) {
            throw "Release tag '$effectiveTag' does not match package version '$($manifest.Version)'; expected '$expectedTag'."
        }
    }

    $note = $null
    if ($RequireChangelog -or $ReleaseChangelog) {
        if ($RequireChangelog -and $null -eq $effectiveTag) {
            throw '--require-changelog requires an explicit or inherited release tag.'
        }
        if ($RequireChangelog) {
            $note = Read-ReleaseNote -ProjectRoot $resolvedRoot -Version $manifest.Version
        }
        else {
            $null = Get-ReleaseChangelogDate -ChangelogPath (Join-Path $resolvedRoot 'CHANGELOG.md') -Version $manifest.Version
        }
    }

    return [pscustomobject]@{
        PackageName = $manifest.Name
        Manifest = $manifest
        Version = $manifest.Version
        Tag = $effectiveTag
        Note = $note
    }
}

function Invoke-CheckReleaseCli {
    param(
        [Parameter(Mandatory)]
        [AllowEmptyCollection()]
        [object[]]$Arguments
    )

    $cli = ConvertFrom-CliArguments -Arguments $Arguments -OptionSpecs @{
        project = @{ Aliases = @('-p', '-ProjectRoot'); Default = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path }
        tag = @{ Aliases = @('-t', '-Tag') }
        'release-changelog' = @{ Kind = 'Switch'; Aliases = @('-ReleaseChangelog') }
        'require-changelog' = @{ Kind = 'Switch'; Aliases = @('-RequireChangelogEntry') }
    }

    if ($cli['help']) {
        Write-CliHelp @'
Usage: .\scripts\check-release.ps1 [options]

Options:
  -p, --project <path>          Project root to validate.
  -t, --tag <tag>               Require an exact v<version> release tag.
  --require-changelog           Require an exact tag, changelog and canonical release note.
  --release-changelog           Legacy: check only the dated heading and comparison link.
  -h, --help                    Show this help.

When GITHUB_REF_TYPE=tag, GITHUB_REF_NAME is used as the tag if --tag is omitted.
'@
        return
    }

    $validationArgs = @{
        ProjectRoot = [string]$cli['project']
        Tag = $cli['tag']
        ReleaseChangelog = [bool]$cli['release-changelog']
        RequireChangelog = [bool]$cli['require-changelog']
    }
    $result = Invoke-ReleaseValidation @validationArgs

    Write-CliHeading 'Release validation'
    Write-CliSuccess "Release metadata valid for $($result.PackageName) $($result.Version)."
    if ($result.Note) { Write-CliDetail -Label 'Release note' -Value $result.Note.Path }
}

if ($MyInvocation.InvocationName -ne '.') {
    Invoke-CheckReleaseCli -Arguments $args
}
