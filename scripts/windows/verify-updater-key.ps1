<#
.SYNOPSIS
  Fails when an updater signature (.sig) was not made by the key whose public
  half is configured in tauri.conf.json (plugins.updater.pubkey). This stops a
  release whose updates installed apps could never verify.
#>
param(
  [Parameter(Mandatory = $true)][string]$SigPath,
  [Parameter(Mandatory = $true)][string]$ConfigPath
)
$ErrorActionPreference = "Stop"

function Get-KeyId([string]$Base64Blob) {
  $text = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($Base64Blob.Trim()))
  # @() keeps a single match as an array, so [0] is a line and not a character.
  $lines = @($text -split "`r?`n" | Where-Object { $_.Trim() -and -not $_.StartsWith("untrusted comment") -and -not $_.StartsWith("trusted comment") })
  $line = [string]$lines[0]
  $bytes = [Convert]::FromBase64String($line.Trim())
  return [BitConverter]::ToString($bytes[2..9])
}

$pub = (Get-Content -Raw $ConfigPath | ConvertFrom-Json).plugins.updater.pubkey
$pubId = Get-KeyId $pub
$sigId = Get-KeyId (Get-Content -Raw $SigPath)
Write-Host "configured pubkey id: $pubId"
Write-Host "signature key id:     $sigId"
if ($pubId -ne $sigId) {
  throw "TAURI_SIGNING_PRIVATE_KEY does not match plugins.updater.pubkey. Update the GitHub secret to the private key of the configured public key."
}
