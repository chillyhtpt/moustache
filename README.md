<div align="center">

<img src="docs/assets/banner.svg" alt="Moustache: private dictation for Windows" width="100%" />

<br />

[![Auto Release](https://github.com/chillyhtpt/moustache/actions/workflows/auto-release.yml/badge.svg)](https://github.com/chillyhtpt/moustache/actions/workflows/auto-release.yml)
[![Latest release](https://img.shields.io/github/v/release/chillyhtpt/moustache?color=E08B3C&label=download)](https://github.com/chillyhtpt/moustache/releases/latest)
[![Windows 10/11 x64](https://img.shields.io/badge/Windows-10%20%2F%2011%20x64-2D2823)](https://github.com/chillyhtpt/moustache/releases/latest)
[![macOS 14.2+ arm64](https://img.shields.io/badge/macOS-14.2%2B%20Apple%20Silicon-2D2823)](https://github.com/chillyhtpt/moustache/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-2D2823)](Cargo.toml)

**Hold one key, talk, and let go. Moustache types your words into any app.**<br />
Private dictation for Windows and macOS. Speech recognition and AI clean-up run on your own computer.<br />
No account, no subscription, no cloud.

### [Download Moustache](https://github.com/chillyhtpt/moustache/releases/latest)

</div>

---

## What Moustache does

- **Dictation in every app.** Slack, Teams, Outlook, Word, your browser, your code editor.
- **One key.** Hold <kbd>Caps Lock</kbd> to talk. Double-tap it for hands-free. You can pick another key, for example <kbd>Insert</kbd>, and it works right away.
- **Compact floating bar.** A small bar at the bottom of the screen shows when Moustache listens. Click it to start or stop. It hides during full-screen apps.
- **Clean text, instantly.** Moustache removes "um" and "uh" in about a millisecond, also with AI Polish off.
- **Built-in Local AI Polish.** A small AI model on your computer fixes punctuation and applies your style. It uses your graphics card (Vulkan) when it can, and the processor when it cannot. It keeps your language: English stays English, Dutch stays Dutch, Chinese stays Chinese, Portuguese stays Portuguese. It never answers your questions or adds facts.
- **Many languages.** 25 European languages out of the box. Add the Extra Languages Pack for 99+ languages, including Chinese, Japanese and Arabic.
- **Learns your words.** Add names and terms to the Dictionary. When you fix a word after pasting, Moustache suggests it for you.
- **Meeting notes without a bot.** Moustache takes notes of Teams, Zoom, Meet, Slack and Discord calls from your own computer, or of an in-person meeting around one microphone. It separates the speakers, recognises voices you named before, and writes notes from your own quick notes plus the transcript. When a call starts, it asks first; it never records on its own.
- **Import recordings.** Drop an audio or video file (MP3, M4A, WAV, MP4, WebM, MKV, MOV and more) on Moustache. A recorded meeting gets speaker names and notes; a voice memo or lecture gets a fast transcript. No FFmpeg needed.
- **Snippets.** Say "my address" and Moustache types the full address.
- **Styles per app.** Casual in chat, formal in email, natural in documents.

## Using Moustache from Coding Agents (CLI & MCP)

The installer puts **`moustache-cli`** next to Moustache and on your user PATH (no admin rights). It uses the same models, dictionary, voices and history as the app, and runs offline. Results go to stdout, progress and errors to stderr.

Register it once in Claude Code:

```
claude mcp add moustache -- moustache-cli mcp
```

MCP tools: `inspect_audio`, `transcribe_file`, `search_transcripts`, `list_meetings`, `get_meeting`, `get_status`.

From a terminal or script:

```
moustache-cli inspect "team call.m4a"
moustache-cli transcribe "team call.m4a" --mode meeting --format md --out notes.md
moustache-cli transcribe lecture.mp3 --mode memo --lang nl --format srt --no-save
moustache-cli meetings search "sorter" --json
moustache-cli status
```

`--format` is `md`, `json`, `srt` or `txt`. `--model` is `auto` (Parakeet for 25 European languages, Whisper Turbo for others), `parakeet` or `whisper`. Exit codes: `0` success, `1` error, `2` wrong arguments, `3` a model or the Meeting Notes Pack is missing.

## Privacy

- Your voice never leaves your computer. Speech recognition runs offline.
- Built-In Local AI runs offline on `127.0.0.1` only, with a random key per session. It stops after a few idle minutes to free memory.
- The microphone is only on while you hold the key, or while a meeting you started is running.
- Meeting audio stays on your computer. The temporary recording is deleted after the notes are written; only the text transcript is kept.
- Cloud AI is optional. If you choose OpenRouter, only the text of a dictation goes to the model you pick. Your key is stored in Windows Credential Manager.

## Install

1. Download **`Moustache_x.y.z_x64-setup.exe`** from the [latest release](https://github.com/chillyhtpt/moustache/releases/latest).
2. Run it. You do not need admin rights.
3. Follow the Setup Wizard: download the Voice Engine, check your microphone, try your key, pick a style.

Downloads to expect: Voice Engine about 680 MB, Built-In Local AI (Balanced, Qwen3.5 2B) about 1.3 GB. The Fast option (Qwen3.5 0.8B) is about 530 MB. The Gemma 4 E2B option is about 3.4 GB.

## AI Polish options

| Option | Where it runs | Needs |
| --- | --- | --- |
| Off | Nothing to run | Nothing. Fastest. |
| **Built-In Local AI** (recommended) | Your computer | One-click download. No Ollama, no account. |
| OpenRouter | Cloud | An OpenRouter key. One key for Claude, GPT, DeepSeek and others. |
| Ollama | Your computer | Ollama installed and running. |

If the AI takes longer than 4 seconds, Moustache pastes your words without changes. You never wait for the AI.

## Updates

Moustache checks for updates at startup and every 12 hours. When an update is ready, you see "Update available" in the sidebar. Click **Update & Restart**. Every update is signed and verified before it installs.

Your models, history and settings are kept in `%LOCALAPPDATA%\com.moustache.desktop`. Updates never download your models again.

## Uninstall

Use **Settings > Updates & Uninstall > Uninstall Moustache**, or Windows **Settings > Apps > Installed apps**. To also remove your models and history, select **Delete the application data** in the uninstaller.

## Verify a download

Each release includes `SHA256SUMS.txt` and a Sigstore build attestation:

```powershell
gh attestation verify .\Moustache_2.1.0_x64-setup.exe -R chillyhtpt/moustache
```

## For developers

Moustache is Rust + Tauri 2 + React. See [docs/VERIFIED_STACK.md](docs/VERIFIED_STACK.md) for pinned versions, model checksums and the llama.cpp integration.

```powershell
pwsh ./scripts/windows/fetch-runtime.ps1   # sherpa-onnx + llama.cpp into resources/bin
cd apps/desktop
pnpm install
pnpm tauri dev
```

Checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets`, `cargo test --workspace`, `pnpm typecheck`, `pnpm build`.

Releases: every push to `main` that changes code builds, signs and publishes a new patch release. Add `[skip release]` to a commit message to skip it. Run the **Auto Release** workflow by hand for a minor or major release.

### Suggested GitHub settings

- **Description:** Private dictation for Windows. Hold one key, talk, done. Built-in local AI polish, no account, no cloud.
- **Topics:** `dictation`, `voice-to-text`, `speech-to-text`, `windows`, `tauri`, `rust`, `local-ai`, `llama-cpp`, `whisper`, `parakeet`, `privacy`, `offline`

## License

MIT. Third-party runtimes (sherpa-onnx, onnxruntime, llama.cpp) and models keep their own licenses. All bundled AI models are Apache-2.0.
