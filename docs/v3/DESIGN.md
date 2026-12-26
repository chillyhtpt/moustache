# Moustache 3 design

Date: 2026-12-25. Status: preview releases from the branch `main`.

## Goal

Moustache 3 is a full rewrite in Blood 0.0.19.
The user speaks, and the correct words appear in the application that has the focus.
Speech recognition and Artificial Intelligence (AI) functions run on the computer of the user.

## Interaction principles

1. A normal dictation does not need the main window.
2. The bar shows "Listening" only when audio samples arrive.
3. Moustache does not lose words. A cancel, a crash, a failed paste and a failed AI step each have one recovery action.
4. The bar shows the true result: pasted, copied, or failed. A failed result shows the next step.
5. The user can start a new dictation at any time. Moustache puts it in a queue.
6. AI changes are light. The user can see the words as heard and can restore them.
7. Moustache learns a word when the user corrects it. The bar shows the word and an "Undo" action. This function is not complete. See "State of the functions".
8. One action starts a meeting. The bar shows the capture during the full meeting. The meeting stops automatically when the call ends.
9. The notes of the user come first. AI text has a different appearance and a link to its source. AI text does not replace text from the user.
10. Setup asks for one thing at a time. The first successful dictation comes before the options.

## Main window

The user chose this design on 2026-12-26: the look "Soft studio", drawn letters for headings only, a menu with three pages, the numbers on the home page, a moustache as the floating bar, and one short page with settings.

| Page | Content |
| --- | --- |
| Home | How to start, three numbers, and the newest dictations. |
| Insights | The numbers behind the home page. It opens from the numbers. |
| The Barber Shop | Examples that show how words become text. It opens from the home page. |
| History | All dictations by day, with a search and a trash. |
| Meetings | The list of meetings, and beside it the open meeting with its notes and its transcript. |
| Settings | A maximum of 10 settings, and the way to Dictionary, Snippets, Style, More settings, and Help and data. |

The menu is at the left. The state of Moustache is at the top. A new version, "Settings" and "Quit Moustache" are at the bottom.
The menu does not show a function that does not exist yet.

The brand has violet `#5b2bd9`, lime `#c9f24b` and ink `#23123f`. The logo is a moustache in a speech bubble.
Headings use Grandstander, and other text uses Nunito Sans. `scripts/brand/make_brand.py` makes the logo, the icons and the font with the marks.
The moustache of the floating bar moves with the voice. It does not move when Windows asks for less motion.

The sources of this design are Wispr Flow, Granola, Hex and the guidelines of Microsoft for settings:

- From Wispr Flow: a home page with the numbers, a page with insights, and one page for each kind of word.
- From Granola: meetings by day, the notes of the user first, and AI text with a different color and a link to its source.
- From Hex: a place to try the functions, the update and the exit in the menu, and the target application of each dictation.
- From Microsoft: one row for each setting, with the control at the right. A change has an immediate effect.

`pkg/pictures` draws each page with example data. The Windows workflow keeps pictures of these pages.

Setup has three steps: microphone, key, and first dictation. The model download runs at the same time.

## Packages

| Folder | Package | Content | C interface |
| --- | --- | --- | --- |
| `pkg/core` | `moustache` | Domain types and services | No |
| `pkg/text` | `moustache.text` | Fillers, dictionary, phonetic match, snippets, tone, learning | No |
| `pkg/flow` | `moustache.flow` | Key gestures, dictation queue, polish checks, meeting segments and notes | No |
| `pkg/store` | `moustache.store` | Database and import from version 2 | No |
| `pkg/speech` | `moustache.speech` | LiteRT-LM, sherpa-onnx, model list | Yes |
| `pkg/platform` | `moustache.platform` | Windows input, audio, paste, call detection, credentials, HTTPS | Yes |
| `pkg/ui` | `moustache.ui` | Bar and main window | No |
| `pkg/app` | `moustache.app` | Desktop entry point, worker tasks and Windows installer definition | No |
| `pkg/cli` | `moustache.cli` | Command line, Model Context Protocol (MCP) server, and the transcript of a file | No |
| `pkg/pictures` | `moustache.pictures` | Pictures of the pages for a look at the design | No |

## Engineering rules

1. Keep logic pure. Put input and output behind a service. Supply the service in `main` or in a test.
2. Write C only when Blood cannot do the task. Record the reason in the package manifest. The target is zero C files.
3. Use an enum for a state. Do not use a group of flags.
4. Name each failure in `fails`. Do not discard a failure.
5. Write each test title as a sentence.
6. Do not use the TLS or cryptography packages of Blood. They have no audit. Use WinHTTP and Windows CNG.
7. Do not log audio, dictated text, window titles or keys.

## Program structure

One owner thread holds the windows and all decisions. The other work runs on nine worker tasks.
Each worker has one channel for its jobs. All workers send their news to the owner thread through one channel.

| Worker | Work |
| --- | --- |
| Sound | Reads the microphone during a dictation and writes the sound to the disk. |
| Speech | Recognizes speech and does the AI polish. |
| Desk | Pastes text and uses the clipboard. |
| Data | Reads and writes the database. |
| Listen | Finds calls and reads the sound of a meeting. |
| Scribe | Writes the transcript and the notes of a meeting. |
| Models | Finds, downloads and deletes the models. Downloads the installer of a new version. |
| Files | Shows the file windows of Windows, reads term lists, exports meetings, and connects Claude Code. |
| Import | Writes the transcript and the notes of a sound file. |

`App` in `pkg/app/app.blood` is pure. It receives one piece of news and gives a list of work.
The tests thus use the real decisions without tasks, devices or models.
The user can stop the speech work. Each piece of work has a ticket, and Moustache ignores the result of a stopped ticket.

At the start, Moustache does these steps:

1. It imports the data of version 2, one time.
2. It closes the meetings that a crash left open.
3. It deletes old entries from the trash.
4. It looks for sound that a crash left on the disk, and offers it to the user.

At the end, Moustache stops the engines first. It closes the database last, so the database gets all words that the engines wrote.
If the database refuses the words, the user sees a message.

A recording without words stays in the recovery folder. This occurs after a crash and after a failed recognition.
The main window offers this recording again. Moustache moves the recording to the recent recordings only after the database has its words.

## Speech engines

| Engine | Runtime | Use |
| --- | --- | --- |
| Gemma 4 E2B | LiteRT-LM 0.21.0 | AI polish, meeting notes, and speech recognition when Parakeet cannot do it |
| Parakeet TDT 0.6B v3 | sherpa-onnx 2.0.3 | Default speech recognition, and word timings for meetings |

The user selected Parakeet as the default for speech on 2026-12-25. Version 3.0.0 used Gemma 4.
Version 3.0.0 also stored its default as a choice of the user. Version 3.1.0 does not read that value, so all users start with Parakeet.
LiteRT-LM replaces llama.cpp, Qwen and Whisper.
Gemma 4 accepts a maximum of 30 seconds of audio in one request. Moustache divides longer audio at pauses.
Moustache uses Gemma when Parakeet is not installed or does not know the selected language. The user can also select Gemma in Settings.
If the user selects Gemma, Parakeet continues the work when Gemma fails. If Parakeet fails, Moustache keeps the sound and offers it again.
Google publishes a FLEURS word error rate of 0.09 for Gemma 4 E2B. Google does not publish a result for Dutch.
A benchmark on 2026-12-23 compared the two engines on 120 public Dutch FLEURS recordings (21 minutes) on a GitHub processor.
Parakeet had a word error rate of 11.7% in 94 seconds. Gemma had 14.4% in 396 seconds.

## Data

On Windows only one program can use the database at a time.
The Data worker closes the file after one second without work, and the next job opens it again.
A program that finds the file in use waits for a maximum of 5 seconds.
The command line and Claude Code can thus read the data while Moustache is open.

Moustache 3 writes a new file, `moustache3.db`.
It reads the version 2 file, `moustache.db`, one time and does not change it.
Version 2.4.9 can thus continue to operate after a return to that version.
The two versions use the same data folder. The new installer uses a different program folder.

## Updates and releases

Moustache looks for an update 30 seconds after the start, and then each 6 hours. The user can stop this in Settings.
It reads one small file from the GitHub release `v3-updates`. This file has a version, an address, a size and a SHA-256.
An ECDSA P-256 signature protects the file. Windows CNG checks the signature before Moustache uses the file.
Moustache then downloads the installer and compares its SHA-256. It accepts only a higher version.
The main window shows "Install and restart". The user decides when to install. Moustache does not install during a recording.
The installer waits until Moustache ended, and then starts it again.

Do these steps to publish a new version:

1. Change the version in `pkg/core/version.blood`.
2. Push the change to `main` with `[skip release]` in the commit message.
3. Start the workflow `.github/workflows/v3-release.yml`.

The private key is the repository secret `MOUSTACHE_UPDATE_KEY`. Without this key, installed copies accept no more updates.
Version 3 is a prerelease, because the updates of version 2 read the latest normal release.

## State of the functions

Date: 2026-12-25. This table compares version 3 with version 2.4.9.

- "Done" means that the code is complete and that tests on Linux pass.
- "Partial" means that a part is missing.
- "Missing" means that version 3 does not have the function.

On 2026-12-23 all tests passed on a GitHub computer with Windows. The app started there and showed the setup window and the bar.
The command line downloaded Parakeet there and wrote the words of a recording.
On 2026-12-25 the user tested version 3.0.0 on a computer with a microphone. Dictation works in English and in Dutch.
A file name in the "Evidence" column is a test file, unless the text says something different.

| Function of version 2.4.9 | State | Evidence or missing part |
| --- | --- | --- |
| Hold the key to dictate | Done | `pkg/app/dictation_tests.blood`, `pkg/flow/gestures_tests.blood` |
| Two presses for hands-free dictation | Done | `pkg/flow/session_tests.blood` |
| Dictation during processing | Done | `pkg/app/dictation_tests.blood` |
| Cancel and restore, also during processing | Done | `pkg/app/dictation_tests.blood` |
| Recognition during a long dictation | Done | `pkg/app/dictation_tests.blood` |
| Keyboard hook, audio, paste and notification area on Windows | Done | `pkg/platform`, and the test of the user on 2026-12-25. |
| Text stays on the clipboard for a window with administrator rights | Done | `pkg/app/dictation_tests.blood`, `pkg/platform/paste_tests.blood` |
| Settings for the clipboard restore | Done | `pkg/app/window_tests.blood`, `pkg/platform/paste_tests.blood` |
| Filler words, terms and snippets | Done | `pkg/text` |
| Tone and rules for each application | Done | `pkg/text/tone_tests.blood`, `pkg/app/dictation_tests.blood` |
| Words that Moustache learns from a correction in another application | Missing | The rules are in `pkg/text/learning.blood`. The app does not read the text field. |
| Import of a term list | Done | `pkg/app/window_tests.blood` |
| AI polish on the computer, with a limit of 4 seconds | Partial | `pkg/app/dictation_tests.blood`. The real model did not run on Windows. |
| AI polish with OpenRouter or Ollama | Missing | The plan for version 3 has no cloud engine. |
| Recognition with Parakeet | Partial | `pkg/speech`. No measurement with real speech in this step. |
| More than 25 languages | Partial | Gemma replaces Whisper. The quality is not measured. |
| History and search | Done | `pkg/store/timeline_tests.blood`, `pkg/ui/timeline_tests.blood` |
| Import of the data of version 2 | Partial | `pkg/store/import_v2_tests.blood`. It did not run with the data of a real user. |
| Sound after a crash | Done | `pkg/app/dictation_tests.blood`, `pkg/platform/recovery_tests.blood` |
| Sound after a failed recognition | Done | `pkg/app/lost_sound_tests.blood`, `pkg/flow/session_tests.blood`. Only the main window offers the sound. |
| Export of saved sound as a file | Missing | The sound becomes text or stays in the recovery folder. |
| Meeting offer when a call starts | Partial | `pkg/app/meeting_tests.blood`. Only the main window shows the offer. Version 2 also shows it in the bar. |
| Meeting transcript, speakers and notes | Done | `pkg/app/meeting_tests.blood`, `pkg/flow/meeting` |
| Automatic stop when the call ends | Done | `pkg/app/meeting_tests.blood`, `pkg/flow/meeting/call_end_tests.blood` |
| Correction of the speaker of one line | Done | `pkg/ui/meeting_tests.blood`, `pkg/store/meeting_tests.blood` |
| Meeting mute that follows Teams | Missing | Moustache follows the microphone switch of Windows only. The page does not show this setting. |
| Mute button for a meeting | Done | `pkg/app/meeting_tests.blood`, `pkg/ui/bar_tests.blood`. It mutes only the recording of Moustache. The call does not change. |
| Voices that Moustache recognizes | Partial | `pkg/store/voice_tests.blood`. A voice from a file is not possible. |
| Import of a recording in the app | Done | `pkg/app/window_tests.blood`. Nobody selected a file in the real file window yet. |
| Import of a recording in the command line | Done | `pkg/cli/sound_tests.blood`. Windows reads MP3, M4A and video. The Windows workflow tests these formats. |
| Command line and MCP server | Done | `pkg/cli`. The Windows workflow starts the command line while the app is open. |
| Automatic updates | Partial | `pkg/app/updates_tests.blood`, `pkg/platform/updates_tests.blood`. Nobody did a complete update from one published version to the next. |
| Crash reports and diagnostics | Partial | The app saves a text file on the computer. It has no crash dump, no log file and no function to send the file. |
| Export of a meeting as Markdown | Done | `pkg/app/window_tests.blood`, `pkg/ui/meeting_tests.blood` |
| Term suggestions from meetings | Done | `pkg/app/window_tests.blood` |
| Usage numbers | Done | `pkg/app/window_tests.blood`, `pkg/store/dictation_tests.blood` |
| Deletion of a model in the app | Done | `pkg/app/window_tests.blood` |
| Button that connects Claude Code | Partial | `pkg/app/files_worker.blood`. It did not run on a computer with Claude Code. |
| Start with Windows | Partial | `pkg/platform/computer_tests.blood`. The Windows calls did not run. |
| Installer for one user | Partial | `scripts/windows/v3-verify-installer.ps1` installs, updates and removes Moustache on a GitHub computer. Nobody used it on the computer of a user. |

## Checks before a release

1. Run the workflow `.github/workflows/v3-windows.yml`. It passed on 2026-12-25.
2. Make the installer and test it on a clean Windows computer.
3. Test the keyboard, the microphone, the paste function and the notification area by hand.
4. Test one real Teams call from the offer to the notes.

## Known limits

- Blood is pre-alpha. A new compiler version can break the source code. The workspace pins version 0.0.19.
- Blood support for Windows is experimental. The 0.0.19 release has no Windows compiler archive.
- An open file window delays the end of the program until the user closes it.
- A meeting with much speech in the queue can delay the end of the program.
- A crash during a meeting loses the speech that has no words yet. The database keeps the words from before the crash.
- The microphone can stop during a dictation without an error from Windows. The bar shows "Listening" for a maximum of 5 seconds more. Then the dictation ends with a message.
- The recovery folder keeps the last five recent recordings for seven days. The app has no control to use them.
- The compiler needs more than 1.3 GB of memory to write the Windows code of the app or of the command line. The Linux server stopped both builds at this limit. Only the smaller programs `moustache.platform.probe.main` and `moustache.speech.check.main` gave Windows code there.
- `blood test` for `pkg/store`, `pkg/app` and `pkg/core` also exceeds this limit. Test each file of `pkg/store` and `pkg/app` separately. `pkg/core` has no tests of its own.
- The macOS version is not part of the first delivery.
