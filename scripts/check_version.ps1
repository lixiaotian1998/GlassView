param(
    [string]$Tag = "",
    [string]$Version = "",
    [switch]$RequireTag
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$cargoToml = Get-Content (Join-Path $root 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') {
    throw "Failed to read package version from Cargo.toml"
}
$cargoVersion = $Matches[1]

$cargoLock = Get-Content (Join-Path $root 'Cargo.lock') -Raw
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

$changelog = Get-Content (Join-Path $root 'CHANGELOG.md') -Raw
if ($changelog -notmatch ('(?m)^##\s+\[?' + [regex]::Escape($cargoVersion) + '\]?(\s|$)')) {
    throw "CHANGELOG.md has no '## $cargoVersion' section"
}

foreach ($doc in @('README.md', 'README.en.md')) {
    $path = Join-Path $root $doc
    $text = Get-Content $path -Raw
    $expectedUrl = "releases/download/v$cargoVersion/GlassViewSetup-$cargoVersion-x64.exe"
    if (-not $text.Contains($expectedUrl)) {
        throw "$doc is missing the pinned download URL for v$cargoVersion"
    }
}

Write-Host "[version-check] PASS: Cargo.toml, Cargo.lock, CHANGELOG, README and tag all match v$cargoVersion"
