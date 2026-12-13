#!/usr/bin/env pwsh
<#
.SYNOPSIS
  Installs the developer toolchain pieces the CI needs.

.DESCRIPTION
  Requires Rust (rustup), Node.js >= 22 and PowerShell 7 to already exist.
  Installs cargo-deny, npm dependencies and the git hooks. On Linux it prints
  (or, with -InstallSystemPackages, runs) the apt command for Tauri's and
  OCR's system libraries.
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
npx --no-install lefthook install

if ($IsLinux) {
    # Tauri 2 (WebKitGTK 4.1, tray), screen capture portals, OCR.
    $packages = @(
        'build-essential', 'curl', 'file', 'pkg-config', 'libssl-dev',
        'libwebkit2gtk-4.1-dev', 'libxdo-dev', 'libayatana-appindicator3-dev', 'librsvg2-dev',
        'libxcb1-dev', 'libxrandr-dev', 'libdbus-1-dev', 'libpipewire-0.3-dev', 'libgbm-dev', 'libegl-dev',
        'tesseract-ocr', 'tesseract-ocr-rus', 'tesseract-ocr-eng'
    )
    $cmd = "sudo apt-get install -y $($packages -join ' ')"
    if ($InstallSystemPackages) { bash -c $cmd } else { Write-Host "System packages (Debian/Ubuntu):`n  $cmd" }
}

Write-Host 'bootstrap done. Run: pwsh scripts/ci.ps1'
