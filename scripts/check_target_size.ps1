param(
    [double]$WarnMB = 850,
    [double]$LimitMB = 1024,
    [switch]$Prune
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$targetDir = Join-Path $root 'target'

if (-not (Test-Path $targetDir)) {
    Write-Host "[target-guard] target/ directory does not exist yet (0.00 MB)." -ForegroundColor Green
    exit 0
}

# Optional stale hash pruning: when Cargo.toml features change, Cargo keeps older hashed
# build/<crate>/<hash> folders forever. Keeping only the latest hash per crate reclaims 300-600MB!
if ($Prune) {
    $reclaimed = 0L
    foreach ($profile in @('debug', 'release')) {
        $buildRoot = Join-Path $targetDir "$profile\build"
        if (-not (Test-Path $buildRoot)) { continue }
        Get-ChildItem -Path $buildRoot -Directory -ErrorAction SilentlyContinue | ForEach-Object {
            $hashes = Get-ChildItem -Path $_.FullName -Directory -ErrorAction SilentlyContinue |
                      Sort-Object LastWriteTimeUtc -Descending
            if ($hashes.Count -gt 1) {
                $stale = $hashes | Select-Object -Skip 1
                foreach ($dir in $stale) {
                    $bytes = (Get-ChildItem -Path $dir.FullName -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
                    if ($bytes) { $reclaimed += $bytes }
                    Remove-Item -Path $dir.FullName -Recurse -Force -ErrorAction SilentlyContinue
                }
            }
        }
    }
    if ($reclaimed -gt 0) {
        Write-Host ("[target-guard] Pruned {0:N2} MB of stale duplicate crate hashes." -f ($reclaimed / 1MB)) -ForegroundColor Cyan
    }
}

$files = Get-ChildItem -Path $targetDir -Recurse -File -ErrorAction SilentlyContinue
$totalBytes = ($files | Measure-Object -Property Length -Sum).Sum
if (-not $totalBytes) { $totalBytes = 0 }
$totalMB = [math]::Round($totalBytes / 1MB, 2)

Write-Host "=================================================="
Write-Host " GlassView Rust target/ Size Budget Report"
Write-Host "=================================================="
Write-Host (" Total target/ size : {0:N2} MB  (Warn: {1} MB | Hard Limit: {2} MB)" -f $totalMB, $WarnMB, $LimitMB)

$subBreakdown = Get-ChildItem -Path $targetDir -Directory -ErrorAction SilentlyContinue | ForEach-Object {
    $subBytes = (Get-ChildItem -Path $_.FullName -Recurse -File -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum
    if (-not $subBytes) { $subBytes = 0 }
    [PSCustomObject]@{
        Directory = $_.Name
        SizeMB    = [math]::Round($subBytes / 1MB, 2)
    }
} | Sort-Object SizeMB -Descending

if ($subBreakdown) {
    Write-Host "`n Breakdown by subdirectory:"
    $subBreakdown | Format-Table -AutoSize
}

Write-Host " Top 10 largest files in target/:"
$files | Sort-Object Length -Descending | Select-Object -First 10 | ForEach-Object {
    [PSCustomObject]@{
        SizeMB = [math]::Round($_.Length / 1MB, 2)
        Path   = $_.FullName.Substring($targetDir.Length + 1)
    }
} | Format-Table -AutoSize

if ($totalMB -gt $LimitMB) {
    Write-Error ("[target-guard] FAILED: target/ size ({0:N2} MB) exceeded hard limit ({1} MB)!" -f $totalMB, $LimitMB)
    exit 1
} elseif ($totalMB -ge $WarnMB) {
    Write-Warning ("[target-guard] WARNING: target/ size ({0:N2} MB) is approaching limit ({1} MB)." -f $totalMB, $LimitMB)
    exit 0
} else {
    $remaining = [math]::Round($LimitMB - $totalMB, 2)
    Write-Host ("[target-guard] PASS: {0:N2} MB used, {1:N2} MB headroom remaining under 1GB." -f $totalMB, $remaining) -ForegroundColor Green
    exit 0
}
