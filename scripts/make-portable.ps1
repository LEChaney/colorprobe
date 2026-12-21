# Builds a portable colorprobe: a folder (and a zip of it) that runs on any
# 64-bit Windows 10 or 11 PC without installing anything.
#
#   powershell -ExecutionPolicy Bypass -File scripts\make-portable.ps1
#
# The folder holds:
#   colorprobe.exe         the whole app, C runtime included (.cargo/config.toml)
#   spotread.exe           from your ArgyllCMS, to unlock the instrument
#   ccss\                  your spectral correction files
#   README-portable.txt
#
# Unlock keys are never copied. The correction files come from the instrument
# maker, and ArgyllCMS has its own license, so keep the zip for your own use.
# Pass -NoArgyll or -NoCorrections to leave those out.

param(
    [switch]$NoArgyll,
    [switch]$NoCorrections
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$dist = Join-Path $root 'dist'
$out = Join-Path $dist 'colorprobe-portable'
$zip = Join-Path $dist 'colorprobe-portable.zip'
# Its own target folder, so a running copy in target\release doesn't block the build.
$targetDir = Join-Path $root 'target\portable'

Write-Host 'Building colorprobe (release)...'
cargo build --release --manifest-path (Join-Path $root 'Cargo.toml') --target-dir $targetDir
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

if (Test-Path $out) { Remove-Item -Recurse -Force $out }
New-Item -ItemType Directory -Force $out | Out-Null
Copy-Item (Join-Path $targetDir 'release\colorprobe.exe') $out

if (-not $NoArgyll) {
    # The newest ArgyllCMS that DisplayCAL downloaded, or one in Program Files.
    $bins = @()
    foreach ($base in @("$env:APPDATA\DisplayCAL\dl", "$env:ProgramFiles", "${env:ProgramFiles(x86)}", 'C:\')) {
        if ($base -and (Test-Path $base)) {
            $bins += Get-ChildItem $base -Directory -Filter 'Argyll*' -ErrorAction SilentlyContinue |
                ForEach-Object { Join-Path $_.FullName 'bin' } |
                Where-Object { Test-Path (Join-Path $_ 'spotread.exe') }
        }
    }
    $bin = $bins | Sort-Object -Descending | Select-Object -First 1
    if ($bin) {
        Copy-Item (Join-Path $bin 'spotread.exe') $out
        $license = Join-Path (Split-Path -Parent $bin) 'License.txt'
        if (Test-Path $license) { Copy-Item $license (Join-Path $out 'ArgyllCMS-License.txt') }
        Write-Host "Included spotread.exe from $bin"
    } else {
        Write-Warning 'ArgyllCMS not found: the portable copy can only unlock with your own key file.'
    }
}

if (-not $NoCorrections) {
    $ccssDir = Join-Path $out 'ccss'
    New-Item -ItemType Directory -Force $ccssDir | Out-Null
    $seen = @{}
    foreach ($base in @("$env:ProgramData\ArgyllCMS", "$env:APPDATA\ArgyllCMS", "$env:APPDATA\DisplayCAL",
                        "$env:LOCALAPPDATA\ArgyllCMS", "$env:LOCALAPPDATA\DisplayCAL", "$env:APPDATA\colorprobe",
                        "$env:LOCALAPPDATA\colorprobe")) {
        if (-not (Test-Path $base)) { continue }
        Get-ChildItem $base -Recurse -Filter '*.ccss' -File -ErrorAction SilentlyContinue | ForEach-Object {
            if (-not $seen.ContainsKey($_.Name)) {
                $seen[$_.Name] = $true
                Copy-Item $_.FullName $ccssDir
            }
        }
    }
    Write-Host "Included $($seen.Count) spectral correction files"
}

@'
colorprobe, portable
====================

Runs on 64-bit Windows 10 or 11. Nothing to install: double-click
colorprobe.exe. Close other calibration software first, so it isn't holding
the instrument.

Unlocking: the instrument starts locked each time it is plugged in. If the
top bar says "locked", press "Unlock with ArgyllCMS". That runs the
spotread.exe in this folder once. You can also put your own key in
unlock_keys.txt in this folder (16 hex digits per line).

Spectral corrections: the files in the ccss folder are offered on the Probe
page. Add more by dropping .ccss files in there.

Results: web probe and Windows HDR reports are saved in a web-probe-results
folder inside the folder colorprobe was started from.

Changes to the PC: everything that reads is harmless. Switching Auto Color
Management, installing a calibration profile and clearing calibration curves
change that PC's display settings, as they would on your own. Display check
puts any setting it switched back when it finishes.

Command line: colorprobe.exe help. "colorprobe.exe info" checks that it finds
ArgyllCMS and the correction files.
'@ | Set-Content -Encoding utf8 (Join-Path $out 'README-portable.txt')

if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path (Join-Path $out '*') -DestinationPath $zip
Write-Host "Portable folder: $out"
Write-Host "Zip:             $zip"
