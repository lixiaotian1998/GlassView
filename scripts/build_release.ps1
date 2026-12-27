param(
    [string]$BaseDownloadUrl = "",
    [string]$ReleaseNotesZh = "",
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$env:PATH = "$env:USERPROFILE\.cargo\bin;${env:ProgramFiles(x86)}\Inno Setup 6;$env:LOCALAPPDATA\Programs\Inno Setup 6;$env:PATH"

# Read version from Cargo.toml
$cargoToml = Get-Content (Join-Path $root 'Cargo.toml') -Raw
if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $version = $Matches[1]
} else {
    throw "Failed to read package version from Cargo.toml"
}

if ([string]::IsNullOrWhiteSpace($BaseDownloadUrl)) {
    $BaseDownloadUrl = "https://github.com/lixiaotian1998/GlassView/releases/download/v$version"
}
$BaseDownloadUrl = $BaseDownloadUrl.TrimEnd('/')

function Get-VersionReleaseNotes {
    param([string]$Path, [string]$Version)
    if (-not (Test-Path $Path)) { return "" }
    $capture = $false
    $result = [System.Collections.Generic.List[string]]::new()
    foreach ($line in (Get-Content $Path)) {
        if ($line -match '^##\s+') {
            if ($capture) { break }
            if ($line -match '^##\s+\[?' + [regex]::Escape($Version) + '\]?(\s|$)') {
                $capture = $true
            }
            continue
        }
        if ($capture) {
            if ($line -match '^###\s+') {
                if ($result.Count -gt 0) { $result.Add('') }
                $result.Add($line.Trim())
            } elseif ($line.Trim().Length -gt 0) {
                $result.Add($line.TrimEnd())
            }
        }
    }
    return (($result -join "`n").Trim())
}

if ([string]::IsNullOrWhiteSpace($ReleaseNotesZh)) {
    $ReleaseNotesZh = Get-VersionReleaseNotes -Path (Join-Path $root 'CHANGELOG.md') -Version $version
}
if ([string]::IsNullOrWhiteSpace($ReleaseNotesZh)) {
    throw "No release notes found for $version in CHANGELOG.md (or pass -ReleaseNotesZh)."
}

Write-Host "==================================================" -ForegroundColor Cyan
Write-Host " GlassView Release Pipeline v$version" -ForegroundColor Cyan
Write-Host "==================================================" -ForegroundColor Cyan

Write-Host "`n[1/6] Checking formatting and Clippy gates..."
pwsh -NoProfile -File .\scripts\check_version.ps1
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$clippyArgs = @('clippy', '--all-targets', '--locked')
if ($Offline) { $clippyArgs += '--offline' }
$clippyArgs += @('--', '-D', 'warnings')
& cargo @clippyArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[2/6] Running unit & integration tests..."
$cargoArgs = @('test', '--locked')
if ($Offline) { $cargoArgs += '--offline' }
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[3/6] Building optimized release binary..."
$buildArgs = @('build', '--release', '--locked')
if ($Offline) { $buildArgs += '--offline' }
& cargo @buildArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[4/6] Enforcing target/ <= 1GB guardrail..."
pwsh -NoProfile -File .\scripts\check_target_size.ps1 -Prune
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$distDir = Join-Path $root 'dist'
New-Item -ItemType Directory -Force -Path $distDir | Out-Null

Write-Host "`n[5/6] Compiling Per-User Inno Setup overwrite installer..."
$iscc = Get-Command iscc -ErrorAction SilentlyContinue
if (-not $iscc) {
    throw "ISCC.exe (Inno Setup 6) not found in PATH."
}
& $iscc.Source "/DMyAppVersion=$version" (Join-Path $root 'installer\glassview.iss')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$installerName = "GlassViewSetup-$version-x64.exe"
$installerPath = Join-Path $distDir $installerName
if (-not (Test-Path $installerPath)) {
    throw "Expected installer not found at $installerPath"
}

Write-Host "`n[6/6] Packaging portable edition & generating latest.json manifest..."
$portableStage = Join-Path $distDir "portable_stage"
Remove-Item $portableStage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $portableStage | Out-Null
Copy-Item (Join-Path $root 'target\release\glassview.exe') (Join-Path $portableStage 'glassview.exe')
Set-Content -Path (Join-Path $portableStage '.portable') -Value "Portable mode enabled" -Encoding UTF8

$portableZip = Join-Path $distDir "GlassView-$version-win64-portable.zip"
$portableName = Split-Path -Leaf $portableZip
Remove-Item $portableZip -Force -ErrorAction SilentlyContinue
Compress-Archive -Path "$portableStage\*" -DestinationPath $portableZip -CompressionLevel Optimal
Remove-Item $portableStage -Recurse -Force

$sha256 = (Get-FileHash -Path $installerPath -Algorithm SHA256).Hash.ToLowerInvariant()
$sizeBytes = (Get-Item $installerPath).Length
$portableSha256 = (Get-FileHash -Path $portableZip -Algorithm SHA256).Hash.ToLowerInvariant()
$portableSizeBytes = (Get-Item $portableZip).Length
$pubDate = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")

$manifestObj = [ordered]@{
    version             = $version
    pub_date            = $pubDate
    min_windows_build   = 18362
    notes_zh            = $ReleaseNotesZh
    installer           = [ordered]@{
        url        = "$BaseDownloadUrl/$installerName"
        mirrors    = @()
        sha256     = $sha256
        size_bytes = $sizeBytes
    }
    portable_url        = "$BaseDownloadUrl/$portableName"
    portable_sha256     = $portableSha256
    portable_size_bytes = $portableSizeBytes
}
$manifestPath = Join-Path $distDir 'latest.json'
$manifestObj | ConvertTo-Json -Depth 4 | Set-Content -Path $manifestPath -Encoding UTF8

$releaseNotesPath = Join-Path $distDir 'RELEASE_NOTES.md'
Set-Content -Path $releaseNotesPath -Value ("# 琉璃看图 v{0}`n`n{1}" -f $version, $ReleaseNotesZh) -Encoding UTF8
$checksumsPath = Join-Path $distDir 'SHA256SUMS.txt'
@(
    "$sha256  $installerName"
    "$portableSha256  $portableName"
) | Set-Content -Path $checksumsPath -Encoding UTF8

Write-Host "`n==================================================" -ForegroundColor Green
Write-Host " Release Build Complete!" -ForegroundColor Green
Write-Host "==================================================" -ForegroundColor Green
Write-Host (" Installer : {0} ({1:N2} MB)" -f $installerPath, ($sizeBytes / 1MB))
Write-Host (" SHA-256   : {0}" -f $sha256)
Write-Host (" Portable  : {0} ({1:N2} MB)" -f $portableZip, ($portableSizeBytes / 1MB))
Write-Host (" Manifest  : {0}" -f $manifestPath)
Write-Host (" Notes     : {0}" -f $releaseNotesPath)
