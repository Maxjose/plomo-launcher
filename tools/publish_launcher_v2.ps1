# Publishes Tauri v2 updater manifest (`latest.json`) from a GitHub Release to https://cdn.playplomo.com/launcher/latest.json
# over SSH using the same VPS config (`vps-config.json`).
#
# Usage:
#   .\tools\publish_launcher_v2.ps1 -Repo "Maxjose/plomo-launcher-v2" -Tag "v2.0.0"
#   .\tools\publish_launcher_v2.ps1 -Repo "Maxjose/plomo-launcher-v2" -DryRun
param(
    [string]$Repo = 'Maxjose/plomo-launcher-v2',
    [string]$Tag = '',
    [string]$VpsConfig = 'D:\Proyectos Programados\PLOMO_SCRIPT\LAUNCHER\tools\vps-config.json',
    [switch]$DryRun
)
$ErrorActionPreference = 'Stop'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
$cdn = 'https://cdn.playplomo.com'
$headers = @{ 'User-Agent' = 'PLOMO-publish-launcher-v2' }

$api = if ($Tag) {
    "https://api.github.com/repos/$Repo/releases/tags/$Tag"
} else {
    "https://api.github.com/repos/$Repo/releases/latest"
}
$release = Invoke-RestMethod $api -Headers $headers
$asset = $release.assets | Where-Object { $_.name -eq 'latest.json' } | Select-Object -First 1
if (-not $asset) {
    throw "La release $($release.tag_name) en $Repo no contiene latest.json (verifica TAURI_SIGNING_PRIVATE_KEY en GitHub Secrets)."
}

$raw = (Invoke-WebRequest $asset.browser_download_url -Headers $headers -UseBasicParsing).Content
if ($raw -is [byte[]]) { $raw = [Text.Encoding]::UTF8.GetString($raw) }
$parsed = $raw | ConvertFrom-Json
if (-not $parsed.version -or -not $parsed.platforms) {
    throw "latest.json no tiene el formato esperado de Tauri (version + platforms)."
}

$platforms = ($parsed.platforms.PSObject.Properties.Name) -join ', '
Write-Host "Release:     $($release.tag_name)"
Write-Host "Version:     $($parsed.version)"
Write-Host "Plataformas: $platforms"

if ($DryRun) {
    Write-Host "DryRun: no se subio nada."
    return
}

if (-not (Test-Path $VpsConfig)) {
    throw "No se encontro $VpsConfig"
}
$cfg = Get-Content $VpsConfig -Raw | ConvertFrom-Json
$remotePath = "$($cfg.remote_root.TrimEnd('/'))/launcher/latest.json"
$tmpPath = "$remotePath.tmp"

$raw | ssh -i $cfg.key_path -p $cfg.port -o BatchMode=yes "$($cfg.user)@$($cfg.host)" "mkdir -p $(Split-Path $remotePath -Parent -ErrorAction SilentlyContinue) /srv/plomo-cdn/launcher && cat > '$tmpPath' && chmod 0644 '$tmpPath' && mv -f '$tmpPath' '$remotePath'"
if ($LASTEXITCODE -ne 0) { throw "Fallo la subida de latest.json al VPS." }

$live = Invoke-RestMethod "$cdn/launcher/latest.json?nocache=$([guid]::NewGuid())"
if ($live.version -ne $parsed.version) {
    throw "El CDN devolvio version $($live.version) en lugar de $($parsed.version)."
}
Write-Host "OK: PLOMO Launcher v2 ($($parsed.version)) anunciado en $cdn/launcher/latest.json"
