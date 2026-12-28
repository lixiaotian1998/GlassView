param(
    [Parameter(Mandatory)][string]$OutputDir,
    [Parameter(Mandatory)][string]$EnginePath,
    [string]$Version = ""
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
if (-not $Version) {
    $toml = [IO.File]::ReadAllText((Join-Path $root 'Cargo.toml'), [Text.Encoding]::UTF8)
    if ($toml -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw 'Unable to read version from Cargo.toml' }
    $Version = $Matches[1]
}
$csc = Join-Path $env:windir 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
if (-not (Test-Path -LiteralPath $csc)) { throw "C# compiler was not found: $csc" }
$runtime = Join-Path $env:windir 'Microsoft.NET\Framework64\v4.0.30319'
$refs = @(
    (Join-Path $runtime 'mscorlib.dll'),
    (Join-Path $runtime 'System.dll'),
    (Join-Path $runtime 'System.Core.dll'),
    (Join-Path $runtime 'System.Xaml.dll'),
    (Join-Path $runtime 'System.Windows.Forms.dll'),
    (Join-Path $runtime 'WPF\PresentationFramework.dll'),
    (Join-Path $runtime 'WPF\PresentationCore.dll'),
    (Join-Path $runtime 'WPF\WindowsBase.dll')
)
$src = Join-Path $root 'installer\ui\InstallerUi.cs'
$coreVer = ($Version -split '[-+]')[0]
$num = [version]$coreVer
$text = [IO.File]::ReadAllText($src, [Text.Encoding]::UTF8)
$text = [regex]::Replace($text, 'AssemblyVersion\("[^"]+"\)', 'AssemblyVersion("' + $num.Major + '.' + $num.Minor + '.' + $num.Build + '.0")')
$text = [regex]::Replace($text, 'AssemblyFileVersion\("[^"]+"\)', 'AssemblyFileVersion("' + $num.Major + '.' + $num.Minor + '.' + $num.Build + '.0")')
$text = [regex]::Replace($text, 'AssemblyInformationalVersion\("[^"]+"\)', 'AssemblyInformationalVersion("' + $Version + '")')
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$stage = Join-Path $OutputDir 'versioned-InstallerUi.cs'
[IO.File]::WriteAllText($stage, $text, [Text.UTF8Encoding]::new($true))
$outExe = Join-Path $OutputDir 'InstallerUi.exe'
$icon = Join-Path $root 'assets\icons\glassview.ico'
$compilerArgs = @('/nologo', '/target:winexe', '/platform:x64', '/optimize+', '/utf8output', '/codepage:65001',
    "/out:$outExe", "/win32icon:$icon", "/resource:$EnginePath,GlassViewEngine.exe")
foreach ($ref in $refs) { $compilerArgs += "/reference:$ref" }
$compilerArgs += $stage
& $csc @compilerArgs
if ($LASTEXITCODE -ne 0) { throw "Installer UI compiler exited with $LASTEXITCODE" }
$info = Get-Item -LiteralPath $outExe
Write-Host ("[installer-ui] built v{0}: {1} ({2:N0} bytes)" -f $Version, $outExe, $info.Length)
Write-Output $outExe
