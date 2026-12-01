<#
.SYNOPSIS
  Downloads the pinned third-party Windows x64 runtimes into
  apps/desktop/src-tauri/resources/bin and verifies their SHA-256 checksums.

  - k2-fsa/sherpa-onnx v2.0.3 (shared, MD, no-tts): speech recognition + onnxruntime
  - ggml-org/llama.cpp b12900 (win-vulkan-x64): llama-server for Built-In Local AI
    (Vulkan GPU backend + dynamic CPU backends; falls back to CPU without a Vulkan device)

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

# llama.cpp b12900 (Vulkan x64). Digest from the GitHub release asset metadata.
# The zip loads ggml-vulkan.dll and the ggml-cpu-*.dll variants at run time, so a PC
# without a Vulkan driver uses the CPU backend automatically.
$llamaTag = "b12900"
$llamaZip = Join-Path $Work "llama.zip"
Get-Verified "https://github.com/ggml-org/llama.cpp/releases/download/$llamaTag/llama-$llamaTag-bin-win-vulkan-x64.zip" `
  "7434b12aca65439475cf5c91d7cc48d08c3e4ee13ca804aaab0dc21aae9e4585" $llamaZip
$llamaDir = Join-Path $Work "llama"
Expand-Archive -Path $llamaZip -DestinationPath $llamaDir
Copy-Item (Join-Path $llamaDir "llama-server.exe") $Bin
Get-ChildItem -Path $llamaDir -Filter "*.dll" | Where-Object { $_.Name -notlike "ggml-rpc*" } | Copy-Item -Destination $Bin
Copy-Item (Join-Path $llamaDir "LICENSE-LLVM-OpenMP") (Join-Path $Bin "LICENSE-LLVM-OpenMP.txt")
Invoke-WebRequest -Uri "https://raw.githubusercontent.com/ggml-org/llama.cpp/$llamaTag/LICENSE" -OutFile (Join-Path $Bin "LICENSE-llama.cpp.txt")

foreach ($required in @("sherpa-onnx-c-api.dll", "onnxruntime.dll", "onnxruntime_providers_shared.dll", "llama-server.exe", "llama-server-impl.dll", "llama.dll", "ggml-base.dll", "ggml-vulkan.dll", "ggml-cpu-haswell.dll")) {
  if (-not (Test-Path (Join-Path $Bin $required))) { throw "Missing $required in resources/bin" }
}
Remove-Item -Recurse -Force $Work
Get-ChildItem $Bin | Format-Table Name, Length
