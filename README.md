<div align="center">

<img src="docs/assets/banner.svg" alt="Moustache. You talk. It types. On your own computer." width="100%" />

<br />

**Hold one key, talk, and release the key. Moustache types your words in any application.**<br />
Your voice stays on your own computer. There is no account and no subscription.

### [Download Moustache 3 for Windows (preview)](https://github.com/chillyhtpt/moustache/releases/tag/v3.2.0)

[![Windows](https://img.shields.io/badge/Windows-10%20and%2011%2C%20x64-5b2bd9)](https://github.com/chillyhtpt/moustache/releases/tag/v3.2.0)
[![License: MIT](https://img.shields.io/badge/license-MIT-5b2bd9)](Cargo.toml)
[![Moustache 3 on Windows](https://github.com/chillyhtpt/moustache/actions/workflows/v3-windows.yml/badge.svg)](https://github.com/chillyhtpt/moustache/actions/workflows/v3-windows.yml)

<img src="docs/assets/home.png" alt="The home page of Moustache with the numbers and the newest dictations" width="88%" />

</div>

## What Moustache does

- **Dictation in each application.** Hold <kbd>Caps Lock</kbd> and talk. Press it two times to talk without the key.
- **Clean text.** Moustache removes "um" and "uh". A small Artificial Intelligence (AI) model on your computer can correct the punctuation and use your style.
- **Your names.** The dictionary contains the names and terms that you use.
- **Snippets.** Say "my address", and Moustache types your address.
- **Meeting notes.** Moustache writes who said what, and makes notes when the meeting ends. It records only after you select "Take notes".
- **Files.** A recording or a video becomes a transcript with speakers.
- **History.** You can find each dictation again, with the words as heard.

## The Barber Shop

<img src="docs/assets/barber-shop.png" alt="The Barber Shop shows a sentence without its filler words" width="88%" />

The Barber Shop shows how Moustache trims your words. Try an example, or use your own dictation.

## Your insights

<img src="docs/assets/insights.png" alt="The insights page with the speed, the days and the applications" width="88%" />

See how fast you talk, how much time you save, and which words you say most. Only your computer knows these numbers.

## Install Moustache 3

1. Download `Moustache_3.2.0_x64-setup.exe` from the [release page](https://github.com/chillyhtpt/moustache/releases/tag/v3.2.0).
2. Close version 2 if it runs.
3. Run the file. You do not need administrator rights.
4. Follow the three steps of the setup.

The installer has no publisher certificate, so Windows SmartScreen can show a warning.
Moustache downloads its models at the first start. They need about 3 GB.

## Preview and stable version

| Version | Status | Computers |
| --- | --- | --- |
| [Moustache 3](https://github.com/chillyhtpt/moustache/releases/tag/v3.2.0) | Preview. This page shows this version. | Windows |
| [Moustache 2.4.9](https://github.com/chillyhtpt/moustache/releases/tag/v2.4.9) | Stable. | Windows, and macOS on Apple Silicon |

Moustache 3 installs next to version 2. It copies the data of version 2 one time, and does not change version 2.

## Privacy

- Speech recognition and AI run on your computer.
- The microphone is on only during a dictation, a test or a meeting that you started.
- Moustache connects to the internet to download its models and to look for updates. You can stop the search for updates in the settings.
- A report about a problem is a file on your computer. Moustache does not send it.

## Command line and Claude Code

The installer also gives you `moustache-cli`. It uses the same models and data as the application.
Select **Settings**, and then **Connect** next to "Claude Code". Claude Code can then search your meetings and transcribe files.

```
moustache-cli transcribe meeting.wav --format md --out notes.md
moustache-cli meetings list
moustache-cli status
```

## Verify a download

Each release has a file with the SHA-256 value and an attestation of its source:

```powershell
gh attestation verify .\Moustache_3.2.0_x64-setup.exe -R chillyhtpt/moustache
```

## For developers

Moustache 3 is written in [Blood](https://github.com/anomalyco/blood). Its code is in `pkg`. Read the [design document](docs/v3/DESIGN.md) first.
Moustache 2 is written in Rust, Tauri and React. Its code is in `apps` and `crates`. Read [the list of its parts](docs/VERIFIED_STACK.md).
The script `scripts/brand/make_brand.py` makes the logo, the icons and the banner.

A push to `main` publishes a new version 2. Add `[skip release]` to the commit message to prevent this.
Start the workflow "Release Moustache 3" by hand to publish version 3.

## License

MIT. The libraries and the models have their own licenses. The fonts Grandstander and Nunito Sans have the [SIL Open Font License](pkg/app/look/FONTS-LICENSE.txt).
