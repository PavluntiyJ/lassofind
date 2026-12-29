#!/usr/bin/env pwsh
<#
.SYNOPSIS
  Installs the developer toolchain pieces the CI needs.

.DESCRIPTION
  Requires Rust (rustup), Node.js >= 22 and PowerShell 7 to already exist.
  Installs cargo-deny, npm dependencies and the git hooks. On Linux it prints
  the apt and dnf commands for Tauri's and OCR's system libraries, or runs the
  one for this distribution with -InstallSystemPackages.
#>
[CmdletBinding()]
param([switch]$InstallSystemPackages)

$ErrorActionPreference = 'Stop'
Set-Location (Resolve-Path (Join-Path $PSScriptRoot '..'))

foreach ($tool in 'cargo', 'node', 'npm', 'git') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool is required but not on PATH" }
}

rustup component add rustfmt clippy
if (-not (Get-Command cargo-deny -ErrorAction SilentlyContinue)) {
    cargo install --locked cargo-deny
}

npm ci --no-audit --no-fund
if ($LASTEXITCODE -ne 0) { throw 'npm ci failed' }
npx --no-install lefthook install

if ($IsLinux) {
    # Tauri 2 (WebKitGTK 4.1, tray), screen capture (PipeWire, bindgen), OCR.
    $apt = 'sudo apt-get update && sudo apt-get install -y ' + (@(
        'build-essential', 'clang', 'curl', 'file', 'pkg-config', 'libssl-dev',
        'libwebkit2gtk-4.1-dev', 'libxdo-dev', 'libayatana-appindicator3-dev', 'librsvg2-dev',
        'libxcb1-dev', 'libxrandr-dev', 'libdbus-1-dev', 'libpipewire-0.3-dev', 'libgbm-dev', 'libegl-dev',
        'tesseract-ocr', 'tesseract-ocr-rus', 'tesseract-ocr-eng', 'rpm'
    ) -join ' ')
    $dnf = 'sudo dnf install -y ' + (@(
        'gcc', 'gcc-c++', 'clang', 'curl', 'file', 'pkgconf-pkg-config', 'openssl-devel',
        'webkit2gtk4.1-devel', 'libxdo-devel', 'libayatana-appindicator-gtk3-devel', 'librsvg2-devel',
        'libxcb-devel', 'libXrandr-devel', 'dbus-devel', 'pipewire-devel', 'mesa-libgbm-devel', 'mesa-libEGL-devel',
        'tesseract', 'tesseract-langpack-rus', 'tesseract-langpack-eng'
    ) -join ' ')
    if ($InstallSystemPackages) {
        $command = if (Get-Command apt-get -ErrorAction SilentlyContinue) { $apt } else { $dnf }
        bash -c $command
        if ($LASTEXITCODE -ne 0) { throw 'installing system packages failed' }
    } else {
        Write-Host "System packages (Debian/Ubuntu):`n  $apt`nSystem packages (Fedora):`n  $dnf"
    }
}

Write-Host 'bootstrap done. Run: pwsh scripts/ci.ps1'
