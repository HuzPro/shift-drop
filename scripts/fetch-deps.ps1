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
       File = 'ffmpeg-lgpl-shared.zip'; Sha = 'eb9346bdb3312d51ce5bfcf78041fd17e3db91f9fff9446d0d758406b85d2a51' },
    @{ Name = 'PDFium chromium/8100'
       Url = 'https://github.com/bblanchon/pdfium-binaries/releases/download/chromium%2F8100/pdfium-win-x64.tgz'
       File = 'pdfium-win-x64.tgz'; Sha = '51621bcc1d9be9ea448f4b84b0516862b928e3968d3fca899af1a6d6e2848d6d' },
    @{ Name = 'ONNX Runtime 1.24.4 (DirectML)'
       Url = 'https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg'
       File = 'onnxruntime-directml.zip'; Sha = '57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681' },
    @{ Name = 'DirectML 1.15.4'
       Url = 'https://api.nuget.org/v3-flatcontainer/microsoft.ai.directml/1.15.4/microsoft.ai.directml.1.15.4.nupkg'
       File = 'directml.zip'; Sha = '4e7cb7ddce8cf837a7a75dc029209b520ca0101470fcdf275c1f49736a3615b9' },
    @{ Name = 'BiRefNet lite (MIT)'
       Url = 'https://huggingface.co/onnx-community/BiRefNet_lite-ONNX/resolve/main/onnx/model.onnx'
       File = 'cutout.onnx'; Sha = '5600024376f572a557870a5eb0afb1e5961636bef4e1e22132025467d0f03333' }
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

# Copies unless an identical file is already there (a running test may hold the DLL open).
function Put($src, $dest) {
    $target = if (Test-Path $dest -PathType Container) { Join-Path $dest (Split-Path $src -Leaf) } else { $dest }
    if ((Test-Path $target) -and (Get-FileHash $target).Hash -eq (Get-FileHash $src).Hash) { return }
    Copy-Item $src $target -Force
}

function Expand-To($zip, $dest) {
    $tmp = Join-Path $dl ([IO.Path]::GetFileNameWithoutExtension($zip) + '_x')
    if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
    Expand-Archive $zip $tmp
    $tmp
}

$x = Expand-To (Join-Path $dl 'ffmpeg-lgpl-shared.zip') $dl
Get-ChildItem $x -Recurse -Include ffmpeg.exe, ffprobe.exe, *.dll | ForEach-Object { Put $_.FullName $bin }
Get-ChildItem $x -Recurse -Filter LICENSE* | Select-Object -First 1 | Copy-Item -Destination (Join-Path $bin 'FFMPEG-LICENSE.txt') -Force

$px = Join-Path $dl 'pdfium_x'
New-Item -ItemType Directory -Force $px | Out-Null
& "$env:SystemRoot\System32\tar.exe" -xzf (Join-Path $dl 'pdfium-win-x64.tgz') -C $px
Put (Join-Path $px 'bin\pdfium.dll') $bin
Copy-Item (Join-Path $px 'LICENSE') (Join-Path $bin 'PDFIUM-LICENSE.txt') -Force
$pdfLicDir = Join-Path $bin 'licenses\pdfium'
New-Item -ItemType Directory -Force $pdfLicDir | Out-Null
Copy-Item (Join-Path $px 'licenses\*') $pdfLicDir -Force

$ox = Expand-To (Join-Path $dl 'onnxruntime-directml.zip') $dl
Put (Join-Path $ox 'runtimes\win-x64\native\onnxruntime.dll') $bin
Copy-Item (Join-Path $ox 'LICENSE') (Join-Path $bin 'ONNXRUNTIME-LICENSE.txt') -Force
Copy-Item (Join-Path $ox 'ThirdPartyNotices.txt') (Join-Path $bin 'ONNXRUNTIME-THIRD-PARTY.txt') -Force

$dx = Expand-To (Join-Path $dl 'directml.zip') $dl
Put (Join-Path $dx 'bin\x64-win\DirectML.dll') $bin
Copy-Item (Join-Path $dx 'LICENSE.txt') (Join-Path $bin 'DIRECTML-LICENSE.txt') -Force
Copy-Item (Join-Path $dx 'ThirdPartyNotices.txt') (Join-Path $bin 'DIRECTML-THIRD-PARTY.txt') -Force

Put (Join-Path $dl 'cutout.onnx') (Join-Path $models 'cutout.onnx')

Write-Host "Done: $bin"
Get-ChildItem $bin | Select-Object Name, @{ n = 'MB'; e = { [math]::Round($_.Length / 1MB, 1) } } | Format-Table -AutoSize
