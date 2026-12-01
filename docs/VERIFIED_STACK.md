# Moustache v2 — Pre-Flight Verified Stack & Model Manifest

*All crate versions, GitHub release tags, Hugging Face artifacts, and SHA-256 checksums below were verified directly against primary upstream sources on `2026-12-01`.*

---

## 1. Binding & DSP Engineering Verdicts

### `sherpa-onnx` C-API vs `sherpa-rs` vs `ort` v2
* **Verdict:** **Do NOT depend on `sherpa-rs` (`0.6.8`).**
* **Primary-Source Evidence:**
  * `thewh1teagle/sherpa-rs` `0.6.8` was last published `2025-10-05` and pins `sherpa-onnx` **`v1.12.9`**. Its `OfflineRecognizerTransducerNeMoImpl` lacks NeMo TDT `modified_beam_search` + `InitHotwords()`, and its Rust `TransducerConfig` wrapper omits `hotwords_buf` / `SherpaOnnxCreateOfflineStreamWithHotwords`.
  * Upstream `k2-fsa/sherpa-onnx` **`v2.0.3`** (`2026-11-22`) includes `OfflineTransducerModifiedBeamSearchNeMoDecoder` with `model_->IsTDT()` + `InitHotwords()`, plus `hotwords_buf`, `hotwords_buf_size`, and `SherpaOnnxCreateOfflineStreamWithHotwords` in `c-api.h`.
  * **Binding Strategy:** `crates/core-voice` loads `k2-fsa/sherpa-onnx` **`v2.0.3`** (`sherpa-onnx-v2.0.3-c-api.h` via `libloading` at runtime, linking prebuilt `-shared` libs in `resources/bin/`) for **Parakeet TDT v3**, **Whisper Turbo**, **Silero VAD v6.3** (`SherpaOnnxCreateVoiceActivityDetector`), **3D-Speaker CAM++**, and **Pyannote** diarization. Standalone **Pipecat Smart-Turn v3.2** (`input_features: [1, 80, 800]` -> `logits: [1, 1]` post-`Sigmoid`) runs on **`ort` (`2.0.0-rc.15`, `load-dynamic`)** sharing `sherpa-onnx` v2.0.3's bundled `onnxruntime` `1.28.2` (`ORT_API_VERSION >= 17`) with zero duplicate `libonnxruntime` copies.

### WebRTC AEC3 Crate Choice (Phase 3)
* **Verdict:** Use **`sonora` (`0.3.0`)** over `aec3` (`0.4.0`) and `webrtc-audio-processing` (`2.1.0`).
* **Primary-Source Evidence:**
  * `dignifiedquire/sonora` (`0.3.0`, active `2026-11-30`, **BSD-3-Clause**) is a pure-Rust port of WebRTC Audio Processing M145+M156 (including `sonora-aec3`, `sonora-ns`, `sonora-agc2`, SIMD SSE2/AVX2/NEON) requiring zero C++ `meson`/`ninja` toolchains on Windows/macOS.
  * `RubyBit/aec3-rs` (`aec3 0.4.0`) lists `NOASSERTION` license on GitHub and last updated `2026-09-17`.
  * `tonarino/webrtc-audio-processing` (`2.1.0`) is a C++ FFI wrapper requiring `meson` and `ninja` for its `bundled` Windows/macOS builds.

---

## 2. Verified Rust & Frontend Dependencies

| Layer | Package | Verified Version | Primary Source |
| :--- | :--- | :--- | :--- |
| App Shell | `tauri` / `@tauri-apps/api` | `2.13.0` | crates.io / npm (`2026-11-28`) |
| Typed IPC | `tauri-specta` | `2.0.0-rc.29` | crates.io (`2026-11-13`, `specta =2.0.0-rc.28`) |
| Storage | `rusqlite` / `rusqlite_migration` | `0.43.0` / `2.9.0` | crates.io (`bundled` SQLite + FTS5) |
| Audio I/O | `cpal` / `ringbuf` / `rubato` | `0.18.2` / `0.6.0` / `5.1.0` | crates.io |
| AEC3 (Ph 3) | `sonora` | `0.3.0` | crates.io (`BSD-3-Clause`) |
| ONNX Runtime | `ort` | `2.0.0-rc.15` | crates.io (`load-dynamic`, shares `onnxruntime` `1.28.2`) |
| Dynamic FFI | `libloading` | `0.9.1` | crates.io (targeting vendored `sherpa-onnx-v2.0.3-c-api.h`) |
| Win32 Platform | `windows` | `0.101.0` | crates.io (`2026-11-30`) |
| macOS Platform | `objc2` `0.6.5` / `objc2-*` `0.3.2` (`macos` 14.2+) | `CGEventTap`, `IOHIDSetModifierLockState`, `NSPanel`, `CALayer`, CoreAudio Process Tap |
| Text/Phonetics | `rphonetic` / `strsim` | `4.0.2` / `0.11.1` | crates.io |
| Frontend | `react` / `vite` / `tailwindcss` / `typescript` | `19.3.1` / `8.4.0` / `4.3.5` / `7.0.2` | npm |

---

## 3. Verified ONNX Model Manifest (Zero Moonshine v2)

| Tier | Role | Model & Upstream Repo / Tag | Artifact Files | Size (Bytes) | Verified SHA-256 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **A (Session-Hot)** | Frame VAD | **Silero VAD v6.3** (`snakers4/silero-vad`, tag `v6.3`) | `src/silero_vad/data/silero_vad.onnx` | `2,204,103` | `f6f4407b41e05e277e7f5cfd9b9ae957b1dfe763c6076a934734c0b448e09b31` |
| **A (Session-Hot)** | Semantic Turn | **Pipecat Smart-Turn v3.2** (`pipecat-ai/smart-turn-v3`, `main`) | `smart-turn-v3.2-cpu.onnx` | `8,679,182` | `2bb026316b14a660486a75b1733cd3fbab8c2fd0314dc9af7be49f8cca967e4f` |
| **A (Session-Hot)** | Primary 25-Lang STT + Auto-LID | **NVIDIA Parakeet TDT 0.6B v3 INT8** (`csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8` / `sherpa-onnx` `asr-models`) | `sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8.tar.bz2` *(or individual ONNX files)* | `487,211,443` | Bundle: `1495e91b59d7fc53ddca91f3431758ec99f8fa253fdb0e1e851be0f72b14b0f9`<br>encoder: `1afbe69c1ffdabee94755f42e4daf1d93549131a3da11356bda84fcef0f2c479`<br>decoder: `0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5`<br>joiner: `cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98`<br>tokens: `d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d` |
| **B (On-Demand, TTL)** | 99+ Lang Fallback STT | **Whisper Large v3 Turbo INT8** (`csukuangfj/sherpa-onnx-whisper-turbo`) | `turbo-encoder.int8.onnx`<br>`turbo-decoder.int8.onnx`<br>`turbo-tokens.txt` | `674,716,297`<br>`361,080,764`<br>`816,730` | encoder: `b02dcdf54f348741e93fe732b67d933c8dcb6735655f710640143081db38878b`<br>decoder: `20accd02388482eb3a46bd615631adfdc85e1eb2c7db9ea3f02a40ffe6b81547`<br>tokens: `b34b360dbb493e781e479794586d661700670d65564001f23024971d1f2fa126` |
| **C (Meeting-Only, TTL)** | Voiceprint Embeddings | **3D-Speaker CAM++** (`k2-fsa/sherpa-onnx`, `speaker-recongition-models`) | `3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx` | `29,596,979` | `98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5` |
| **C (Meeting-Only, TTL)** | Diarization Segmentation | **Pyannote Segmentation 3.0 INT8** (`csukuangfj/sherpa-onnx-pyannote-segmentation-3-0`) | `model.int8.onnx` | `1,540,506` | `d582f4b4c6b48205de7e0643c57df0df5615a3c176189be3fc461e9d18827b5d` |

---

## 4. Built-In Local AI Polish (verified 2026-12-01)

Sizes and SHA-256 values come from the Hugging Face tree API (`/api/models/<repo>/tree/main`, LFS `oid`). URLs pin the exact repository commit, so a moved `main` cannot change the bytes. The same values are in `crates/core-voice/src/manifest.rs`.

| Pack | Model (upstream) | File | Pinned commit | Size (bytes) | SHA-256 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Fast | `unsloth/Qwen3.5-0.8B-GGUF` (Apache-2.0, `Qwen/Qwen3.5-0.8B`) | `Qwen3.5-0.8B-Q4_K_M.gguf` | `6ab461498e2023f6e3c1baea90a8f0fe38ab64d0` | `532,517,120` | `bd258782e35f7f458f8aced1adc053e6e92e89bc735ba3be89d38a06121dc517` |
| Balanced (default) | `unsloth/Qwen3.5-2B-GGUF` (Apache-2.0, `Qwen/Qwen3.5-2B`) | `Qwen3.5-2B-Q4_K_M.gguf` | `f6d5376be1edb4d416d56da11e5397a961aca8ae` | `1,280,835,840` | `aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223` |
| Deep | `google/gemma-4-E2B-it-qat-q4_0-gguf` (Apache-2.0) | `gemma-4-E2B_q4_0-it.gguf` | `675cff42a74c774d6cb76f76d8eacb49b48c9b93` | `3,349,516,256` | `fa401b55b07ee70a54c6dae3903c783a6e65064312529ea57175cb5f8dec6634` |

Download URLs:

- `https://huggingface.co/unsloth/Qwen3.5-0.8B-GGUF/resolve/6ab461498e2023f6e3c1baea90a8f0fe38ab64d0/Qwen3.5-0.8B-Q4_K_M.gguf`
- `https://huggingface.co/unsloth/Qwen3.5-2B-GGUF/resolve/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf`
- `https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf/resolve/675cff42a74c774d6cb76f76d8eacb49b48c9b93/gemma-4-E2B_q4_0-it.gguf`

All three repositories reported `gated: false` and `license:apache-2.0` on 2026-12-01.

### llama.cpp runtime

| Item | Value |
| :--- | :--- |
| Release | `ggml-org/llama.cpp` tag **`b12900`** (published `2026-12-01T14:18:39Z`) |
| Asset | `llama-b12900-bin-win-vulkan-x64.zip` (Vulkan build, since v2.1.2) |
| Size | `40,135,059` bytes |
| SHA-256 | `7434b12aca65439475cf5c91d7cc48d08c3e4ee13ca804aaab0dc21aae9e4585` (GitHub asset digest, re-hashed locally on 2026-12-01) |
| Bundled files | `llama-server.exe`, `llama-server-impl.dll`, `llama-common.dll`, `llama.dll`, `mtmd.dll`, `ggml-base.dll`, `ggml-vulkan.dll`, `ggml-cpu-*.dll` (dynamic CPU variants), `libomp.dll` + licenses. No RPC files. |
| GPU / CPU | `ggml-vulkan.dll` and the CPU variants load at run time. Without a Vulkan driver (`vulkan-1.dll`) or device, llama.cpp skips the Vulkan backend and runs on the CPU. If the server still exits during load, Moustache retries once with `--device none` (CPU only). |
| Previous asset | `llama-b12900-bin-win-cpu-x64.zip`, SHA-256 `a42bf47b04636cc41a7bde6f3c8da2ce42435d8d8f5403123dc172aaf64316cc` (v2.1.0 - v2.1.1) |
| Fetch script | `scripts/windows/fetch-runtime.ps1` (verifies the SHA-256 before use) |

Note: the repository's "latest" release (`v1.1.0`) has no Windows binaries attached. The `bNNNNN` build releases carry them, so Moustache pins a build tag.

### Integration design (`crates/core-voice/src/local_llm.rs`)

- **Process model:** a managed `llama-server` child, started lazily on first use (and prewarmed when the user starts speaking). Only the bundled binary in `resources/bin/` is used, never one from `PATH`.
- **Network:** `--host 127.0.0.1` on a free ephemeral port picked per start. A random 256-bit token from the OS RNG is required on every request. The token goes to the child in `LLAMA_API_KEY`, not on the command line. `--offline`, `--no-webui`, `--no-slots` and `--no-mmproj` reduce the surface further.
- **No orphan processes:** on Windows the child is assigned to a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`. When Moustache exits for any reason, including a crash or a forced kill, Windows closes the job handle and kills the child. The child is also killed explicitly on idle eviction, model removal, update install, uninstall and `RunEvent::Exit`. The NSIS hooks stop any `llama-server.exe` that runs from the install folder before files change.
- **RAM hygiene:** registered in `FileModelManager` as `OnDemandTtl`. A background task unloads the model after 7 minutes idle, so baseline RAM returns to near zero.
- **Thinking disabled:** `--reasoning off`, `--reasoning-budget 0`, `--chat-template-kwargs {"enable_thinking":false}` at start, and `chat_template_kwargs.enable_thinking=false` on every request. Any `<think>` block that still appears is stripped; an unterminated one makes Moustache paste the raw text.
- **Guardrails:** temperature `0.1`, few-shot examples (an English question that is cleaned, not answered, and a Dutch self-correction), a strict system prompt (keep the speaker's language, never answer or add facts), and an output check that rejects answers (output much longer or much shorter than the input). A cold model load may take up to 10 s (separate from inference). Inference over 4 s falls back to the raw dictation, and History marks that transcript with a "Not polished" badge and the reason.

### Storage and upgrades

- Models: `app_local_data_dir()/models/` = `%LOCALAPPDATA%\com.moustache.desktop\models\`
- Database: `app_local_data_dir()/data/moustache.db` = `%LOCALAPPDATA%\com.moustache.desktop\data\moustache.db`
- Installs go to `%LOCALAPPDATA%\Moustache` (Tauri NSIS default for `installMode: currentUser`). The uninstaller and upgrades delete only the files they installed.
- v2.0 alphas kept data in `%LOCALAPPDATA%\moustache\Moustache\data\`, which is inside the install folder. v2.1 moves it once to `com.moustache.desktop` on first start, so models are never downloaded again.

## 5. Meeting Diarization (Phase 3, `crates/core-voice/src/diarization.rs`, `vbx.rs`, `speaker.rs`)

- **Bindings:** sherpa-onnx C-API **v2.0.3** (tag commit `38016c6e0622e90bf417c35e8b47e0eb805af417`), loaded at run time with `libloading`. The `#[repr(C)]` structs copy `sherpa-onnx/c-api/c-api.h` at that tag. A unit test checks sizes and offsets against values that gcc produced from the same header (x86_64).
- **v2.0.3 fields that older headers do not have:** `SherpaOnnxOfflineSpeakerSegmentationPyannoteModelConfig.window_shift_ratio` (0 = default 0.1), `SherpaOnnxFastClusteringConfig.compute_confidence`, and `SherpaOnnxOfflineSpeakerDiarizationSegment.confidence`.
- **Pipeline:** Pyannote Segmentation 3.0 INT8 + CAM++ embeddings + sherpa-onnx fast clustering (threshold `0.5`, `min_duration_on 0.3`, `min_duration_off 0.5`, the same values as the upstream v2.0.3 Python example). CPU provider, 2 threads. Both models use the `MeetingOnlyTtl` residency tier.
- **Clustering:** `sherpa-onnx v2.0.3` native `SherpaOnnxCreateOfflineSpeakerDiarization` C-API (Pyannote Segmentation 3.0 + 3D-Speaker CAM++ + calibrated fast cosine clustering, `threshold = 0.5`). The experimental `vbx` module with isotropic/identity PLDA is disabled by default (`DiarizeOptions::default().vbx = None`).
- **Voiceprint match:** cosine similarity of L2-normalised CAM++ embeddings. The default threshold is `0.55`. This value is not calibrated on Moustache audio yet.
- **Status:** the size/offset, VBx and matcher logic have unit tests on Linux. The calls into the sherpa-onnx DLL are compile-checked only. They have not run against the real DLL.

## 6. File Import and moustache-cli (v2.3.0, checked 2026-12-01)

| Item | Choice | Notes |
| :--- | :--- | :--- |
| Decoder | `symphonia` **0.6.1** (MPL-2.0, published 2026-08-13) | Features: wav, pcm, adpcm, mp3, isomp4, aac, flac, ogg, vorbis, mkv. Pure Rust, no FFmpeg. |
| Opus | not decoded by symphonia | The only Opus option (`symphonia-adapter-libopus`) wraps C libopus. Opus, MOV and WMA go through Windows Media Foundation instead. |
| Fallback | Windows Media Foundation `IMFSourceReader` (feature `media-foundation` of core-audio) | Asks the reader for 16 kHz mono 16-bit PCM; uses only Windows' own codecs. |
| File picker | `tauri-plugin-dialog` **2.9.0** + `@tauri-apps/plugin-dialog` 2.9.0 | 2.8.4 cannot be used: its `rfd` 0.17 needs an older GTK binding than tauri 2.13 (Cargo cannot link both). |
| CLI | `clap` **4.6.8** (derive, env) | Pinned below the newest 4.6.10 (released days before). |
| MCP | Own JSON-RPC 2.0 stdio server (`crates/moustache-cli/src/mcp.rs`) | Protocol versions 2025-11-25, 2025-06-18, 2025-03-26, 2024-11-05. `rmcp` 3.12.0 was 5 days old and much larger. |

Memory: decoded audio goes to a 16 kHz mono 16-bit scratch file (about 115 MB per hour), never to RAM as 48 kHz multi-channel float. Diarization of a recorded meeting reads the scratch file into RAM (about 230 MB per hour as f32), so meeting mode is limited to 3 hours; single-speaker mode streams in 30 s chunks and has no limit.

SQLite: every connection sets `busy_timeout = 5000` next to WAL, so the app and `moustache-cli` can use the database at the same time.

Packaging: `moustache-cli.exe` is a Tauri `externalBin` (`tauri.cli.conf.json`, built by `scripts/windows/build-cli.ps1`) installed next to `Moustache.exe`. It finds the sherpa-onnx and llama.cpp files in the same `resources/bin/` folder, so no DLL is duplicated. The NSIS hooks add the install folder to `HKCU\Environment\Path` (keeping the value type) and remove it on uninstall. `scripts/windows/verify-bundle.ps1` installs the package silently in CI and checks both executables, PATH add and PATH remove.

## 7. Phase 4 macOS 14.2+ Parity (`phase4-macos` / v2.4.0)

| Item | Choice | Notes |
| :--- | :--- | :--- |
| Global shortcut & Caps Lock | `CGEventTap` + `IOHIDSetModifierLockState` + lock-free `KeyboardFilter` | Same SPSC `ringbuf` worker architecture as Win32; strips `MaskAlphaShift` and clears HID Caps Lock state unless `Shift+CapsLock` or single-tap passthrough. |
| Flow Bar HUD | Non-activating `NSPanel` + CoreAnimation `CALayer` | `CanJoinAllSpaces \| FullScreenAuxiliary`, zero focus stealing, 16-bar copper waveform. |
| Focus, paste & auto-learn | `NSWorkspace` + `AXUIElement` + `NSPasteboard` `Cmd+V` + scoped 15s `AXObserver` | Clipboard-preserving `Cmd+V` with configurable settle delay; `AXValueChanged` post-paste learning capped at 15 s. |
| Meeting system audio | CoreAudio Process Tap (`CATapDescription` excluding own PID, macOS 14.2+) + `sonora` AEC3 | Real-time SPSC `ringbuf` -> `StreamingResampler` -> 16 kHz mono; ScreenCaptureKit availability note/fallback check. |
| Runtime binaries | `sherpa-onnx-v2.0.3-osx-arm64-shared-no-tts` (`611aee84500fbc8a1295c05c15afeefa74380602ddc1a212e8a703cfe76981fd`) + `llama-b12900-bin-macos-arm64` (`bdd085f886c173251c0b5eb7481581e1bab1a631dcd3a07584c5344cfda8cb5e`) | CoreML + CPU fallback for STT, Metal + CPU fallback for `llama-server`, bundled in `Contents/Resources/resources/bin/`. |
| Local dev signing | `scripts/macos/sign-local.sh` | Signs with a persistent Keychain self-signed certificate so TCC grants persist across local rebuilds without a paid Apple Developer account. |
