<#
.SYNOPSIS
  Downloads the pinned third-party Windows x64 runtimes into
  apps/desktop/src-tauri/resources/bin and verifies their SHA-256 checksums.

  - k2-fsa/sherpa-onnx v2.0.3 (shared, MD, no-tts): speech recognition + onnxruntime
  - ggml-org/llama.cpp b12900 (win-cpu-x64): llama-server for Built-In Local AI

  Third-party binaries stay isolated in resources/bin so first-party binaries
  remain the only files that need code signing.
#>
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$Root = Resolve-Path (Join-Path $PSScriptRoot "../..")
$Bin = Join-Path $Root "apps/desktop/src-tauri/resources/bin"
$Work = Join-Path ([IO.Path]::GetTempPath()) ("moustache-runtime-" + [Guid]::NewGuid())
New-Item -ItemType Directory -Force -Path $Bin, $Work | Out-Null

function Get-Verified([string]$Url, [string]$Sha256, [string]$OutFile) {
  Invoke-WebRequest -Uri $Url -OutFile $OutFile
  $actual = (Get-FileHash -Path $OutFile -Algorithm SHA256).Hash.ToLower()
  if ($Sha256 -and $actual -ne $Sha256) { throw "SHA-256 mismatch for $Url`n expected $Sha256`n actual   $actual" }
  Write-Host "verified $([IO.Path]::GetFileName($OutFile)) $actual"
}

# sherpa-onnx v2.0.3
$sherpaName = "sherpa-onnx-v2.0.3-win-x64-shared-MD-Release-no-tts"
$sherpaArchive = Join-Path $Work "sherpa.tar.bz2"
Get-Verified "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.3/$sherpaName.tar.bz2" "" $sherpaArchive
tar -xjf $sherpaArchive -C $Work
Copy-Item (Join-Path $Work "$sherpaName/lib/*.dll") $Bin

# llama.cpp b12900 (CPU x64). Digest from the GitHub release asset metadata.
$llamaTag = "b12900"
$llamaZip = Join-Path $Work "llama.zip"
Get-Verified "https://github.com/ggml-org/llama.cpp/releases/download/$llamaTag/llama-$llamaTag-bin-win-cpu-x64.zip" `
  "a42bf47b04636cc41a7bde6f3c8da2ce42435d8d8f5403123dc172aaf64316cc" $llamaZip
$llamaDir = Join-Path $Work "llama"
Expand-Archive -Path $llamaZip -DestinationPath $llamaDir
Copy-Item (Join-Path $llamaDir "llama-server.exe") $Bin
Get-ChildItem -Path $llamaDir -Filter "*.dll" | Where-Object { $_.Name -notlike "ggml-rpc*" } | Copy-Item -Destination $Bin
Copy-Item (Join-Path $llamaDir "LICENSE-LLVM-OpenMP") (Join-Path $Bin "LICENSE-LLVM-OpenMP.txt")
Invoke-WebRequest -Uri "https://raw.githubusercontent.com/ggml-org/llama.cpp/$llamaTag/LICENSE" -OutFile (Join-Path $Bin "LICENSE-llama.cpp.txt")

foreach ($required in @("sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll", "llama-server.exe", "llama-server-impl.dll", "llama.dll", "ggml-base.dll")) {
  if (-not (Test-Path (Join-Path $Bin $required))) { throw "Missing $required in resources/bin" }
}
Remove-Item -Recurse -Force $Work
Get-ChildItem $Bin | Format-Table Name, Length
