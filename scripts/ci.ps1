#!/usr/bin/env pwsh
<#
.SYNOPSIS
  Local CI for Lassofind (Windows and Linux, PowerShell 7+).

.DESCRIPTION
  Default (full):  hygiene, formatting, lint, codegen check, tests, licenses,
                   frontend build.
  -Quick:          pre-commit subset: hygiene, formatting, lint, codegen check.
  -Package:        full run + release bundles copied to dist/.
  -Staged:         hygiene checks only staged files (used by the git hook).

.EXAMPLE
  pwsh scripts/ci.ps1
  pwsh scripts/ci.ps1 -Quick
  pwsh scripts/ci.ps1 -Package
#>
[CmdletBinding()]
param(
    [switch]$Quick,
    [switch]$Package,
    [switch]$Staged
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $Root

$script:Results = [System.Collections.Generic.List[object]]::new()
$script:TotalTimer = [System.Diagnostics.Stopwatch]::StartNew()

function Write-Summary {
    Write-Host ''
    Write-Host '--- CI summary ---' -ForegroundColor Cyan
    foreach ($r in $script:Results) {
        $color = switch ($r.Status) { 'ok' { 'Green' } 'skipped' { 'Yellow' } default { 'Red' } }
        Write-Host ('{0,-28} {1,-8} {2,6:N1}s  {3}' -f $r.Name, $r.Status, $r.Seconds, $r.Note) -ForegroundColor $color
    }
    Write-Host ('total {0:N1}s' -f $script:TotalTimer.Elapsed.TotalSeconds)
}

function Invoke-Native {
    param([Parameter(Mandatory)][string]$Command, [string[]]$Arguments = @())
    & $Command @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "'$Command $($Arguments -join ' ')' exited with $LASTEXITCODE"
    }
}

function Invoke-Step {
    param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][scriptblock]$Body)
    Write-Host "==> $Name" -ForegroundColor Cyan
    $timer = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        & $Body
        $script:Results.Add([pscustomobject]@{ Name = $Name; Status = 'ok'; Seconds = $timer.Elapsed.TotalSeconds; Note = '' })
    } catch {
        $script:Results.Add([pscustomobject]@{ Name = $Name; Status = 'FAILED'; Seconds = $timer.Elapsed.TotalSeconds; Note = $_.Exception.Message })
        Write-Summary
        exit 1
    }
}

function Skip-Step {
    param([string]$Name, [string]$Reason)
    Write-Host "==> $Name (skipped: $Reason)" -ForegroundColor Yellow
    $script:Results.Add([pscustomobject]@{ Name = $Name; Status = 'skipped'; Seconds = 0; Note = $Reason })
}

function Test-Tool([string]$Name) { [bool](Get-Command $Name -ErrorAction SilentlyContinue) }

if (-not (Test-Path (Join-Path $Root 'node_modules'))) {
    Invoke-Step 'npm ci' { Invoke-Native npm @('ci', '--no-audit', '--no-fund') }
}

# ------------------------------------------------------------------ quick --
Invoke-Step 'hygiene' {
    # Hashtable splatting: an array would pass '-Staged' as a positional string.
    $hygieneArgs = @{}
    if ($Staged) { $hygieneArgs.Staged = $true }
    & (Join-Path $PSScriptRoot 'check-hygiene.ps1') @hygieneArgs
    if ($LASTEXITCODE -ne 0) { throw 'hygiene check failed' }
}
Invoke-Step 'rustfmt' { Invoke-Native cargo @('fmt', '--all', '--check') }
Invoke-Step 'biome' { Invoke-Native npx @('--no-install', 'biome', 'ci', '.', '--colors=off') }
Invoke-Step 'codegen up to date' { Invoke-Native cargo @('xtask', 'codegen', '--check') }
Invoke-Step 'clippy' { Invoke-Native cargo @('clippy', '--workspace', '--all-targets', '--locked', '--', '-D', 'warnings') }

if ($Quick) {
    Write-Summary
    exit 0
}

# ------------------------------------------------------------------- full --
Invoke-Step 'cargo test' { Invoke-Native cargo @('test', '--workspace', '--locked') }
Invoke-Step 'svelte-check' { Invoke-Native npm @('run', 'check', '--workspace', '@lassofind/desktop') }
Invoke-Step 'vitest' { Invoke-Native npm @('run', 'test', '--workspace', '@lassofind/desktop') }

if (Test-Tool 'cargo-deny') {
    Invoke-Step 'cargo deny' { Invoke-Native cargo @('deny', '--log-level', 'error', 'check') }
} else {
    Skip-Step 'cargo deny' 'not installed: run scripts/bootstrap.ps1'
}
Invoke-Step 'npm licenses' { Invoke-Native node @((Join-Path $PSScriptRoot 'check-npm-licenses.mjs')) }
Invoke-Step 'frontend build' { Invoke-Native npm @('run', 'build', '--workspace', '@lassofind/desktop') }

# ---------------------------------------------------------------- package --
if ($Package) {
    $dist = Join-Path $Root 'dist'
    New-Item -ItemType Directory -Force $dist | Out-Null
    $bundles = if ($IsWindows) { 'nsis' } elseif ($IsLinux) { 'deb,rpm' } else { 'app' }
    Invoke-Step 'third-party licenses' {
        Invoke-Native node @((Join-Path $PSScriptRoot 'third-party-licenses.mjs'), 'dist/THIRD-PARTY-LICENSES.txt')
    }
    Invoke-Step "tauri build ($bundles)" {
        Invoke-Native npm @('run', 'tauri', '--workspace', '@lassofind/desktop', '--', 'build', '--bundles', $bundles, '--config', 'src-tauri/tauri.package.conf.json')
    }
    if ($IsLinux) {
        # AppRun resolves Exec inside the image, so it needs the relative default
        # .desktop file, not the absolute one the deb and rpm install.
        Invoke-Step 'tauri build (appimage)' {
            Invoke-Native npm @('run', 'tauri', '--workspace', '@lassofind/desktop', '--', 'build', '--bundles', 'appimage', '--config', 'src-tauri/tauri.package.conf.json', '--config', 'src-tauri/tauri.appimage.conf.json')
        }
    }
    Invoke-Step 'collect artifacts' {
        $release = Join-Path $Root 'target/release'
        $version = (Get-Content (Join-Path $Root 'apps/desktop/src-tauri/tauri.conf.json') -Raw | ConvertFrom-Json).version
        Get-ChildItem (Join-Path $release 'bundle') -Recurse -File -Include '*.exe', '*.msi', '*.deb', '*.AppImage', '*.rpm', '*.dmg' |
            Where-Object Name -notlike 'linuxdeploy*' | # AppImage build tools
            ForEach-Object {
                Copy-Item $_.FullName $dist -Force
                Write-Host "  dist/$($_.Name)"
            }
        if ($IsWindows) {
            # Portable build: the bare executable; WebView2 ships with Windows 10/11.
            $portable = Join-Path $dist "lassofind_${version}_x64-portable.exe"
            Copy-Item (Join-Path $release 'lassofind.exe') $portable -Force
            Write-Host "  dist/$(Split-Path $portable -Leaf)"
        }
    }
}

Write-Summary
