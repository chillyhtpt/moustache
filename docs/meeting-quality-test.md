# Meeting quality test

This document describes four tests for the meeting feature.
Run the tests in this order: benchmark, auto-stop, held-out meeting, crash report.
All tests run on your PC. No audio or transcript leaves your PC during a test.

## Benchmark (problems 2 and 3)

The benchmark script runs eight set-ups on one recorded meeting folder.
Each set-up runs speech-to-text and the post-call improvement steps.
The script measures each run against a reference transcript.

### What you need installed

The benchmark needs these models. Install them in the app: Settings > Voice & AI Models.

1. Install Parakeet TDT v3. This model is the baseline.
2. Install Whisper Large v3 Turbo.
3. Install Qwen3.5 2B.
4. Install Gemma 4 E2B.
5. Install the speaker diarization models. Set-ups 1 and 5 time diarization.

If a model is not installed, the script skips the set-ups that need it.
The script writes a message in the summary for each skipped set-up.

### Steps

1. Open PowerShell on your PC.
2. Go to the folder that contains the script. Use the path to your repository copy.
3. Run the script with the default values:
   `powershell -ExecutionPolicy Bypass -File .\scripts\bench-meeting.ps1`
4. Wait until the script prints "Done". Do not close the window during the run.
5. Open the output folder. Its path is on the clipboard.

The script uses these default values. Pass a parameter to change one.

- `-MeetingDir`: the meeting folder, `%LOCALAPPDATA%\com.moustache.desktop\meetings\20`.
- `-Reference`: the reference transcript, `%USERPROFILE%\claude-work\transcript-compare\wispr.txt`.
- `-Attendees`: Emiel, Noah, Julian, Nick, Andreas.
- `-Lang`: nl.
- `-Cli`: the path to moustache-cli.exe. The script looks in the app install folder, then in PATH.

### Time

The run time depends on the length of the meeting and on your PC.
The script records the wall time of each set-up in the summary.
Plan extra time for the LLM set-ups, which run after the speech-to-text steps.

### Results

The script writes the results to a new folder named `bench-<yyyyMMdd-HHmm>`.
The folder contains these files:

- `summary.md`: one table row for each set-up.
- `summary.csv`: the same rows in CSV format.
- `<setup>.json`: the full result of one set-up.
- `<setup>.transcript.md`: the transcript of one set-up.
- `<setup>.stderr.log`: the error output of one set-up.

The JSON files contain short text from transcript corrections.

Send summary.md and the JSON files back. Do not send the audio or the transcripts if the meeting content is confidential.

## Auto-stop test (problem 1)

This test checks that recording stops after a Teams call ends.
Run the test two times: once with the Teams API on, and once with the Teams API off.

### Steps for each run

1. Open Teams.
2. Go to Settings > Privacy > Third-party app API > Manage API.
   The path starts at Teams > Settings.
3. Turn the API on for the first run. Turn the API off for the second run.
4. Open Moustache.
5. Go to the Meetings page.
6. Start notes.
7. Join a Teams test call.
8. Talk for 1 minute.
9. Hang up.
10. Write down the time of hang-up.
11. Check that recording stops within N + 15 seconds.
    N is the value of Settings > Meetings silence seconds. The default is 60.
12. Open PowerShell.
13. Run this command to read the call-end lines from the newest log file:
    `Get-ChildItem "$env:LOCALAPPDATA\com.moustache.desktop\logs\moustache-*.log" | Sort-Object LastWriteTime | Select-Object -Last 1 | Select-String 'call-end:'`

### Expected log lines

With the Teams API on, expect these lines in this order:

1. `call-end: auto-stop tracking started`
2. `call-end: Teams API meetingState.isInMeeting changed`
3. `call-end: auto-stop armed signal=teams-api`
4. `call-end: auto-stop; stopping the meeting`

With the Teams API off, expect these lines:

1. `call-end: auto-stop tracking started`
2. `call-end: auto-stop armed signal=app-session` or `call-end: auto-stop armed signal=silence`
3. `call-end: auto-stop; stopping the meeting`

### Silence check

1. Join a Teams test call.
2. Stay silent for 30 seconds.
3. Run the command in step 13 again.
4. Check that no `armed` line appears in the log.

### Keep recording button

1. Start a call with notes running.
2. Wait until the Keep recording button appears.
3. Click Keep recording once.
4. Check that recording continues after the button click.

## Held-out meeting

Use a new Dutch Teams meeting that the benchmark did not use.

1. Record one more Dutch Teams meeting with notes running.
2. Open File Explorer.
3. Go to `%LOCALAPPDATA%\com.moustache.desktop\meetings`.
4. Copy the folder for the new meeting before the app deletes it after processing.
5. Keep the copied folder. Do not delete it.
6. Make a reference transcript of the meeting in a plain text file.
7. Run the script with the copied folder:
   `powershell -ExecutionPolicy Bypass -File .\scripts\bench-meeting.ps1 -MeetingDir "<path to the copied folder>" -Reference "<path to the reference file>"`
8. Send summary.md and the JSON files back. Do not send the audio or the transcripts if the meeting content is confidential.

## Crash report

Crash dumps are off by default. They are opt-in.

1. Open Moustache.
2. Go to Settings > Diagnostics.
3. Click Send crash report.
4. Read the preview. Check that it contains no content you do not want to share.
5. Send the report only when you agree with the preview.

The crash report goes to the private repository chillyhtpt/moustache-crashes.
