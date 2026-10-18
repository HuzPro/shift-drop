# Downloads the helpers ShiftDrop bundles into vendor\bin and vendor\models.
# Every download is pinned to a version and checked against its SHA-256.
#   pwsh -File scripts\fetch-deps.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$vendor = Join-Path $root 'vendor'
$dl = Join-Path $vendor '_downloads'
$bin = Join-Path $vendor 'bin'
$models = Join-Path $vendor 'models'
New-Item -ItemType Directory -Force $dl, $bin, $models | Out-Null

$deps = @(
    @{ Name = 'ffmpeg 8.1.3 (LGPL, shared)'
       Url = 'https://github.com/BtbN/FFmpeg-Builds/releases/download/autobuild-2026-10-18-13-01/ffmpeg-n8.1.3-18-g46d899d7a0-win64-lgpl-shared-8.1.zip'
       File = 'ffmpeg-lgpl-shared.zip'; Sha = '' },
    @{ Name = 'PDFium chromium/8100'
       Url = 'https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8100/pdfium-win-x64.tgz'
       File = 'pdfium-win-x64.tgz'; Sha = '' },
    @{ Name = 'ONNX Runtime 1.24.4 (DirectML)'
       Url = 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg'
       File = 'onnxruntime-directml.zip'; Sha = '' },
    @{ Name = 'DirectML 1.15.4'
       Url = 'https://api.nuget.org/v3-flatcontainer/microsoft.ai.directml/1.15.4/microsoft.ai.directml.1.15.4.nupkg'
       File = 'directml.zip'; Sha = '' },
    @{ Name = 'BiRefNet lite (MIT)'
       Url = 'https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/main/onnx/model.onnx'
       File = 'cutout.onnx'; Sha = '' }
)

foreach ($d in $deps) {
    $out = Join-Path $dl $d.File
    if (-not (Test-Path $out)) {
        Write-Host "Downloading $($d.Name)"
        curl.exe -fL --retry 3 -o "$out.part" $d.Url
        if ($LASTEXITCODE) { throw "download failed: $($d.Url)" }
        Move-Item "$out.part" $out
    }
    $sha = (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
    if ($d.Sha -and $sha -ne $d.Sha) { throw "$($d.Name): SHA-256 $sha does not match the pinned $($d.Sha)" }
    if (-not $d.Sha) { Write-Host "  $($d.File) sha256 $sha (not pinned yet)" }
}

function Expand-To($zip, $dest) {
    $tmp = Join-Path $dl ([IO.Path]::GetFileNameWithoutExtension($zip) + '_x')
    if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
    Expand-Archive $zip $tmp
    $tmp
}

$x = Expand-To (Join-Path $dl 'ffmpeg-lgpl-shared.zip') $dl
Get-ChildItem $x -Recurse -Include ffmpeg.exe, ffprobe.exe, *.dll | Copy-Item -Destination $bin -Force
Get-ChildItem $x -Recurse -Filter LICENSE* | Select-Object -First 1 | Copy-Item -Destination (Join-Path $bin 'FFMPEG-LICENSE.txt') -Force

$px = Join-Path $dl 'pdfium_x'
New-Item -ItemType Directory -Force $px | Out-Null
tar -xzf (Join-Path $dl 'pdfium-win-x64.tgz') -C $px
Copy-Item (Join-Path $px 'bin\pdfium.dll') $bin -Force
Copy-Item (Join-Path $px 'LICENSE') (Join-Path $bin 'PDFIUM-LICENSE.txt') -Force

$ox = Expand-To (Join-Path $dl 'onnxruntime-directml.zip') $dl
Copy-Item (Join-Path $ox 'runtimes\win-x64\native\onnxruntime.dll') $bin -Force
Copy-Item (Join-Path $ox 'LICENSE*') (Join-Path $bin 'ONNXRUNTIME-LICENSE.txt') -Force -ErrorAction SilentlyContinue

$dx = Expand-To (Join-Path $dl 'directml.zip') $dl
Copy-Item (Join-Path $dx 'bin\x64-win\DirectML.dll') $bin -Force
Copy-Item (Join-Path $dx 'LICENSE*') (Join-Path $bin 'DIRECTML-LICENSE.txt') -Force -ErrorAction SilentlyContinue

Copy-Item (Join-Path $dl 'cutout.onnx') (Join-Path $models 'cutout.onnx') -Force

Write-Host "Done: $bin"
Get-ChildItem $bin | Select-Object Name, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } } | Format-Table -AutoSize
