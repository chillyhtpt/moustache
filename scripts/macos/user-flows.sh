#!/bin/bash
# user-flows.sh APP PICTURES : starts and ends Moustache as a user does.
set -euo pipefail
APP=$1 PICTURES=$2
source "$(dirname "$0")/desk.sh"
mkdir -p "$PICTURES"; touch "$PICTURES/began"

start_app
wait_until 30 "Moustache runs" is_running
wait_until 30 "the window opens" has_window
sleep 3
save_screen setup
[ -f "$marker" ] || fail "Moustache runs without its mark"
first=$(copies)
start_app
sleep 4
[ "$(copies)" = "$first" ] || fail "A second start gives a second copy: $(copies)"
echo "Yes: a second start uses the first copy"
skip_setup
save_screen window
shows "macOS does not let Moustache work yet" || fail "The window does not tell that a permission is missing"
start_app --quit
wait_until 30 "Moustache ends when it is asked" has_ended
[ ! -f "$marker" ] || fail "The mark stays after a normal end"

start_app --background
wait_until 20 "Moustache starts without a window" is_running
sleep 4
no_window || fail "The start in the background opened a window"
start_app
wait_until 20 "a second start opens the window" has_window
start_app --quit
wait_until 30 "Moustache ends again" has_ended
no_crash
