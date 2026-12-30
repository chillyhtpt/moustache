#!/bin/bash
# dictate.sh APP PICTURES : gives Moustache its permissions, tests the dictation key, and dictates into TextEdit.
#
# The runner has a sound device that gives its output back as a microphone, so the test recording can be the voice.
# It runs only on a runner of GitHub, because it changes the permissions of the computer.
set -euo pipefail
APP=$1 PICTURES=$2
root=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$PICTURES"; touch "$PICTURES/began"
source "$root/scripts/macos/desk.sh"
voice=$root/pkg/app/look/test-en.wav
# Right Option. The flags are the general bit and the bit of the right key.
hold() { look key 0x3D 0x80040 on; }
release() { look key 0x3D 0x80040 off; }

end_old_copy
allow || fail "This runner does not let the test give permissions"
probe
[[ $(permissions) == *"accessibility Allowed.Yes"* ]] || fail "The permission does not count"
# The sound of the computer, as in a meeting.
(sleep 2; afplay "$voice") &
sound=$(probe sound)
wait
echo "$sound"

start_app
wait_until 30 "the window opens" has_window
sleep 6
press "Settings" || fail "There is no button for the settings"
sleep 1
press "Help and data" || fail "There is no button for help"
sleep 1
press "Start setup" || fail "The setup does not start again"
wait_until 10 "the setup opens" shows "Which languages"
press "Continue"
wait_until 10 "the step for the microphone opens" shows "Can Moustache hear you"
sleep 2
afplay "$voice"
if shows "Moustache hears you"; then echo "Yes: the microphone works"; else echo "::warning::No sound from the microphone of the runner"; fi
save_screen microphone
press "Continue" || press "Skip the test"
wait_until 10 "the step for the key opens" shows "Hold one key and talk"
press "Right Option" || fail "The key has no button"
sleep 2
hold; sleep 1; release
wait_until 10 "the dictation key works" shows "The key works"
save_screen key
press "Continue"; sleep 1
press "Finish" || true
wait_until 240 "TinyASR is here" test -s "$data/models/tinyasr/en-ru-uk.tzf.gz"
sleep 10

osascript -e 'tell application "TextEdit" to activate' -e 'tell application "TextEdit" to make new document' || fail "TextEdit does not open"
sleep 3
hold; sleep 0.8
save_screen listening
afplay "$voice"; sleep 0.5
release
written() { osascript -e 'tell application "TextEdit" to get text of document 1' | grep -qi "country"; }
for i in $(seq 1 30); do if written; then break; fi; sleep 1; done
save_screen dictated
osascript -e 'tell application "TextEdit" to get text of document 1' || true
if ! written; then look show | head -40; fail "The words are not in TextEdit"; fi
echo "Yes: Moustache wrote the words in TextEdit"
osascript -e 'tell application "TextEdit" to close every document saving no' || true
start_app --quit
wait_until 40 "Moustache ends" has_ended
[ ! -f "$marker" ] || fail "The mark stays after a normal end"
no_crash
