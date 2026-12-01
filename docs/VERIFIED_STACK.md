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
| macOS Platform | *Phase 4* (`objc2` / Cocoa `NSPanel`) | — | Deferred until Phase 4 (`os/macos_stub.rs` during Ph 1–3) |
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
