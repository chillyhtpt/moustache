<div align="center">

<picture>
  <img src="docs/assets/moustache-banner.svg" alt="Moustache v2 — Local-First Voice Dictation" width="100%" />
</picture>

<br />
<br />

[![Windows CI](https://github.com/chillyhtpt/moustache/actions/workflows/ci-windows.yml/badge.svg)](https://github.com/chillyhtpt/moustache/actions/workflows/ci-windows.yml)
[![Release Workflow](https://img.shields.io/badge/release-NSIS%20per--user%20%2B%20SLSA-10b981)](https://github.com/chillyhtpt/moustache/actions/workflows/release-windows.yml)
[![Platform](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-0ea5e9)](https://github.com/chillyhtpt/moustache/actions/workflows/ci-windows.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-zinc)](Cargo.toml)

<p>
  <strong>Clean-slate Rust + Tauri v2 voice dictation desktop app.</strong><br />
  Strict zero-idle microphone capture, hardware-accelerated native Direct2D HUD pill,<br />
  NVIDIA Parakeet TDT v3 hotword biasing, Pipecat Smart-Turn v3.2, and self-learning phonetic dictionary.
</p>

<h3>
  <a href="#download--install-windows-1011">Install on Windows</a>
  <span> · </span>
  <a href="https://github.com/chillyhtpt/moustache/actions/workflows/ci-windows.yml">Latest CI Builds</a>
  <span> · </span>
  <a href="https://github.com/chillyhtpt/moustache/releases">Releases</a>
  <span> · </span>
  <a href="docs/VERIFIED_STACK.md">Verified Stack</a>
</h3>

</div>

---

## Download & Install (Windows 10/11)

Moustache v2 installs per-user into `%LOCALAPPDATA%` (`asInvoker`, no `uiAccess`, **zero UAC / admin prompt required**) and bundles `sherpa-onnx v2.0.3` + `onnxruntime 1.28.2` directly inside the installer.

### Option 1 — Latest Preview Installer (GitHub Actions CI)

1. Open the latest passing [**Windows CI** workflow run](https://github.com/chillyhtpt/moustache/actions/workflows/ci-windows.yml).
2. Under **Artifacts**, download **`moustache-windows-x64-nsis-ci`**.
3. Unzip and run the `Moustache_*_x64-setup.exe` installer (no admin approval needed).

Or pull the latest passing Windows build directly with GitHub CLI:

```powershell
gh run download --repo chillyhtpt/moustache --name moustache-windows-x64-nsis-ci --dir .\moustache-installer
```

### Option 2 — Tagged Signed Releases (`v*`)

Signed updater installers, `SHA256SUMS.txt`, and Sigstore SLSA build provenance attestations are published on tagged releases via [**GitHub Releases**](https://github.com/chillyhtpt/moustache/releases).

### First-Run Setup

1. Open the **Models** tab (or click the first-run banner in **Dictation**).
2. Download the verified Tier-A local ONNX core models (all SHA-256 verified with pause/cancel/resume):
   - **Silero VAD v6.3** (`2.2 MB`)
   - **Pipecat Smart-Turn v3.2** (`8.7 MB`)
   - **NVIDIA Parakeet TDT 0.6B v3 INT8** (`~670 MB`, 25 European languages + auto-LID + hotwords)
   - *(Optional Tier-B fallback)* **Whisper Large v3 Turbo INT8** (`~1.0 GB`, 99+ languages)
3. *(Optional)* In **Providers**, toggle **Use Anthropic for All** (or configure OpenRouter / Local Ollama). API keys are stored exclusively in **Windows Credential Manager / OS Keychain** via `keyring` — never in SQLite or logs.

---

## Key Capabilities (Phase 1 + Phase 2 Shipped on Windows)

| Capability | Design & Behavior |
| :--- | :--- |
| **Strict On-Demand Mic** | Pre-warmed SPSC `ringbuf`, SIMD `rubato` (48 kHz -> 16 kHz mono), and worker thread at launch — OS capture stream opens only while recording and closes immediately on stop. **Zero idle mic dot**, **zero Bluetooth A2DP -> HFP downgrade**. |
| **Native OS HUD Pill** | Pure Win32 `WS_EX_LAYERED \| WS_EX_TOPMOST \| WS_EX_NOACTIVATE \| WS_EX_TOOLWINDOW` + Direct2D `UpdateLayeredWindow` (`~120fps` live waveform). Zero WebView overhead, zero focus stealing, crisp Per-Monitor DPIv2 scaling. |
| **Universal Key (`Caps Lock`)** | Deterministic `CapsLockStateMachine` on isolated `WH_KEYBOARD_LL` thread: **Hold `> 250 ms`** = Push-to-Talk; **Double-Tap `<= 300 ms`** = Hands-Free (stops on tap, HUD Stop, or Smart-Turn pause); **Short Tap `< 250 ms`** cancels silently or forwards native toggle; `Shift + CapsLock` passes through normally. |
| **Local + BYOK Speech-to-Text** | Primary **Parakeet TDT v3** via direct `sherpa-onnx v2.0.3` C-API (`modified_beam_search` + `hotwords_buf`), on-demand **Whisper Turbo** for non-European languages, plus pluggable **OpenAI Transcribe**, **Deepgram**, and **ElevenLabs Scribe**. |
| **Semantic Endpointing** | **Silero VAD v6.3** (`sherpa-onnx` C-API) detects speech-to-silence transitions during Hands-Free mode and evaluates trailing 8s audio through **Pipecat Smart-Turn v3.2** (`ort` v2 `WhisperFeatureExtractor`, Slaney mel bins, calibrated Sigmoid). |
| **Context Rules & Auto-Learn** | SQLite WAL + FTS5 storage (`Domain -> Executable -> AppName` rule precedence), up to 1,000 ranked hotwords, Double Metaphone + Jaro-Winkler phonetic correction with common-word/stopword guards, dynamic snippets (`{{date}}`, `{{time}}`, `{{clipboard}}`), delayed clipboard restore (`400–600 ms`), and scoped 15s UIA post-paste correction learning. |

---

## Architecture & Workspace Layout

```text
moustache/
├── crates/
│   ├── core-platform/   # Win32 WH_KEYBOARD_LL, CapsLockStateMachine, Direct2D HUD, UIA & Paste
│   ├── core-audio/      # Strict on-demand cpal engine, lock-free SPSC ringbuf, rubato 16k resampler
│   ├── core-voice/      # sherpa-onnx v2.0.3 C-API (ASR + Silero VAD), ort v2 Smart-Turn, BYOK LLMs
│   └── core-context/    # SQLite FTS5, app rules, ranked hotwords, phonetic matcher, snippets, learn
├── apps/
│   └── desktop/         # Tauri v2 + React 19 + Vite + Tailwind v4 + typed tauri-specta IPC
├── docs/
│   └── VERIFIED_STACK.md
└── scripts/
    ├── windows/verify-per-user.ps1
    └── macos/sign-local.sh
```

See [docs/VERIFIED_STACK.md](docs/VERIFIED_STACK.md) for primary-source crate pins, ONNX artifact URLs, and SHA-256 verification manifests.

---

## Building from Source (Windows 10/11)

**Prerequisites:** Rust `1.90+` (`x86_64-pc-windows-msvc`), Node.js `22`, `pnpm 10+`.

```powershell
# 1. Fetch sherpa-onnx v2.0.3 Windows x64 shared DLLs into resources/bin/
$url = "https://github.com/k2-fsa/sherpa-onnx/releases/download/v2.0.3/sherpa-onnx-v2.0.3-win-x64-shared-MD-Release-no-tts.tar.bz2"
Invoke-WebRequest -Uri $url -OutFile sherpa.tar.bz2
tar -xjf sherpa.tar.bz2
New-Item -ItemType Directory -Force -Path apps\desktop\src-tauri\resources\bin | Out-Null
Copy-Item sherpa-onnx-v2.0.3-win-x64-shared-MD-Release-no-tts\lib\*.dll apps\desktop\src-tauri\resources\bin\
Remove-Item -Recurse -Force sherpa.tar.bz2, sherpa-onnx-v2.0.3-win-x64-shared-MD-Release-no-tts

# 2. Verify & build unsigned per-user NSIS installer
cd apps\desktop
pnpm install
pnpm typecheck && pnpm build
cargo test --workspace
pnpm tauri build --bundles nsis --config src-tauri/tauri.ci.conf.json
```

---

## Roadmap

- [x] **Phase 1 + 2 (Windows 10/11):** Clean-slate core workspace, Direct2D HUD pill, strict zero-idle audio capture, `sherpa-onnx` Parakeet + Silero VAD + `ort` Smart-Turn v3.2, BYOK Anthropic/OpenRouter/Ollama, App Rules, Phonetic Dictionary + Auto-Learn, FTS5 History, Per-User NSIS CI.
- [ ] **Phase 3 (Bot-less Meetings):** Dual-stream WASAPI process-exclude loopback + `sonora` WebRTC AEC3 + 3D-Speaker CAM++ & Pyannote Segmentation diarization + meeting notes & speaker enrollment UI.
- [ ] **Phase 4 (macOS 14.2+ & Linux Tier-2):** Native non-activating Cocoa `NSPanel` / Metal `NSView`, `CGEventTap`, CoreAudio Process Tap (`CATapDescription`), and PipeWire/Wayland backend.

---

## License

MIT — see [Cargo.toml](Cargo.toml). Built from scratch with zero GPL/stale fork dependencies.
