[![BloodPkg](https://bloodpkg.org/badge/chillyhtpt/moustache.svg)](https://bloodpkg.org/pkg/chillyhtpt/moustache/)

<div align="center">

<img src="docs/assets/banner.svg" alt="Moustache. You talk. It types. On your own computer." width="100%" />

<br />

**Hold one key, talk, and release the key. Moustache types your words in any application.**<br />
Your voice stays on your own computer. There is no account and no subscription.

### [Download Moustache for Windows](https://github.com/chillyhtpt/moustache/releases/latest)

[![Release](https://img.shields.io/github/v/release/chillyhtpt/moustache?color=5b2bd9)](https://github.com/chillyhtpt/moustache/releases/latest)
[![Windows](https://img.shields.io/badge/Windows-10%20and%2011%2C%20x64-5b2bd9)](https://github.com/chillyhtpt/moustache/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-5b2bd9)](LICENSE)

<img src="docs/assets/home.png" alt="The home page of Moustache with the numbers and the newest dictations" width="88%" />

</div>

## What Moustache does

- **Dictation in each application.** Hold <kbd>Caps Lock</kbd> and talk. Press it two times to talk without the key.
- **Clean text.** Moustache removes "um" and "uh". A small Artificial Intelligence (AI) model on your computer can correct the punctuation and use your style.
- **Your names.** The dictionary contains the names and terms that you use.
- **Snippets.** Say "my address", and Moustache types your address.
- **Meeting notes.** Moustache writes who said what, and makes notes when the meeting ends. It records only after you select "Take notes".
- **Files.** A recording or a video becomes a transcript with speakers.
- **Your voice, your model.** The page "Test my voice" shows which speech model makes the fewest errors with your voice.
- **History.** You can find each dictation again, with the words as heard.

## The Barber Shop

<img src="docs/assets/barber-shop.png" alt="The Barber Shop shows a sentence without its filler words" width="88%" />

The Barber Shop shows how Moustache trims your words. Try an example, or use your own dictation.

## Your insights

<img src="docs/assets/insights.png" alt="The insights page with the speed, the days and the applications" width="88%" />

See how fast you talk, how much time you save, and which words you say most. Only your computer knows these numbers.

## Install Moustache

1. Download the file that ends with `setup.exe` from the [newest release](https://github.com/chillyhtpt/moustache/releases/latest).
2. Run the file. Moustache opens by itself. You do not need administrator rights.
3. Follow the four steps of the setup. The first step asks which languages you speak.

The installer has no publisher certificate, so Windows SmartScreen can show a warning.
Moustache downloads its models at the first start. They need about 3 GB.

Moustache looks for a new version by itself. Select "Update now" to install it. This takes a few seconds.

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
gh attestation verify .\Moustache_1.1.0_x64-setup.exe -R chillyhtpt/moustache
```

## For developers

Moustache is written in [Blood](https://github.com/anomalyco/blood). Its code is in `pkg`. Read the [design document](docs/DESIGN.md) first.
The script `scripts/brand/make_brand.py` makes the logo, the icons and the banner.

Start the workflow "Release" by hand to publish the version in `pkg/core/version.blood`. It first does the tests of a user on a Windows computer.

## License

MIT. The libraries and the models have their own licenses. Cohere Transcribe and TinyASR run in the separate program `moustache-ears`. Its source is in `engine`, and its licenses are in `moustache-ears-licenses.txt` next to the program.
The test recording `test-en.wav` is a part of the inaugural address of John F. Kennedy in 1961. It is in the public domain. The fonts Grandstander and Nunito Sans have the [SIL Open Font License](pkg/app/look/FONTS-LICENSE.txt).
