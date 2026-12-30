# Builds the program in target\release without the folder names of this computer. Rust writes
# source paths into programs, and these contain the Windows user name.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$gcc = Join-Path $env:LOCALAPPDATA 'winlibs\mingw64\bin'
if (-not (Get-Command gcc -ErrorAction SilentlyContinue) -and (Test-Path $gcc)) { $env:PATH = "$gcc;$env:PATH" }

npm --prefix ui ci
if ($LASTEXITCODE -ne 0) { throw 'npm failed' }
npm --prefix ui run build
if ($LASTEXITCODE -ne 0) { throw 'the build of the interface failed' }

$separator = [string][char]0x1f
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=home", "--remap-path-prefix=$PSScriptRoot=ferrit" -join $separator
$env:CFLAGS = "-ffile-prefix-map=$($env:USERPROFILE -replace '\\', '/')=home -ffile-prefix-map=$env:USERPROFILE=home"
try {
    cargo build --release --locked -p ferrit --features custom-protocol
    if ($LASTEXITCODE -ne 0) { throw 'the build failed' }
} finally {
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS, Env:CFLAGS
}

foreach ($name in 'ferrit.exe', 'WebView2Loader.dll') {
    $file = Join-Path $PSScriptRoot "target\release\$name"
    $bytes = [IO.File]::ReadAllBytes($file)
    foreach ($encoding in 'iso-8859-1', 'utf-16') {
        $text = [Text.Encoding]::GetEncoding($encoding).GetString($bytes)
        if ($text.IndexOf($env:USERNAME, [StringComparison]::OrdinalIgnoreCase) -ge 0) {
            throw "$file contains the user name, do not publish it"
        }
    }
    Write-Output "$name is ready and does not contain the user name."
}
