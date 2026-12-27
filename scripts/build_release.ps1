param(
    [string]$BaseDownloadUrl = "https://github.com/lixiaotian1998/GlassView/releases/latest/download",
    [string]$ReleaseNotesZh = "• 像素网格：800% 及以上自动显示 1px 像素边界细线，随底图明暗自适应`n• 画布取色吸管（K）：7×7 像素放大镜 + 坐标 + #RRGGBB/RGBA，左键复制色值`n• 大图异步解码与「正在解码…」流光加载胶囊；相邻图片后台预解码，切图几乎秒开`n• 文件夹多维排序（名称自然序 / 修改时间 / 文件大小 + 升降序）`n• F11 无边框全屏与 F5 幻灯片放映（Space 暂停，遇弹窗 / 编辑 / 对比自动暂停）`n• 双图对比：V 卷帘对比下一张（可拖分割线，X 交换 A/B）、并排同步缩放与平移`n• Ctrl+P 调用 Windows 原生打印，等比居中输出当前成品`n• 稳定性修复：全屏拖拽、幻灯片对话框暂停、吸管与弹层互斥、异尺寸卷帘对比、打印边距偏移等"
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
