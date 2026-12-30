# Moustache design

Date: 2026-12-26. Status: version 1.0.1.

## Goal

Moustache is a program for Windows, written in Blood 0.0.23.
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
| Tour | Five short parts about the functions. It opens after setup, and from Help and data. |
| Test my voice | A text to read, and the errors, the time and the words of each model. It opens from the recognizer in More settings. |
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

Setup has four steps: languages, microphone, key, and first dictation. The model download starts after the first step, because the languages decide which files are necessary.
After the first dictation, a tour shows the functions in five parts: talk, clean text, names, meetings, and the other pages.
The user can skip it. Each part has the function itself, such as a field for a name, so the tour does not open another page.

## Packages

| Folder | Package | Content | C interface |
| --- | --- | --- | --- |
| `pkg/core` | `moustache` | Domain types and services | No |
| `pkg/text` | `moustache.text` | Fillers, dictionary, phonetic match, snippets, tone, learning | No |
| `pkg/flow` | `moustache.flow` | Key gestures, dictation queue, polish checks, meeting segments and notes | No |
| `pkg/store` | `moustache.store` | Database, and import from the old Moustache | No |
| `pkg/speech` | `moustache.speech` | LiteRT-LM, sherpa-onnx, model list | Yes |
| `pkg/platform` | `moustache.platform` | Input, audio, paste, call detection, credentials and HTTPS for Windows and for macOS | Yes |
| `pkg/ui` | `moustache.ui` | Bar and main window | No |
| `pkg/app` | `moustache.app` | Desktop entry point, worker tasks and Windows installer definition | No |
| `pkg/cli` | `moustache.cli` | Command line, Model Context Protocol (MCP) server, and the transcript of a file | No |
| `pkg/mac` | `moustache.mac` | Entry point of the desktop application on a Mac | No |
| `pkg/maccli` | `moustache.maccli` | Entry point of the command line on a Mac | No |
| `pkg/pictures` | `moustache.pictures` | Pictures of the pages for a look at the design | No |

## Engineering rules

1. Keep logic pure. Put input and output behind a service. Supply the service in `main` or in a test.
2. Write C only when Blood cannot do the task. Record the reason in the package manifest. The target is zero C files.
3. Use an enum for a state. Do not use a group of flags.
4. Name each failure in `fails`. Do not discard a failure.
5. Write each test title as a sentence.
6. Do not use the TLS or cryptography packages of Blood. They have no audit. Use WinHTTP and Windows CNG, or NSURLSession and Security on a Mac.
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
| Models | Finds, downloads and deletes the models. Downloads the new files of an update. |
| Files | Shows the file windows of Windows, reads term lists, exports meetings, and connects Claude Code. |
| Import | Writes the transcript and the notes of a sound file. |

`App` in `pkg/app/app.blood` is pure. It receives one piece of news and gives a list of work.
The tests thus use the real decisions without tasks, devices or models.
The user can stop the speech work. Each piece of work has a ticket, and Moustache ignores the result of a stopped ticket.

At the start, Moustache does these steps:

1. It imports the data of the old Moustache, one time.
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
| Cohere Transcribe 2.0 Nano | `moustache-ears`, a separate program | Default speech recognition of the next version. One file of 335 MB has 14 languages |
| TinyASR | `moustache-ears` | A choice in Settings, with one file for each group of languages. Cohere uses these files for a language that it does not have |
| Gemma 4 E2B | LiteRT-LM 0.21.0 | AI polish, meeting notes, and speech recognition when the other models cannot do it |
| Parakeet TDT 0.6B v3 | sherpa-onnx 2.0.3 | Default speech recognition of version 1.0. The spare for Cohere and TinyASR |

The user selected Parakeet as the default for speech on 2026-12-25, and Cohere on 2026-12-30.
The runtimes are not in the installer. They come with the models, in the folder `models/libraries`. Moustache loads a runtime at its first use.
Gemma 4 accepts a maximum of 30 seconds of audio in one request. Moustache divides longer audio at pauses.
Moustache uses Gemma when no other model is installed or knows the selected language. The user can also select Gemma in Settings.
If the user selects Gemma, Cohere continues the work when Gemma fails. If the spare also fails, Moustache keeps the sound and offers it again.
Google publishes a FLEURS word error rate of 0.09 for Gemma 4 E2B. Google does not publish a result for Dutch.
A benchmark on 2026-12-23 compared the two engines on 120 public Dutch FLEURS recordings (21 minutes) on a GitHub processor.
Parakeet had a word error rate of 11.7% in 94 seconds. Gemma had 14.4% in 396 seconds.

### Cohere and TinyASR

`engine/ears.blood` uses both models through blood-stt, at one fixed commit. TinyASR is a set of small speech models of Telegram.
Moustache starts `moustache-ears` for the first dictation, and talks to it through its standard input and output. A crash of this program does not stop Moustache.
When the user has more than one language, `moustache-ears` divides the recording at each pause of 0.28 seconds or more.
The language detector gives the chance of each language for each piece. The program selects the most probable row of languages, and each change has a cost.
Then the model hears each part in its own language. This prevents that a model leaves out the sentence in the other language.
blood-stt does not give the time of a word for Cohere. Each word gets a share of the speech time, by its length.
Only one of the two models is in the memory.
`moustache-ears` needs a processor with AVX2. Without AVX2 the test recording fails, and Moustache uses Parakeet.

`pkg/speech/packs.blood` has the files of all languages. Moustache downloads only the files for the languages in the settings.
At the first start it takes the languages of the Windows display and of the keyboards. The user can change them in setup and in Settings.

An update from version 1.0 has these steps:

1. Moustache reads the old settings. Parakeet was the standard, so it changes to Cohere. A user of Gemma keeps Gemma.
2. It downloads Cohere, and compares the size and the SHA-256 of each file. The old model does the work during this time.
3. It writes the words of the recording `test-en.wav` with Cohere.
4. After a good result it deletes Parakeet, when no dictation, meeting or import runs. It never deletes Gemma.
5. After a bad result it selects Parakeet in the settings, and downloads it when it is not there. The user can select Cohere again.

A new installation and a new language get the same test. A normal start does not, because the test keeps the model in the memory.

`scripts/windows/verify-models.ps1` does this with the real version 1.0.1 on Windows: first without a connection, and then with one.
The accuracy of the models is in [BENCHMARK.md](BENCHMARK.md).

## Data

On Windows only one program can use the database at a time.
The Data worker closes the file after one second without work, and the next job opens it again.
A program that finds the file in use waits for a maximum of 5 seconds.
The command line and Claude Code can thus read the data while Moustache is open.

Moustache writes the file `moustache3.db`.
The old Moustache, which was written in Rust, used `moustache.db`. Moustache reads that file one time and does not change it.

While Moustache runs, the file `data/running.txt` has the start time and the last step. A normal end deletes this file.
The next start finds the file of a run that did not end in the normal way, and tells the user. Windows does not record each of these ends.

## Main window on Windows

Moustache takes the title bar away and draws its own buttons. `pkg/platform/win/frame.blood` gives Windows the parts of the window.
Windows still does the shadow, the round corners, the change of size and the places at the edges of the screen.

## macOS

Moustache for the Mac uses the same packages as Moustache for Windows. Only the layers of `moustache.platform` are different.
A Blood program has one `main`, so the Mac has its own entry packages: `pkg/mac` and `pkg/maccli`.
It needs a Mac with Apple silicon and macOS 14.4 or later. The meeting sound uses the process taps of Core Audio, and older versions of macOS do not have all parts of them.

The files in `pkg/platform/mac/*.m` are Objective-C and not Blood. The frameworks AppKit, AVFoundation and ServiceManagement have
only Objective-C interfaces, and a part of Core Audio needs an Objective-C block. Blood cannot call these.
These files contain no decisions. All rules are in Blood, in `pkg/platform/mac/rules.blood`, and their tests run on each system.

| Function | Windows | macOS |
| --- | --- | --- |
| Data folder | `LOCALAPPDATA` | `~/Library/Application Support/com.moustache.desktop` |
| One copy, and a second start | Mutex and window message | File lock and distributed notification |
| Dictation key | Low-level keyboard hook | Event tap. Input Monitoring gives the release of Caps Lock. |
| Microphone | WASAPI | Core Audio, and AudioConverter to 16 kHz |
| Sound of a meeting | WASAPI loopback of the speakers | Core Audio process tap of all programs except Moustache, with a private aggregate device |
| Mute switch of the microphone | Endpoint volume | Mute property of the device |
| Call detection | Audio sessions and window titles | Audio process objects and window titles |
| Paste and clipboard | `SendInput` and the clipboard | Keyboard event Command+V and NSPasteboard |
| Application in front | `GetForegroundWindow` | NSWorkspace and the accessibility interface |
| Notification area | `Shell_NotifyIcon` | NSStatusItem in the menu bar |
| Start at login | Registry | Launch agent in the application, through SMAppService |
| Light and dark | Registry | Setting `AppleInterfaceStyle` |
| Window buttons | Moustache draws them | macOS draws them at the left |
| Downloads | WinHTTP | NSURLSession, HTTPS only |
| SHA-256 and ECDSA P-256 | Windows CNG | CommonCrypto and Security |
| File windows | `GetOpenFileNameW` and `GetSaveFileNameW` | NSOpenPanel and NSSavePanel |
| MP3, M4A and video | Media Foundation | AVAssetReader |
| Languages of the user | `GetUserPreferredUILanguages` | `NSLocale` |
| Speech libraries | Download at the first use | In the application, in `Contents/Frameworks` |
| Record of a crash | Windows event log | Only the file of the last run |

The keys have other names on a Mac, because a MacBook has no right Control, Scroll Lock or Insert.
Their places are: Right Option, Right Command and F13. Caps Lock is the same.

### Permissions

macOS asks the user for these permissions. Moustache shows a button for each one in the setup, on the pages and in Settings.

| Permission | Why |
| --- | --- |
| Microphone | Dictation and meetings. |
| Accessibility | The dictation key, and the paste in other applications. |
| Input Monitoring | Only for Caps Lock. Without it, macOS does not tell the release of the key, so hold does not work and two presses do. On the test computer, macOS gave this permission together with Accessibility. |
| System Audio Recording | The voices of the other people in a meeting. macOS does not tell a program if the user allowed this. |

The test version has an ad-hoc signature, because Moustache has no Apple certificate.
Apple says that such a signature belongs to one version of the code only. macOS cannot connect a permission with the next version:
[TN3127: Inside Code Signing: Requirements](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements).
The workflow also shows this on a real Mac: the old version had the permissions for the microphone and for accessibility, and after the update macOS refused both.
The user thus gives the permissions again after each update. The application tells this.
The button "Allow" first deletes the old entry of Moustache, because its switch stays on but does not count.
A signature with a Developer ID solves this. The code does not need a change.

### Test version

`scripts/macos/bundle.sh` makes the application, and `scripts/macos/dmg.sh` makes the disk image. The workflow is `.github/workflows/macos.yml`.
macOS blocks the first start of a program without a certificate. The user allows this one program in System Settings, Privacy and Security, with "Open Anyway".
Do not tell a user to switch off this protection for the complete computer.

### Tests on a Mac

The workflow does these steps on a Mac with macOS 15, with the application from the bundle:

- `scripts/macos/user-flows.sh`: first start, setup, second start, start without a window, and a normal end.
- `scripts/macos/dictate.sh`: the dictation key, the microphone, and a dictation into TextEdit. A test device gives the recording as the voice.
- `scripts/macos/verify-update.sh`: an update with the button, from a local server with a test key.
- The command line writes the words of the test recording with Cohere, TinyASR, Parakeet and Gemma, and finds the speaker.
- `Moustache --probe` tells the answer of each service, and `--probe sound` tells how loud the microphone and the computer are.

These things need a person with a Mac: the real Caps Lock key, sleep, the questions of macOS, a real call, and the start at login after a restart.

### Updates on a Mac

The Mac reads its own list, `moustache-mac.txt`. The list `moustache.txt` for Windows does not change.
`.github/scripts/test_lists.py` tests the form of both lists. `.github/scripts/sign_mac.py` writes the list for the Mac.
The list has one file, because the signature belongs to the complete application.

1. Moustache unpacks the new application in its data folder, and checks the signature with `codesign`.
2. It moves the old application to its data folder, and moves the new application to the old place. After a problem it puts the old one back.
3. It starts the new application, saves its data and ends.
4. The new application deletes the old one.

This is not possible when the user starts Moustache from the disk image. Moustache then tells the user to move it to Applications.

## Updates and releases

Moustache looks for an update 30 seconds after the start, and then each 6 hours. The user can stop this in Settings.
It reads `moustache.txt` from the newest GitHub release. This file has a version, and the name, the size, the SHA-256 and the address of each file of the program.
An ECDSA P-256 signature protects the file. Windows CNG checks the signature before Moustache uses the file.
Moustache downloads only the files that are different from its own files, and compares each SHA-256. It accepts only a higher version.
The main window shows "Update now". The user decides when to install. Moustache does not install during a recording.

An update has these steps:

1. Moustache renames each old file, and moves the new file to its place. After a problem it puts all old files back.
2. It starts the new program. The new program waits for the end of the old one.
3. The old program saves its data and ends.
4. The new program opens its window and deletes the old files.

Do these steps to publish a new version:

1. Change the version in `pkg/core/version.blood`, and describe the changes in `docs/CHANGES.md`.
2. Push the change to `main`.
3. Start the workflow `.github/workflows/release.yml`.
4. Start the workflow `.github/workflows/windows.yml` with a lower version number. It updates that version to the new release with the button.

The private key is the repository secret `MOUSTACHE_UPDATE_KEY`. Without this key, installed copies accept no more updates.
The release `libraries-1` has the speech libraries. Installed copies download them from there, so do not delete it.

## State of the functions

Date: 2026-12-26.

- "Done" means that the code is complete and that tests on Linux pass.
- "Partial" means that a part is missing.
- "Missing" means that Moustache does not have the function yet.

On 2026-12-23 all tests passed on a GitHub computer with Windows. The app started there and showed the setup window and the bar.
The command line downloaded Parakeet there and wrote the words of a recording.
On 2026-12-25 the user tested a preview on a computer with a microphone. Dictation works in English and in Dutch.
A file name in the "Evidence" column is a test file, unless the text says something different.

| Function | State | Evidence or missing part |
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
| AI polish with OpenRouter or Ollama | Missing | Moustache has no cloud engine. |
| Recognition with Parakeet | Partial | `pkg/speech`. No measurement with real speech in this step. |
| More than 25 languages | Partial | Gemma knows them. The quality is not measured. |
| History and search | Done | `pkg/store/timeline_tests.blood`, `pkg/ui/timeline_tests.blood` |
| Import of the data of the old Moustache | Done | `pkg/store/import_v2_tests.blood` |
| Sound after a crash | Done | `pkg/app/dictation_tests.blood`, `pkg/platform/recovery_tests.blood` |
| Sound after a failed recognition | Done | `pkg/app/lost_sound_tests.blood`, `pkg/flow/session_tests.blood`. Only the main window offers the sound. |
| Export of saved sound as a file | Missing | The sound becomes text or stays in the recovery folder. |
| Meeting offer when a call starts | Partial | `pkg/app/meeting_tests.blood`. Only the main window shows the offer. |
| Meeting transcript, speakers and notes | Done | `pkg/app/meeting_tests.blood`, `pkg/flow/meeting` |
| Automatic stop when the call ends | Done | `pkg/app/meeting_tests.blood`, `pkg/flow/meeting/call_end_tests.blood` |
| Correction of the speaker of one line | Done | `pkg/ui/meeting_tests.blood`, `pkg/store/meeting_tests.blood` |
| Meeting mute that follows Teams | Missing | Moustache follows the microphone switch of Windows only. The page does not show this setting. |
| Mute button for a meeting | Done | `pkg/app/meeting_tests.blood`, `pkg/ui/bar_tests.blood`. It mutes only the recording of Moustache. The call does not change. |
| Voices that Moustache recognizes | Partial | `pkg/store/voice_tests.blood`. A voice from a file is not possible. |
| Import of a recording in the app | Done | `pkg/app/window_tests.blood`. Nobody selected a file in the real file window yet. |
| Import of a recording in the command line | Done | `pkg/cli/sound_tests.blood`. Windows reads MP3, M4A and video. The Windows workflow tests these formats. |
| Command line and MCP server | Done | `pkg/cli`. The Windows workflow starts the command line while the app is open. |
| Automatic updates | Done | `pkg/app/updates_tests.blood`, `pkg/platform/updates_tests.blood`, `scripts/windows/verify-update.ps1` |
| Crash reports and diagnostics | Partial | The app saves a text file on the computer. It has no crash dump, no log file and no function to send the file. |
| Export of a meeting as Markdown | Done | `pkg/app/window_tests.blood`, `pkg/ui/meeting_tests.blood` |
| Term suggestions from meetings | Done | `pkg/app/window_tests.blood` |
| Usage numbers | Done | `pkg/app/window_tests.blood`, `pkg/store/dictation_tests.blood` |
| Deletion of a model in the app | Done | `pkg/app/window_tests.blood` |
| Connection with Claude Code | Done | `pkg/app/files_worker.blood`, and the test of the user on 2026-12-26 |
| Start with Windows | Partial | `pkg/platform/computer_tests.blood`. The Windows calls did not run. |
| Installer for one user | Done | `scripts/windows/verify-installer.ps1` installs, replaces and removes Moustache on a GitHub computer. |

## Checks before a release

1. Run the workflow `.github/workflows/windows.yml`. It does what a user does: `scripts/windows/user-flows.ps1`.
2. Make the installer and test it on a clean Windows computer.
3. Test the keyboard, the microphone, the paste function and the notification area by hand.
4. Test one real Teams call from the offer to the notes.

## Known limits

- Blood is pre-alpha. A new compiler version can break the source code. The workspace pins version 0.0.23.
- Blood support for Windows is experimental.
- An open file window delays the end of the program until the user closes it.
- A meeting with much speech in the queue can delay the end of the program.
- A crash during a meeting loses the speech that has no words yet. The database keeps the words from before the crash.
- The microphone can stop during a dictation without an error from Windows. The bar shows "Listening" for a maximum of 5 seconds more. Then the dictation ends with a message.
- The recovery folder keeps the last five recent recordings for seven days. The app has no control to use them.
- The compiler needs more than 1.3 GB of memory to write the Windows code of the app or of the command line. The Linux server stopped both builds at this limit. Only the smaller programs `moustache.platform.probe.main` and `moustache.speech.check.main` gave Windows code there.
- `blood test` for `pkg/store`, `pkg/app` and `pkg/core` also exceeds this limit. Test each file of `pkg/store` and `pkg/app` separately. `pkg/core` has no tests of its own.
- The version for the Mac is a test version. See "macOS".
- A copy that came from version 1.0 through "Update now" keeps the uninstaller of that version. After an uninstall, the three new files stay in the folder of the program: `moustache-ears.exe`, `moustache-ears-licenses.txt` and `test-en.wav`.
