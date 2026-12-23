# UX study: Granola and Wispr Flow, for Moustache v3

Date: 2026-12-23. Method: public help and product pages only. Nobody logged in, ran an app or decompiled code.
Marks: [I] = inference. [2nd] = second-hand or competitor source. No mark = the cited page states it.
Limit: no screens were seen. Visual details (size, colour, animation) come only from text in the docs.

Short URLs:
- W/ = https://docs.wisprflow.ai/articles/
- G/ = https://docs.granola.ai/help-center/

## A. Craft Anything v0.7.0
- File: craft-anything-0.7.0-linux-x86_64.tar.gz. SHA256SUMS.txt check: OK. The .asc signature was not checked.
- `doctor`: healthy = true. MCP self-test answered with 31 tools. "a Chromium-based browser not found (optional; Studying websites in a live browser)". "No AI backend is set up (optional)."
- `settings-show`: deep_mode = false (clean room).
- `web-site-open` (wisprflow.ai) and `web-site-capture` (granola.ai) both stopped, exit 1:
  {"error":{"category":"engine","code":"engine_missing","message":"This needs a Chromium-based browser installed.","remediation":"Install a Chromium-based browser, then set its path in Settings -> Engines if it still isn't found.","retryable":false}}
- The first calls passed the URL as a bare argument. They were repeated with the documented options (`--url` for both sites, `--output-directory` for the capture). The result was the same engine_missing error.
- No browser was installed (task limit). Craft Anything gave NO evidence about either product. All facts below come from page fetches and search.
- To use it later: run it on a PC with Chrome or Edge. It would capture the public websites, not the desktop apps.

## B1. Wispr Flow
### Core loop
1. Click a text field. 2. Hold the key and speak. 3. Release. 4. Formatted text goes into the field that has focus at that moment. W/6409258247-starting-your-first-dictation
### Activation
- Push to talk: Mac Fn (Ctrl+Opt without Fn). Windows: the docs disagree. Two pages say Caps Lock for new users, with Ctrl+Win as the alternative (W/6391241694-use-flow-hands-free, W/2012729330-why-your-dictation-was-cancelled-tap-vs-hold-and-interrupted-starts). One page says Ctrl+Win (W/6409258247-starting-your-first-dictation).
- Hands-free: Fn+Space (Mac), Ctrl+Win+Space (Windows), a double press within 0.5 s, or a click on the resting bar. W/6391241694-use-flow-hands-free
- A tap shorter than 0.5 s cancels. A card then says to hold the key. The card shows at most twice a day and stops after 50,000 lifetime words. W/2012729330-...
- Esc cancels. The notice offers Undo, which transcribes the saved audio again and pastes it. W/6391241694-...
- Limit: 20 minutes, with a warning at 19. On the limit the audio is transcribed, not discarded. W/6391241694-...
- Up to four shortcuts per action, mouse buttons included. Changes apply at once. W/2612050838-supported-unsupported-keyboard-hotkey-shortcuts
### Bar and feedback
- States: resting, recording, processing, plus notice cards beside the bar. It follows the display with the cursor. The user drags it to an edge, or hides it for 1 hour. W/1790396454-move-and-dock-the-flow-bar-on-desktop
- A start sound plays when the microphone is really recording. W/6391241694-...
- The waveform shows that recording started. W/2012729330-...
- Plain push to talk has no stop or cancel button on the bar. W/6409258247-...
### Latency
- Stated target: full transcription and formatting within 700 ms after speech stops. https://wisprflow.ai/post/technical-challenges
- Delay notice after 4 s; failure after 35 s of stalled processing. W/4841123325-longer-dictation-sessions-now-up-to-20-minutes
- No independent measurement was found.
### Correction and learning
- Cleanup levels: None, Light (default), Medium, each with examples. Ctrl+Z reverts the paste. "Undo AI edit" in history restores the original. W/4283510616-auto-cleanup-control-how-much-flow-edits-your-dictation-beta
- Spoken self-correction: "at 2 actually 3" gives "at 3". W/5373093536-how-do-i-use-smart-formatting-and-backtrack
- Auto-add to Dictionary: watches the text box after the paste; a spelling change is added automatically. Can be off. https://wisprflow.ai/data-controls
- Context text from the active app helps to spell names; on by default. W/4678293671-feature-context-awareness
### Voice editing
- Command Mode (beta, off by default, separate key): select text, hold, say the instruction, release; the selection is replaced. With no text box, the result goes to a notification and the clipboard. W/4816967992-how-to-use-command-mode
- Transforms (beta): a shortcut rewrites the selection; then See changes, Retry, Undo. W/8068950331-how-to-use-transforms-beta
### History and failure handling
- History has Retry, Recover, Copy and Undo AI edit. Desktop audio can be retried for 14 days. A failed retry keeps the old text. W/2503460374-retry-failed-transcriptions
- "Paste last transcript" shortcut: Alt+Shift+Z (Windows). No text field: the card says so and has Copy. W/7971211038-fix-text-not-pasting-after-dictation
- Formatting failure: the unformatted transcript is pasted. W/5373093536-...
- Crash in mid-dictation: Recover is offered at the next launch. Partial result: the part is pasted. W/4984532368-fix-taking-longer-than-usual-and-transcription-errors
- A new dictation while one is processing: docs disagree. One page says it waits its turn (W/4048537120-what-to-expect-from-flow-accuracy-and-known-limitations), another says it is not queued (W/2503460374-...).
### Onboarding
- Browser sign-in, questions, privacy choice, permissions (Mac: Accessibility and microphone; Windows: microphone), microphone test, shortcut test, languages, practice dictation. It resumes at the first incomplete page. W/3152211871-setup-guide
- First question: Dictation, Notetaker or both. Setup then shows only the matching steps. W/5926242953-product-aware-onboarding-choosing-dictation-notetaker-or-both-macos (the page is about Mac)
### Notetaker (beta)
- Call detection on, automatic start off, stop at call end on, maximum 2 hours. W/9319084321-notetaker-settings-explained-beta
- With auto-start on, a card counts down 10 s; hover pauses it. A refused call does not prompt again. W/9238501024-recording-a-meeting-with-notetaker-beta
- Three views: My thoughts, Summary, Transcript. The summary never rewrites typed notes. Typed notes are left out when the note is shared. A quick summary shows first; the full one replaces it. Same page and W/9406970664-meeting-notes-and-the-editor-in-notetaker-beta
- Update Summary replaces edits to the summary (the page warns). W/9406970664-...
- The live transcript stops following when the user scrolls up; "Jump to bottom" returns. W/4091106439-the-live-transcript-in-notetaker-beta
- The bar's recording pill returns to the meeting. W/9238501024-...
- Chat about one meeting or all meetings; it says what it cannot find. W/5694642921-ask-wispr-chat-with-your-meetings-and-notes-beta
- Copy all as Markdown. W/5073796184-sharing-meeting-notes-from-notetaker-beta

## B2. Granola
### Core loop
1. Notification 1 minute before a calendar meeting, or when an app uses the microphone. 2. One click opens the call and the note, and starts transcription (G/taking-notes/notifications). 3. The user types rough notes in a blank editor, or nothing (G/taking-notes/taking-notes-in-granola). 4. When the call ends, notes are written automatically (G/taking-notes/ai-enhanced-notes). 5. The user edits, asks, or shares.
### Meeting detection, start and stop
- Granola never transcribes unless the user opened a note. Opening an upcoming meeting early starts transcription at the scheduled time. G/taking-notes/transcription
- Ad-hoc prompt when the microphone is in use; apps can be muted one by one. G/taking-notes/notifications
- Stops at call end, after 10 minutes without new speech, or at sleep. Resume adds audio to the same note. G/taking-notes/transcription
- Moving green bars show capture. A floating indicator shows when another app is in front; a click returns to the note. G/taking-notes/transcription
### AI text versus user text
- Points tied to the user's own notes are black. G/taking-notes/ai-enhanced-notes. AI text is grey: https://www.granola.ai/blog/granola-free-trial-get-started (read as a search extract, not opened).
- "My notes" stays a separate view. The user can change it and regenerate. G/taking-notes/ai-enhanced-notes
- Hover a line, click the magnifying glass: transcript quotes appear, and a quote jumps to the transcript. Same page.
- The summary is directly editable. Templates change the structure. Same page.
### Chat, sharing, delete
- Chat scope follows the view: one meeting, a folder, selected meetings, or all. AI edits have Undo and Reapply. G/getting-more-from-your-notes/chatting-with-your-meetings
- Private by default; share by person, link, folder, or Markdown copy. G/sharing/sharing-notes
- Trash keeps notes for 30 days. G/taking-notes/deleting-notes
### Onboarding
- Google, Microsoft or SSO sign-in, calendar access, microphone and system audio (Mac only; Windows needs no prompt), then a 2-minute demo meeting. G/getting-started/setting-up-granola-for-the-first-time
### Voice Typing (beta): Granola now also does dictation
- Hold Fn (Mac) or Left Ctrl+Win (Windows). Double-tap, or hold key plus Space, for hands-free. Esc cancels. Pill at the bottom. G/voice-typing/intro
- A learned word shows in the pill with Undo. G/voice-typing/spelling-names-and-terms
- Paste failure: text is copied and the pill says so. G/voice-typing/troubleshooting-dictation
- Audio is kept 24 hours for a retry. G/voice-typing/dictation-history-and-privacy
### Failure handling
- Retry button, manual regenerate, check the transcript. Generation can take a couple of minutes; a notification follows. G/troubleshooting/notes-not-generating

## C. Weaknesses and complaints
### Wispr Flow
- Bar covered controls such as Gmail's Send button. Too much automatic cleanup changed words (Wispr linked this to Auto Cleanup and says it is corrected). https://www.digitaltrends.com/computing/wispr-flow-asked-its-haters-what-was-wrong-and-more-than-700-people-answered/
- Product Hunt cons: privacy 7, complex setup 5, system integration 4, high CPU 3, resource use 3. One user reports 800 MB RAM. Reviewers ask for an offline mode. One says long text feels slow because nothing streams. https://www.producthunt.com/products/wisprflow/reviews
- Internet is needed for transcription [I, from the retry and connection pages].
### Granola
- "Speaker attribution on a four person call is still a coin flip"; names not recognised; search finds words, not meaning. https://www.producthunt.com/products/granola/reviews
- Default labels are only Me and Them; names need speaker tags for Meet, Zoom or Teams. G/taking-notes/speaker-attribution
- No audio is kept, so no replay; no import of audio files; back-to-back calls can merge. G/taking-notes/transcription
- Echo can duplicate lines in Teams on Windows. G/troubleshooting/transcription-issues
- [2nd, competitor] Sessions that captured nothing without an alert; a class action about consent (allegation). https://anarlog.so/blog/granola-ai-complaints/
- Trustpilot had no usable page (profile removed notice). G2 returned HTTP 403. No original Reddit thread was read.

## D. Ten principles for Moustache (behaviour)
1. The cursor is the product. A normal dictation never needs the main window.
2. Show "listening" only when audio is really captured. Show what happens at each state change.
3. Never lose words. Cancel, crash, failed paste and failed AI all leave a one-action way back.
4. Say the true result: pasted, copied (with the paste key), or failed (with the next step).
5. Accept speech at any time. A new dictation during processing waits its turn, or gets a clear answer.
6. AI edits are light, visible and reversible. The words as heard are always one action away.
7. Learn at the moment of correction, in the bar, with Undo. No approval queue in another page.
8. Meetings: one click to start, a constant sign of capture, automatic stop, and a warning when no sound arrives.
9. The user's notes lead. AI text looks different, links to its transcript source, and never overwrites user text or user edits without a question.
10. Ask for one thing at a time, when it is needed. First success comes before options. Settings use the user's words, not model names.

## E. Conflicts in the current UI
Paths: D = apps/desktop/src/components, T = apps/desktop/src-tauri/src, P = crates/core-platform/src.

### Defects (read in code, not run)
- Click on the idle bar does nothing. Settings and the README promise it (D/SettingsPage.tsx:281, README.md:27). Windows idle bar is click-transparent (P/hud.rs:136-139; P/os/win32/hud.rs:1139). Mac returns None (P/os/macos/hud.rs:59). No code sends HudClickAction::Start; only the receiver exists (T/orchestrator.rs:98). Principles 1, 4.
- Cancel and Esc during processing do nothing. The pill sends Cancel (P/os/win32/hud.rs:1151; mac hud.rs:61), but the state machine has no Processing + Cancel case and falls through (P/gestures.rs:218). Principles 2, 4.
- A key press during processing is dropped with no message (same fall-through). Principle 5.
- When text is only copied (no target, or an elevated window), the pill says "Finished", not "Copied, press Ctrl+V" (T/orchestrator.rs:848-852). Principle 4.
- Cancel deletes the audio at once, no Undo (T/orchestrator.rs:507-528, discard_recovery_file). Principle 3.

### Dictation
- No retry and no "as heard" text in history. rawText is in bindings.ts:630 and 648 but no component uses it. Rows offer only Copy and Delete (D/HomePage.tsx:463-474). Principles 3, 6.
- "Not polished" shows only as a history pill with a tooltip (D/HomePage.tsx:455-459). Principle 4.
- Learned words wait for Approve on the Dictionary page (D/DictionaryPage.tsx:151-203). Principle 7.
- The Home page puts banners, statistics, a test box and import before the history (D/HomePage.tsx:225-420). Principle 1.
- History tooltips show STT, AI and paste times in ms (D/HomePage.tsx:439). Principle 10.

### Meetings
- The wizard installs the Fast AI model (D/SetupWizard.tsx:70, 80). The meeting page then says automatic notes are skipped on that model (D/MeetingsPage.tsx:741-753; confirmed in T/meetings.rs:1048). The default path breaks the promised result. Principles 8, 10.
- AI notes are one read-only block. Raw Markdown shows as plain text (D/MeetingsPage.tsx:763-764; styles/app.css:974). No origin marking and no source links. Principle 9.
- "Write again" replaces the AI notes with no undo (D/MeetingsPage.tsx:640-650, 758-761). Principles 6, 9.
- The live transcript always scrolls to the end, also when the user reads back (D/MeetingsPage.tsx:454-456). Principle 9 in spirit; it takes control from the user.
- A manual start needs two clicks and a mode choice (D/MeetingsPage.tsx:171, 179-205). Principle 8.
- During a meeting, no floating indicator was found. T/meetings.rs uses the bar only for the call-end notice (1847-1880). Principle 8.
- "Listening. Text appears after each sentence." stays when no audio arrives (D/MeetingsPage.tsx:521-522). No alert was found in this view. Principle 8.
- Deleting a meeting is permanent, behind a system confirm (D/MeetingsPage.tsx:652-660). Principle 3.

### Setup and settings
- The wizard blocks on the 680 MB download before the microphone or key (D/SetupWizard.tsx:127), then asks for a style before real use (259-297). Principle 10.
- The wizard does not mention meetings. Principle 10.
- Seven settings sections, with models and polish split (D/SettingsPage.tsx:38-44). Five pages in the sidebar (App.tsx:128-134); Dictionary, Snippets and Style are all "how I write" [I]. Principle 10.

### Keep
- Capture starts at key-down (P/gestures.rs, Idle + KeyDown). The raw transcript is saved before AI and paste (T/orchestrator.rs:810). Crash recovery with audio (HomePage.tsx:302-341). Per-word undo of transcript corrections (MeetingsPage.tsx:829-878). Audio import. Voice profiles. "Asks first" for calls. Offline operation answers the largest Wispr complaint.
