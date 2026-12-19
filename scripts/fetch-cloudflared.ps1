# Lädt cloudflared (Cloudflare-Tunnel, ohne Konto nutzbar) für den Windows-Build und
# prüft die Authenticode-Signatur von Cloudflare. Ziel: src-tauri/binaries (nicht im Repo).
$ErrorActionPreference = "Stop"
$target = Join-Path $PSScriptRoot "..\src-tauri\binaries\cloudflared-x86_64-pc-windows-msvc.exe"
New-Item -ItemType Directory -Force (Split-Path $target) | Out-Null
$url = "https://github.com/cloudflare/cloudflared/releases/latest/download/cloudflared-windows-amd64.exe"
Write-Host "Lade $url"
Invoke-WebRequest -Uri $url -OutFile $target -UseBasicParsing
$sig = Get-AuthenticodeSignature $target
if ($sig.Status -ne "Valid" -or $sig.SignerCertificate.Subject -notmatch 'O="?Cloudflare, Inc\.') {
    Remove-Item $target
    throw "Signatur ungültig: $($sig.Status) $($sig.SignerCertificate.Subject)"
}
Write-Host "OK: $target (signiert von Cloudflare, Inc.)"
