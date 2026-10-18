# Builds dist\ShiftDrop-Setup-<version>.exe:
#   pwsh -File scripts\build-installer.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
Set-Location $root

if (-not (Test-Path vendor\bin\ffmpeg.exe) -or -not (Test-Path vendor\models\cutout.onnx)) {
    pwsh -NoProfile -File scripts\fetch-deps.ps1
}

cargo build --release --target-dir target-app
if ($LASTEXITCODE) { throw 'cargo build failed' }

$iscc = @("$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe") |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found. Install it with: winget install JRSoftware.InnoSetup' }
& $iscc /Q installer\shiftdrop.iss
if ($LASTEXITCODE) { throw 'ISCC failed' }
Get-ChildItem dist\ShiftDrop-Setup-*.exe | Sort-Object LastWriteTime | Select-Object -Last 1 |
    ForEach-Object { "Built $($_.FullName) ($([math]::Round($_.Length / 1MB)) MB)" }
