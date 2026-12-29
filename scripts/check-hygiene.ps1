#!/usr/bin/env pwsh
<#
.SYNOPSIS
  Keeps the repository publishable: no secrets, no personal absolute paths,
  no forbidden or oversized files.

.PARAMETER Staged
  Check only files staged for commit (git hook); default checks all tracked
  and untracked-but-not-ignored files.
#>
[CmdletBinding()]
param([switch]$Staged)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
Set-Location (Resolve-Path (Join-Path $PSScriptRoot '..'))

$files = if ($Staged) {
    git diff --cached --name-only --diff-filter=ACMR
} else {
    git ls-files --cached --others --exclude-standard
}
$files = @($files | Where-Object { $_ -and (Test-Path -LiteralPath $_ -PathType Leaf) })

# This file necessarily contains the patterns it looks for.
$selfPath = 'scripts/check-hygiene.ps1'

$binaryExt = '.png', '.ico', '.icns', '.jpg', '.jpeg', '.gif', '.webp', '.woff', '.woff2', '.ttf', '.lock'
$forbiddenNames = '(^|/)\.env(\..+)?$', '\.(pem|p12|pfx|key|keystore|jks)$', '\.capture\.png$', '(^|/)id_(rsa|ed25519|ecdsa)$'
$allowedNames = '(^|/)\.env\.example$'
$maxBytes = 2MB

$patterns = [ordered]@{
    'private key'        = '-----BEGIN [A-Z ]*PRIVATE KEY-----'
    'AWS access key'     = '\bAKIA[0-9A-Z]{16}\b'
    'GitHub token'       = '\bgh[pousr]_[A-Za-z0-9]{36,}\b'
    'Google API key'     = '\bAIza[0-9A-Za-z_\-]{35}\b'
    'Slack token'        = '\bxox[abposr]-[A-Za-z0-9-]{10,}'
    'generic secret'     = '(?i)\b(api[_-]?key|secret|token|passwd|password)\b\s*[:=]\s*["''][^"''\s]{16,}["'']'
    'Windows user path'  = '(?i)\b[A-Z]:[\\/]+Users[\\/]+[A-Za-z0-9._-]+'
    'Unix home path'     = '(?<![\w.])/home/[a-z_][a-z0-9_-]*/'
    'macOS user path'    = '(?<![\w.])/Users/[A-Za-z0-9._-]+/'
}

$problems = [System.Collections.Generic.List[string]]::new()
foreach ($file in $files) {
    $path = $file -replace '\\', '/'
    if ($path -eq $selfPath) { continue }

    if (($forbiddenNames | Where-Object { $path -match $_ }) -and -not ($path -match $allowedNames)) {
        $problems.Add("${path}: forbidden file type (secrets/captures must not be committed)")
        continue
    }
    $item = Get-Item -LiteralPath $file -Force # dotfiles are hidden on Linux
    if ($item.Length -gt $maxBytes) {
        $problems.Add("${path}: $([math]::Round($item.Length / 1MB, 1)) MB exceeds $($maxBytes / 1MB) MB")
    }
    if ($binaryExt -contains $item.Extension.ToLowerInvariant()) { continue }

    $lineNo = 0
    foreach ($line in [System.IO.File]::ReadLines($item.FullName)) {
        $lineNo++
        foreach ($name in $patterns.Keys) {
            if ($line -match $patterns[$name]) {
                $problems.Add("${path}:${lineNo}: $name")
            }
        }
    }
}

if ($problems.Count -gt 0) {
    Write-Host "Hygiene check failed ($($problems.Count)):" -ForegroundColor Red
    $problems | ForEach-Object { Write-Host "  $_" -ForegroundColor Red }
    exit 1
}
Write-Host "hygiene ok ($($files.Count) files)"
