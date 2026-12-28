param(
    [string]$BaseDownloadUrl = "",
    [string]$ReleaseNotesZh = "",
    [switch]$Offline,
    [switch]$RequireSignature
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root
$env:PATH = "$env:USERPROFILE\.cargo\bin;${env:ProgramFiles(x86)}\Inno Setup 6;$env:LOCALAPPDATA\Programs\Inno Setup 6;$env:PATH"
$psExe = if (Get-Command pwsh -ErrorAction SilentlyContinue) { 'pwsh' } else { 'powershell' }

# Read version from Cargo.toml
$cargoToml = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'), [Text.Encoding]::UTF8)
if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
    $version = $Matches[1]
} else {
    throw "Failed to read package version from Cargo.toml"
}

if ([string]::IsNullOrWhiteSpace($BaseDownloadUrl)) {
    $BaseDownloadUrl = "https://github.com/lixiaotian1998/GlassView/releases/download/v$version"
}
$BaseDownloadUrl = $BaseDownloadUrl.TrimEnd('/')

function Parse-ChangelogVersions {
    param([string]$Path, [int]$Limit = 12)
    $list = [System.Collections.Generic.List[object]]::new()
    if (-not (Test-Path $Path)) { return $list }
    $curVer = $null
    $curDate = ""
    $lines = [System.Collections.Generic.List[string]]::new()

    $flush = {
        if ($null -ne $curVer -and $list.Count -lt $Limit) {
            $body = (($lines -join "`n").Trim())
            $list.Add([ordered]@{
                version = $curVer
                date    = $curDate
                notes   = $body
            })
        }
    }

    foreach ($line in [IO.File]::ReadAllLines($Path, [Text.Encoding]::UTF8)) {
        if ($line -match '^##\s+\[?([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)\]?(?:\([^\)]*\))?(?:\s*[-–—·]\s*(.+))?$') {
            & $flush
            $curVer = $Matches[1]
            $curDate = if ($Matches[2]) { $Matches[2].Trim() } else { "" }
            $lines.Clear()
            continue
        }
        if ($null -ne $curVer) {
            $lines.Add($line.TrimEnd())
        }
    }
    & $flush
    return $list
}

$allChangelog = Parse-ChangelogVersions -Path (Join-Path $root 'CHANGELOG.md') -Limit 16
if ([string]::IsNullOrWhiteSpace($ReleaseNotesZh)) {
    $matched = $allChangelog | Where-Object { $_.version -eq $version } | Select-Object -First 1
    if ($matched) { $ReleaseNotesZh = $matched.notes }
}
if ([string]::IsNullOrWhiteSpace($ReleaseNotesZh)) {
    throw "No release notes found for $version in CHANGELOG.md (or pass -ReleaseNotesZh)."
}

Write-Host "==================================================" -ForegroundColor Cyan
Write-Host " GlassView Release Pipeline v$version" -ForegroundColor Cyan
Write-Host "==================================================" -ForegroundColor Cyan

Write-Host "`n[1/7] Checking version metadata, formatting and Clippy gates..."
& $psExe -NoProfile -ExecutionPolicy Bypass -File .\scripts\check_version.ps1
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
& cargo fmt --all -- --check
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
$clippyArgs = @('clippy', '--all-targets', '--locked')
if ($Offline) { $clippyArgs += '--offline' }
$clippyArgs += @('--', '-D', 'warnings')
& cargo @clippyArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[2/7] Running unit & integration tests..."
$cargoArgs = @('test', '--locked')
if ($Offline) { $cargoArgs += '--offline' }
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[3/7] Building optimized release binary..."
$buildArgs = @('build', '--bin', 'glassview', '--release', '--locked')
if ($Offline) { $buildArgs += '--offline' }
& cargo @buildArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[4/7] Enforcing target/ <= 1GB guardrail..."
& $psExe -NoProfile -ExecutionPolicy Bypass -File .\scripts\check_target_size.ps1 -Prune
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$distDir = Join-Path $root 'dist'
New-Item -ItemType Directory -Force -Path $distDir | Out-Null

Write-Host "`n[5/7] Building the single-window Liquid Glass installer..."
$uiStage = Join-Path $root 'target\installer-ui\build'
New-Item -Type Directory -Force -Path $uiStage | Out-Null
$iscc = Get-Command iscc -ErrorAction SilentlyContinue
if (-not $iscc) {
    throw "ISCC.exe (Inno Setup 6) not found in PATH."
}
& $iscc.Source "/O$uiStage" "/DMyAppVersion=$version" (Join-Path $root 'installer\glassview.iss')
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$installerName = "GlassViewSetup-$version-x64.exe"
$installerPath = Join-Path $distDir $installerName
$engine = Join-Path $uiStage 'GlassViewEngine.exe'
& $psExe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'scripts\build_installer_ui.ps1') -OutputDir $uiStage -EnginePath $engine -Version $version
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Copy-Item -LiteralPath (Join-Path $uiStage 'InstallerUi.exe') -Destination $installerPath -Force
if (-not (Test-Path $installerPath)) {
    throw "Expected installer not found at $installerPath"
}

Write-Host "`n[6/7] Packaging portable edition & split release-notes.zh-CN.json..."
$portableStage = Join-Path $distDir "portable_stage"
Remove-Item $portableStage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $portableStage | Out-Null
Copy-Item (Join-Path $root 'target\release\glassview.exe') (Join-Path $portableStage 'glassview.exe')
[IO.File]::WriteAllText((Join-Path $portableStage '.portable'), "Portable mode enabled`n", [Text.UTF8Encoding]::new($false))

$portableZip = Join-Path $distDir "GlassView-$version-win64-portable.zip"
$portableName = Split-Path -Leaf $portableZip
Remove-Item $portableZip -Force -ErrorAction SilentlyContinue
Compress-Archive -Path "$portableStage\*" -DestinationPath $portableZip -CompressionLevel Optimal
Remove-Item $portableStage -Recurse -Force

$notesPayloadObj = [ordered]@{
    version  = $version
    locale   = "zh-CN"
    releases = @($allChangelog)
}
$notesPayloadJson = ($notesPayloadObj | ConvertTo-Json -Depth 6 -Compress)
$notesPayloadTmp = Join-Path $distDir 'release-notes.zh-CN.payload.tmp'
[IO.File]::WriteAllText($notesPayloadTmp, $notesPayloadJson, [Text.UTF8Encoding]::new($false))

Write-Host "`n[7/7] Signing artifacts (when configured) & generating v1/v2 manifests..."
$installerSig = ""
$portableSig = ""
$notesSig = ""
$hasSigningKey = -not [string]::IsNullOrWhiteSpace($env:GLASSVIEW_SIGNING_PRIVATE_KEY)
if ($RequireSignature -and -not $hasSigningKey) {
    throw "GLASSVIEW_SIGNING_PRIVATE_KEY is required when -RequireSignature is set."
}
if ($hasSigningKey) {
    $signerBuild = @('build', '--bin', 'glassview-signer', '--release', '--locked')
    if ($Offline) { $signerBuild += '--offline' }
    & cargo @signerBuild
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $signer = Join-Path $root 'target\release\glassview-signer.exe'
    $derivedPub = (& $signer pubkey).Trim()
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if (-not [string]::IsNullOrWhiteSpace($env:GLASSVIEW_UPDATE_PUBLIC_KEY)) {
        if ($env:GLASSVIEW_UPDATE_PUBLIC_KEY.Trim() -ne $derivedPub) {
            throw "GLASSVIEW_UPDATE_PUBLIC_KEY does not match GLASSVIEW_SIGNING_PRIVATE_KEY!"
        }
    }
    $installerSig = (& $signer sign --version $version --kind installer --json-b64 $installerPath).Trim()
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $portableSig = (& $signer sign --version $version --kind portable --json-b64 $portableZip).Trim()
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $notesSig = (& $signer sign --version $version --kind notes --json-b64 $notesPayloadTmp).Trim()
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    # Acceptance self-check: verify every signed artifact right away.
    & $signer verify --pubkey $derivedPub --version $version --kind installer $installerPath $installerSig
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $signer verify --pubkey $derivedPub --version $version --kind portable $portableZip $portableSig
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    & $signer verify --pubkey $derivedPub --version $version --kind notes $notesPayloadTmp $notesSig
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Remove-Item "$notesPayloadTmp.sig" -Force -ErrorAction SilentlyContinue
}
Remove-Item $notesPayloadTmp -Force -ErrorAction SilentlyContinue

$splitNotesObj = [ordered]@{
    releaseNotes = $notesPayloadJson
    signature    = $notesSig
}
$splitNotesName = 'release-notes.zh-CN.json'
$splitNotesPath = Join-Path $distDir $splitNotesName
[IO.File]::WriteAllText($splitNotesPath, ($splitNotesObj | ConvertTo-Json -Depth 4), [Text.UTF8Encoding]::new($false))

$sha256 = (Get-FileHash -Path $installerPath -Algorithm SHA256).Hash.ToLowerInvariant()
$sizeBytes = (Get-Item $installerPath).Length
$portableSha256 = (Get-FileHash -Path $portableZip -Algorithm SHA256).Hash.ToLowerInvariant()
$portableSizeBytes = (Get-Item $portableZip).Length
$notesSha256 = (Get-FileHash -Path $splitNotesPath -Algorithm SHA256).Hash.ToLowerInvariant()
$pubDate = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")

$installerBlock = [ordered]@{
    url        = "$BaseDownloadUrl/$installerName"
    mirrors    = @()
    sha256     = $sha256
    size_bytes = $sizeBytes
    signature  = $installerSig
}

# v1 manifest (backwards-compatible with older clients)
$manifestObj = [ordered]@{
    version             = $version
    pub_date            = $pubDate
    min_windows_build   = 18362
    notes_zh            = $ReleaseNotesZh
    notes_base_url      = $BaseDownloadUrl
    notes               = @('zh-CN')
    installer           = $installerBlock
    portable_url        = "$BaseDownloadUrl/$portableName"
    portable_sha256     = $portableSha256
    portable_size_bytes = $portableSizeBytes
    portable_signature  = $portableSig
}
$manifestPath = Join-Path $distDir 'latest.json'
[IO.File]::WriteAllText($manifestPath, ($manifestObj | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))

# v2 split manifest (compact check payload, references split release-notes.<locale>.json)
$manifestV2Obj = [ordered]@{
    version             = $version
    pub_date            = $pubDate
    min_windows_build   = 18362
    notes_base_url      = $BaseDownloadUrl
    notes               = @('zh-CN')
    installer           = $installerBlock
    portable_url        = "$BaseDownloadUrl/$portableName"
    portable_sha256     = $portableSha256
    portable_size_bytes = $portableSizeBytes
    portable_signature  = $portableSig
}
$manifestV2Path = Join-Path $distDir 'latest-v2.json'
[IO.File]::WriteAllText($manifestV2Path, ($manifestV2Obj | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))

$releaseNotesPath = Join-Path $distDir 'RELEASE_NOTES.md'
[IO.File]::WriteAllText($releaseNotesPath, ("# 琉璃看图 v{0}`n`n{1}`n" -f $version, $ReleaseNotesZh), [Text.UTF8Encoding]::new($false))
$checksumsPath = Join-Path $distDir 'SHA256SUMS.txt'
$checksumsText = (@(
    "$sha256  $installerName"
    "$portableSha256  $portableName"
    "$notesSha256  $splitNotesName"
) -join "`n") + "`n"
[IO.File]::WriteAllText($checksumsPath, $checksumsText, [Text.UTF8Encoding]::new($false))

Write-Host "`n==================================================" -ForegroundColor Green
Write-Host " Release Build Complete!" -ForegroundColor Green
Write-Host "==================================================" -ForegroundColor Green
Write-Host (" Installer  : {0} ({1:N2} MB)" -f $installerPath, ($sizeBytes / 1MB))
Write-Host (" SHA-256    : {0}" -f $sha256)
Write-Host (" Signed     : {0}" -f ($(if ($hasSigningKey) { "Ed25519 Minisign OK" } else { "Unsigned (set GLASSVIEW_SIGNING_PRIVATE_KEY to sign)" })))
Write-Host (" Portable   : {0} ({1:N2} MB)" -f $portableZip, ($portableSizeBytes / 1MB))
Write-Host (" Manifests  : {0}, {1}" -f $manifestPath, $manifestV2Path)
Write-Host (" Notes JSON : {0}" -f $splitNotesPath)
