param(
    [string]$BaseDownloadUrl = "https://github.com/lixiaotian1998/GlassView/releases/latest/download",
    [string]$ReleaseNotesZh = "• 液态玻璃质感沉浸看图与全格式支持（PNG/JPG/SVG/GIF/WebP/PSD/TGA/QOI/HEIC）\n• 矢量化非破坏性标注、中文 IME 文字、实时马赛克与可视化裁剪\n• 支持无 UAC 静默覆盖更新与透明度实时调节"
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

Write-Host "==================================================" -ForegroundColor Cyan
Write-Host " GlassView Release Pipeline v$version" -ForegroundColor Cyan
Write-Host "==================================================" -ForegroundColor Cyan

Write-Host "`n[1/5] Running unit & integration tests..."
cargo test
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[2/5] Building optimized release binary..."
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "`n[3/5] Enforcing target/ <= 1GB guardrail..."
pwsh -NoProfile -File .\scripts\check_target_size.ps1 -Prune
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$distDir = Join-Path $root 'dist'
New-Item -ItemType Directory -Force -Path $distDir | Out-Null

Write-Host "`n[4/5] Compiling Per-User Inno Setup overwrite installer..."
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

Write-Host "`n[5/5] Packaging portable edition & generating latest.json manifest..."
$portableStage = Join-Path $distDir "portable_stage"
Remove-Item $portableStage -Recurse -Force -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $portableStage | Out-Null
Copy-Item (Join-Path $root 'target\release\glassview.exe') (Join-Path $portableStage 'glassview.exe')
Set-Content -Path (Join-Path $portableStage '.portable') -Value "Portable mode enabled" -Encoding UTF8

$portableZip = Join-Path $distDir "GlassView-$version-win64-portable.zip"
Remove-Item $portableZip -Force -ErrorAction SilentlyContinue
Compress-Archive -Path "$portableStage\*" -DestinationPath $portableZip -CompressionLevel Optimal
Remove-Item $portableStage -Recurse -Force

$sha256 = (Get-FileHash -Path $installerPath -Algorithm SHA256).Hash.ToLowerInvariant()
$sizeBytes = (Get-Item $installerPath).Length
$pubDate = (Get-Date).ToUniversalTime().ToString("yyyy-MM-ddTHH:mm:ssZ")

$manifestObj = [ordered]@{
    version           = $version
    pub_date          = $pubDate
    min_windows_build = 18362
    notes_zh          = $ReleaseNotesZh
    installer         = [ordered]@{
        url        = "$BaseDownloadUrl/$installerName"
        mirrors    = @()
        sha256     = $sha256
        size_bytes = $sizeBytes
    }
}
$manifestPath = Join-Path $distDir 'latest.json'
$manifestObj | ConvertTo-Json -Depth 4 | Set-Content -Path $manifestPath -Encoding UTF8

Write-Host "`n==================================================" -ForegroundColor Green
Write-Host " Release Build Complete!" -ForegroundColor Green
Write-Host "==================================================" -ForegroundColor Green
Write-Host (" Installer : {0} ({1:N2} MB)" -f $installerPath, ($sizeBytes / 1MB))
Write-Host (" SHA-256   : {0}" -f $sha256)
Write-Host (" Portable  : {0} ({1:N2} MB)" -f $portableZip, ((Get-Item $portableZip).Length / 1MB))
Write-Host (" Manifest  : {0}" -f $manifestPath)
