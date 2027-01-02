# Build bản release, gom vào dist, rồi tạo bộ cài và bản portable trong release.
#   powershell -ExecutionPolicy Bypass -File scripts\package.ps1 [-Ffmpeg C:\...\ffmpeg.exe] [-MakeNsis C:\...\makensis.exe]
# -Only Build dừng khi dist đã đủ file, -Only Pack đóng gói dist có sẵn: giữa hai bước là chỗ để ký số.
param([string]$Ffmpeg, [string]$MakeNsis, [ValidateSet('', 'Build', 'Pack')][string]$Only = '')
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$dist = Join-Path $root 'dist'
$release = Join-Path $root 'release'
$version = [regex]::Match([IO.File]::ReadAllText((Join-Path $root 'Cargo.toml')), '(?m)^version = "([^"]+)"').Groups[1].Value

if ($Only -ne 'Pack') {
cargo build --release --locked --workspace --manifest-path (Join-Path $root 'Cargo.toml')
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

if (-not $Ffmpeg) { $Ffmpeg = (Get-Command ffmpeg.exe -ErrorAction SilentlyContinue).Source }

New-Item -ItemType Directory -Force $dist | Out-Null
try {
    Copy-Item (Join-Path $root 'target\release\CtrlAltKit.exe'), (Join-Path $root 'target\release\FileConverterShell.dll') $dist -Force
} catch {
    throw "Cannot replace files in $dist. Close Ctrl-Alt-Kit and restart Explorer (it keeps the menu DLL loaded). $_"
}
Copy-Item (Join-Path $root 'LICENSE.md') $dist -Force
if ($Ffmpeg) {
    $target = Join-Path $dist 'ffmpeg.exe'
    Copy-Item $Ffmpeg $target -Force
    # Bản tải từ gyan.dev để giấy phép ở thư mục cha của bin; GPL yêu cầu gửi kèm.
    foreach ($file in 'LICENSE', 'README.txt') {
        $source = Join-Path (Split-Path (Split-Path $Ffmpeg)) $file
        if (Test-Path $source) { Copy-Item $source (Join-Path $dist "ffmpeg-$($file -replace '\.txt$').txt") -Force }
    }
    # Một số bản ffmpeg (như 8.0.1 kèm File Converter gốc) mã hoá Theora ra hình vỡ mà vẫn báo thành công.
    $sample = Join-Path ([IO.Path]::GetTempPath()) ("fc-theora-{0}.ogv" -f [guid]::NewGuid())
    $errors = cmd /c "`"`"$target`" -v error -f lavfi -i testsrc2=s=640x360:d=1 -c:v libtheora -q:v 7 `"$sample`" 2>&1 & `"$target`" -v error -i `"$sample`" -f null - 2>&1`""
    if (Test-Path $sample) { Remove-Item $sample }
    if ($errors) { Write-Warning "This ffmpeg does not run or writes damaged OGV video, use another build: $($errors | Select-Object -First 1)" }
}
else { throw 'ffmpeg.exe not found. Add it to PATH or pass -Ffmpeg.' }

# Gói định danh cho menu cấp đầu của Windows 11. /nv vì makeappx không biết file exe nằm ngoài gói.
$makeappx = Get-ChildItem "${env:ProgramFiles(x86)}\Windows Kits\10\bin\10.*\x64\makeappx.exe" -ErrorAction SilentlyContinue |
    Sort-Object { [version]$_.Directory.Parent.Name } | Select-Object -Last 1
if (-not $makeappx) { throw 'makeappx.exe not found. Install the Windows SDK.' }
& $makeappx.FullName pack /o /nv /d (Join-Path $root 'installer\msix') /p (Join-Path $dist 'FileConverterMenu.msix') | Out-Null
if ($LASTEXITCODE -ne 0) { throw 'makeappx failed' }
}
if ($Only -eq 'Build') { return }

New-Item -ItemType Directory -Force $release | Out-Null
$files = 'CtrlAltKit.exe', 'FileConverterShell.dll', 'FileConverterMenu.msix', 'ffmpeg.exe', 'LICENSE.md', 'ffmpeg-LICENSE.txt', 'ffmpeg-README.txt' |
    Where-Object { Test-Path (Join-Path $dist $_) }

# Bản portable: khác bản cài ở file portable.txt.
$staging = Join-Path $root 'target\portable'
$folder = Join-Path $staging 'CtrlAltKit'
New-Item -ItemType Directory -Force $folder | Out-Null
foreach ($file in $files) { Copy-Item (Join-Path $dist $file) $folder -Force }
Copy-Item (Join-Path $root 'installer\portable.txt') $folder -Force
$zip = Join-Path $release "CtrlAltKit-$version-portable.zip"
$names = @($files) + 'portable.txt' | ForEach-Object { "CtrlAltKit/$_" }
& "$env:SystemRoot\System32\tar.exe" -a -c -f $zip -C $staging $names
if ($LASTEXITCODE -ne 0) { throw 'Cannot create the portable zip' }

# Bộ cài.
if (-not $MakeNsis) {
    $MakeNsis = @(
        (Get-Command makensis.exe -ErrorAction SilentlyContinue).Source
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe"
        "$env:LOCALAPPDATA\tauri\NSIS\makensis.exe"
    ) | Where-Object { $_ -and (Test-Path $_) } | Select-Object -First 1
}
if (-not $MakeNsis) { throw 'NSIS not found (https://nsis.sourceforge.io). Install it or pass -MakeNsis.' }
$setup = Join-Path $release "CtrlAltKit-$version-setup.exe"
& $MakeNsis /V2 /WX /INPUTCHARSET UTF8 "/DVERSION=$version" "/DSOURCE=$dist" "/DOUTPUT=$setup" (Join-Path $root 'installer\setup.nsi')
if ($LASTEXITCODE -ne 0) { throw 'makensis failed' }

Get-ChildItem $release | Select-Object Name, Length
