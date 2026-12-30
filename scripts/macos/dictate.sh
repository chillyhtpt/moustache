#!/bin/bash
# dictate.sh APP PICTURES : gives Moustache its permissions, tests the dictation key, and dictates into TextEdit.
#
# The microphone of the runner is silent. BlackHole is a sound device that gives its output back as a microphone, so the
# test recording is the voice. The workflow installs it. Moustache does not contain it.
# This runs only on a runner of GitHub, because it changes the permissions and the sound of the computer.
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
# As after an installation, so the setup opens. The models can stay.
rm -rf "$data/data"
allow || fail "This runner does not let the test give permissions"
look sound BlackHole || fail "There is no loopback device"
probe
[[ $(permissions) == *"accessibility Allowed.Yes"* ]] || fail "The permission does not count"
# The sound of the computer, as in a meeting.
(sleep 2; afplay "$voice") &
sound=$(probe sound)
wait
echo "$sound"

start_app
wait_until 30 "the window opens" has_window
wait_until 10 "the setup opens" shows "Which languages"
press "Continue"
wait_until 10 "the step for the microphone opens" shows "Can Moustache hear you"
sleep 2
afplay "$voice"
if shows "Moustache hears you"; then echo "Yes: the microphone works"; else fail "Moustache does not hear the recording"; fi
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
wait_until 240 "Cohere is here" test -s "$data/models/cohere-transcribe-2-nano/cohere-transcribe-2.0-nano-Q4_K_M.gguf"
sleep 10

note=$PICTURES/note.txt
: > "$note"
open -a TextEdit "$note"
in_note() { LOOK_APP=com.apple.TextEdit look "$@"; }
note_opens() { [ "$(in_note windows)" -ge 1 ] 2> /dev/null; }
wait_until 30 "TextEdit opens" note_opens
sleep 2
hold; sleep 0.8
afplay "$voice" &
sleep 1.5
save_screen listening
wait
sleep 0.5
release
written() { in_note show | grep -qi "ask what you can do for your country"; }
for i in $(seq 1 60); do if written; then break; fi; sleep 0.5; done
save_screen dictated
if ! written; then in_note show; look show | head -40; fail "The words are not in TextEdit"; fi
echo "Yes: Moustache wrote the words in TextEdit"
pkill -x TextEdit || true
start_app --quit
wait_until 40 "Moustache ends" has_ended
[ ! -f "$marker" ] || fail "The mark stays after a normal end"
no_crash
