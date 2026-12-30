# Builds the program and packs it with all licences into target\package.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
& "$PSScriptRoot\build-release.ps1"

$target = 'x86_64-pc-windows-gnu'
$metadata = cargo metadata --locked --format-version 1 --filter-platform $target | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'cargo metadata failed' }
$version = ($metadata.packages | Where-Object name -eq 'ferrit').version
$name = "ferrit-$version-x86_64-windows"
$package = Join-Path $PSScriptRoot 'target\package'
if (Test-Path $package) { Remove-Item -Recurse -Force $package }
$folder = Join-Path $package $name
$licenses = Join-Path $folder 'licenses'
New-Item -ItemType Directory $licenses | Out-Null
Copy-Item target\release\ferrit.exe, target\release\WebView2Loader.dll, LICENSE $folder

$pattern = 'licen[sc]e|copying|notice|copyright'
$text = New-Object Text.StringBuilder
[void]$text.AppendLine('Ferrit contains the libraries below. Their licenses follow each name. The source code of each one is at its link.')
function Add-Library($title, $files) {
    [void]$text.AppendLine("`n$('=' * 78)`n$title")
    foreach ($file in $files) { [void]$text.AppendLine("`n--- $($file.Name)`n$([IO.File]::ReadAllText($file.FullName))") }
}
function Find-License($folder) {
    Get-ChildItem $folder -Recurse -File | Where-Object { $_.Name -match $pattern -and $_.Extension -ne '.rs' -and $_.FullName -notmatch '\\node_modules\\.*\\node_modules\\' }
}

# Libraries that end up in the program, without those that only help to build
$used = cargo tree --locked -p ferrit --features custom-protocol -e normal --target $target --prefix none -f '{p}' |
    ForEach-Object { ($_ -split ' ')[0, 1] -join ' ' } | Sort-Object -Unique
if ($LASTEXITCODE -ne 0) { throw 'cargo tree failed' }
# Some have no license file in their package. Those of the same project have the same one.
$same = @{ 'alloc-stdlib' = 'alloc-no-stdlib'; 'selectors' = 'cssparser' }
foreach ($library in $metadata.packages | Sort-Object name, version) {
    if (-not $library.source -or $used -notcontains "$($library.name) v$($library.version)") { continue }
    $files = Find-License (Split-Path $library.manifest_path)
    if (-not $files -and $library.name -like 'webview2-com*') { $files = Get-Item tools\licenses\webview2-com.txt }
    if (-not $files -and $same[$library.name]) {
        $other = $metadata.packages | Where-Object name -eq $same[$library.name] | Select-Object -Last 1
        if ($other.license -ne $library.license) { throw "$($library.name) and $($other.name) have different licenses" }
        $files = Find-License (Split-Path $other.manifest_path)
    }
    $title = "$($library.name) $($library.version): $($library.license)`nhttps://crates.io/crates/$($library.name) $($library.repository)"
    if (-not $files) {
        if ($library.license -notmatch 'Apache-2.0') { throw "$($library.name) has no license file" }
        $title += "`nAuthors: $(($library.authors | ForEach-Object { $_ -replace '\s*<.*' }) -join ', ')`nLicense: see Apache-2.0.txt"
    }
    Add-Library $title $files
}

# The interface. `npm ci` of the build has just put exactly the locked versions there.
$list = node -e "const l=JSON.parse(require('fs').readFileSync('ui/package-lock.json','utf8')).packages;for(const [k,v] of Object.entries(l))if(k&&!v.dev&&!v.optional)console.log([k,v.version,v.license].join('|'))"
if ($LASTEXITCODE -ne 0 -or -not $list) { throw 'the list of the interface libraries is missing' }
foreach ($line in $list) {
    $path, $number, $license = $line -split '\|'
    $short = $path -replace '^.*node_modules/'
    $files = Find-License (Join-Path $PSScriptRoot "ui\$path")
    if (-not $files -and $license -notmatch '^CC0') { throw "$short has no license file" }
    Add-Library "$short ${number}: $license`nhttps://www.npmjs.com/package/$short" $files
}
[IO.File]::WriteAllText("$licenses\libraries.txt", ($text.ToString() -replace "`r`n", "`n"))

$docs = Join-Path (rustc --print sysroot) 'share\doc'
Copy-Item "$docs\COPYING3" "$licenses\GPL-3.0.txt"
Copy-Item "$docs\COPYING.RUNTIME" "$licenses\gcc-runtime.txt"
Copy-Item "$docs\rust\COPYRIGHT-library.html" "$licenses\rust-library.html"
Copy-Item "$docs\rust\licenses\Apache-2.0.txt" $licenses
Copy-Item tools\licenses\WebView2Loader.txt $licenses

@"
Ferrit $version

A small, fast database IDE for PostgreSQL, SQLite, Oracle, MySQL and MariaDB.
It is made for Windows 11.

1. Unpack this folder into a place where it can stay.
2. Start ferrit.exe. WebView2Loader.dll has to stay next to it.

Oracle also needs the 64-bit Oracle Instant Client, see the guide.
The drivers for Oracle and for MySQL and MariaDB have not been tried on a real
server yet.

Ferrit keeps connections, history and tabs in %APPDATA%\io.github.partilian.ferrit
and %LOCALAPPDATA%\io.github.partilian.ferrit, and saved passwords in Windows
Credential Manager. To remove Ferrit, first delete its connections in the program,
which deletes their passwords, then delete these two folders and this one.

Guide and source code: https://github.com/partilian/ferrit/tree/v$version

Ferrit is free software: GPL, version 2 or later (LICENSE). Some libraries in
this program need version 3, so the program as a whole is under GPL version 3
(licenses\GPL-3.0.txt). It comes without any warranty.
"@ -replace "`r?`n", "`r`n" | Set-Content -Encoding ascii "$folder\README.txt"

$zip = Join-Path $package "$name.zip"
& "$env:SystemRoot\System32\tar.exe" -a -c -f $zip -C $package $name
if ($LASTEXITCODE -ne 0) { throw 'packing failed' }
Write-Output "$((Get-FileHash $zip -Algorithm SHA256).Hash.ToLower())  $name.zip"
