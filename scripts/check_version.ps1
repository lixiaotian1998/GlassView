param(
    [string]$Tag = "",
    [string]$Version = "",
    [switch]$RequireTag,
    [switch]$RequireOnMain
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$cargoToml = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'), [Text.Encoding]::UTF8)
if ($cargoToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw "Failed to read package version from Cargo.toml"
}
$cargoVersion = $Matches[1]
$semverRegex = '^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?$'
if ($cargoVersion -notmatch $semverRegex) {
    throw "Cargo.toml version '$cargoVersion' is not valid SemVer"
}
$isPrerelease = $cargoVersion.Contains('-')

$cargoLock = [IO.File]::ReadAllText((Join-Path $root 'Cargo.lock'), [Text.Encoding]::UTF8)
$lockPattern = '(?ms)^\[\[package\]\]\s*\r?\nname = "glassview"\s*\r?\nversion = "([^"]+)"'
if ($cargoLock -notmatch $lockPattern) {
    throw "Failed to read glassview version from Cargo.lock"
}
$lockVersion = $Matches[1]
if ($lockVersion -ne $cargoVersion) {
    throw "Cargo.lock version $lockVersion does not match Cargo.toml version $cargoVersion"
}

if ($Version -and $Version -ne $cargoVersion) {
    throw "Requested version '$Version' does not match Cargo.toml version '$cargoVersion'"
}
if ($RequireTag) {
    if ([string]::IsNullOrWhiteSpace($Tag)) {
        throw "A release tag is required when -RequireTag is set"
    }
    $tagVersion = $Tag.TrimStart('v')
    if ($tagVersion -ne $cargoVersion) {
        throw "Tag '$Tag' does not match Cargo.toml version '$cargoVersion'"
    }
}
if ($Tag) {
    $tagVersion = $Tag.TrimStart('v')
    if ($tagVersion -ne $cargoVersion) {
        throw "Tag '$Tag' does not match Cargo.toml version '$cargoVersion'"
    }
}

$changelog = [IO.File]::ReadAllText((Join-Path $root 'CHANGELOG.md'), [Text.Encoding]::UTF8)
$escapedVer = [regex]::Escape($cargoVersion)
if ($changelog -notmatch ("(?m)^##\s+\[?" + $escapedVer + "\]?(\(|$|\s)")) {
    throw "CHANGELOG.md has no '## $cargoVersion' (or '## [$cargoVersion]') section"
}

if (-not $isPrerelease) {
    foreach ($doc in @('README.md', 'README.en.md')) {
        $path = Join-Path $root $doc
        $text = [IO.File]::ReadAllText($path, [Text.Encoding]::UTF8)
        $expectedUrl = "releases/download/v$cargoVersion/GlassViewSetup-$cargoVersion-x64.exe"
        if (-not $text.Contains($expectedUrl)) {
            throw "$doc is missing the pinned download URL for v$cargoVersion"
        }
    }
}

if ($RequireOnMain) {
    $sha = (& git rev-parse HEAD).Trim()
    & git merge-base --is-ancestor $sha origin/main
    if ($LASTEXITCODE -ne 0) {
        throw "Release commit $sha is not on origin/main; push main and the tag together"
    }
}

Write-Host "[version-check] PASS: Cargo.toml, Cargo.lock, CHANGELOG, README and tag all match v$cargoVersion"
