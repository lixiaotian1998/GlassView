<#
.SYNOPSIS
Atomically updates `beta.json` or `beta-v2.json` on the latest stable GitHub Release
when publishing a prerelease (Argus `publish-beta.mjs` equivalent).
#>
param(
    [Parameter(Mandatory)][string]$ManifestPath,
    [ValidateSet('beta.json', 'beta-v2.json')][string]$AssetName = 'beta.json',
    [string]$Repository = $env:GITHUB_REPOSITORY,
    [string]$Token = $env:GH_TOKEN
)
$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($Repository) -or [string]::IsNullOrWhiteSpace($Token)) {
    throw "GITHUB_REPOSITORY and GH_TOKEN are required"
}
if (-not (Test-Path -LiteralPath $ManifestPath)) {
    throw "Manifest file not found: $ManifestPath"
}

function Compare-SemVer {
    param([string]$Left, [string]$Right)
    $a = $Left.Trim().TrimStart('v', 'V') -replace '\+.*$', ''
    $b = $Right.Trim().TrimStart('v', 'V') -replace '\+.*$', ''
    $aParts = $a.Split('-', 2); $bParts = $b.Split('-', 2)
    $aCore = $aParts[0].Split('.'); $bCore = $bParts[0].Split('.')
    for ($i = 0; $i -lt 3; $i++) {
        $av = [int64]$aCore[$i]; $bv = [int64]$bCore[$i]
        if ($av -ne $bv) { return $(if ($av -gt $bv) { 1 } else { -1 }) }
    }
    $aPre = if ($aParts.Count -gt 1) { $aParts[1] } else { '' }
    $bPre = if ($bParts.Count -gt 1) { $bParts[1] } else { '' }
    if ($aPre -eq '' -and $bPre -eq '') { return 0 }
    if ($aPre -eq '') { return 1 }
    if ($bPre -eq '') { return -1 }
    $aSegs = $aPre.Split('.'); $bSegs = $bPre.Split('.')
    $max = [Math]::Max($aSegs.Count, $bSegs.Count)
    for ($i = 0; $i -lt $max; $i++) {
        if ($i -ge $aSegs.Count) { return -1 }
        if ($i -ge $bSegs.Count) { return 1 }
        $an = 0L; $bn = 0L
        $aIsNum = [int64]::TryParse($aSegs[$i], [ref]$an)
        $bIsNum = [int64]::TryParse($bSegs[$i], [ref]$bn)
        if ($aIsNum -and $bIsNum) {
            if ($an -ne $bn) { return $(if ($an -gt $bn) { 1 } else { -1 }) }
        } elseif ($aIsNum -ne $bIsNum) {
            return $(if ($aIsNum) { -1 } else { 1 })
        } else {
            $c = [string]::CompareOrdinal($aSegs[$i], $bSegs[$i])
            if ($c -ne 0) { return $(if ($c -gt 0) { 1 } else { -1 }) }
        }
    }
    return 0
}

$manifestBytes = [IO.File]::ReadAllBytes($ManifestPath)
$manifest = [Text.Encoding]::UTF8.GetString($manifestBytes) | ConvertFrom-Json
if (-not $manifest.version.Contains('-')) {
    throw "publish_beta.ps1 requires a prerelease manifest version, got '$($manifest.version)'"
}

$headers = @{
    Accept        = 'application/vnd.github+json'
    Authorization = "Bearer $Token"
    'User-Agent'  = 'GlassView-release-publisher'
}

try {
    $latestStable = Invoke-RestMethod -Uri "https://api.github.com/repos/$Repository/releases/latest" -Headers $headers
} catch {
    Write-Warning "No stable release found on $Repository yet; skipping $AssetName update."
    exit 0
}

$stableVer = $latestStable.tag_name.TrimStart('v', 'V')
if ((Compare-SemVer $manifest.version $stableVer) -le 0) {
    Write-Host "[publish-beta] Skipping $AssetName: prerelease $($manifest.version) <= latest stable $stableVer"
    exit 0
}

$existing = $latestStable.assets | Where-Object { $_.name -eq $AssetName } | Select-Object -First 1
if ($existing) {
    $assetHeaders = $headers.Clone()
    $assetHeaders['Accept'] = 'application/octet-stream'
    try {
        $curJson = Invoke-RestMethod -Uri $existing.url -Headers $assetHeaders
        if ($curJson.version -and (Compare-SemVer $manifest.version $curJson.version) -le 0) {
            Write-Host "[publish-beta] Skipping $AssetName: candidate $($manifest.version) <= published $($curJson.version)"
            exit 0
        }
    } catch {
        Write-Warning "Failed to read existing $AssetName; proceeding with replacement."
    }
}

$nextName = "$AssetName.next"
$prevName = "$AssetName.previous"
foreach ($staleName in @($nextName, $prevName)) {
    $stale = $latestStable.assets | Where-Object { $_.name -eq $staleName } | Select-Object -First 1
    if ($stale) {
        Invoke-RestMethod -Method Delete -Uri "https://api.github.com/repos/$Repository/releases/assets/$($stale.id)" -Headers $headers | Out-Null
    }
}

$uploadBase = ($latestStable.upload_url -replace '\{\?.*\}$', '')
$uploadHeaders = $headers.Clone()
$uploadHeaders['Content-Type'] = 'application/json'
$uploaded = Invoke-RestMethod -Method Post -Uri "${uploadBase}?name=${nextName}" -Headers $uploadHeaders -Body $manifestBytes

try {
    if ($existing) {
        $patchPrev = @{ name = $prevName } | ConvertTo-Json -Compress
        Invoke-RestMethod -Method Patch -Uri "https://api.github.com/repos/$Repository/releases/assets/$($existing.id)" -Headers $headers -ContentType 'application/json' -Body $patchPrev | Out-Null
    }
    $patchLive = @{ name = $AssetName } | ConvertTo-Json -Compress
    Invoke-RestMethod -Method Patch -Uri "https://api.github.com/repos/$Repository/releases/assets/$($uploaded.id)" -Headers $headers -ContentType 'application/json' -Body $patchLive | Out-Null
} catch {
    if ($existing) {
        $restore = @{ name = $AssetName } | ConvertTo-Json -Compress
        try { Invoke-RestMethod -Method Patch -Uri "https://api.github.com/repos/$Repository/releases/assets/$($existing.id)" -Headers $headers -ContentType 'application/json' -Body $restore | Out-Null } catch {}
    }
    throw
}

if ($existing) {
    Invoke-RestMethod -Method Delete -Uri "https://api.github.com/repos/$Repository/releases/assets/$($existing.id)" -Headers $headers | Out-Null
}
Write-Host "[publish-beta] Atomically updated $AssetName on $($latestStable.tag_name) -> v$($manifest.version)"
