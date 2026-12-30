# The common parts of the tests on a Mac with a screen. Use it with `source`. `APP` is the application, and `PICTURES` is
# the folder for the pictures.
data="$HOME/Library/Application Support/com.moustache.desktop"
marker=$data/data/running.txt
program=$APP/Contents/MacOS/Moustache

fail() { save_screen failed; echo "::error::$1"; exit 1; }

save_screen() { screencapture -x "$PICTURES/$1.png" || echo "No picture of the screen: $1"; }

# wait_until SECONDS TEXT COMMAND...
wait_until() {
    local end=$((SECONDS + $1)) what=$2
    shift 2
    while ! "$@"; do
        if [ $SECONDS -ge $end ]; then fail "Not in time: $what"; fi
        sleep 0.5
    done
    echo "Yes: $what"
}

copies() { pgrep -f "^$program" || true; }
is_running() { [ -n "$(copies)" ]; }
has_ended() { [ -z "$(copies)" ]; }

# Each start goes through `open`, as the Finder does it. Only then macOS sees Moustache as the program that asks.
start_app() { open -n "$APP" --stderr "$PICTURES/errors.txt" --args "$@"; }

has_window() { [ "$(osascript -e 'tell application "System Events" to count windows of process "Moustache"' 2>> "$PICTURES/osascript.txt")" -ge 1 ] 2> /dev/null; }
no_window() { ! has_window; }

# on_window show : each text in the window.  on_window press TEXT : the first button with this text in its name.
on_window() {
    osascript - "$@" 2>> "$PICTURES/osascript.txt" << 'SCRIPT'
on run argv
    set found to ""
    tell application "System Events" to tell process "Moustache"
        repeat with one in (entire contents of window 1)
            set said to ""
            try
                set said to (description of one) as text
            end try
            try
                set said to said & " " & (name of one as text)
            end try
            try
                set said to said & " " & (value of one as text)
            end try
            if item 1 of argv is "show" then
                set found to found & said & linefeed
            else if (role of one is "AXButton") and said contains (item 2 of argv) then
                perform action "AXPress" of one
                return "pressed"
            end if
        end repeat
    end tell
    return found
end run
SCRIPT
}
shows() { on_window show | grep -q "$1"; }
press() { [ "$(on_window press "$1")" = pressed ]; }

# The first start shows the setup. The other pages come after it.
skip_setup() {
    local i
    for i in 1 2 3 4 5 6 7 8 9 10; do
        if shows "Settings"; then echo "Yes: the setup is complete"; return; fi
        press "Skip the test" || press "Finish" || press "Continue" || true
        sleep 1
    done
    on_window show
    fail "The setup does not end"
}

no_crash() {
    local reports
    reports=$(find "$HOME/Library/Logs/DiagnosticReports" -name 'Moustache*' -newer "$PICTURES/began" 2> /dev/null || true)
    if [ -n "$reports" ]; then head -c 6000 $reports; fail "macOS recorded a crash of Moustache"; fi
    echo "Yes: macOS recorded no crash"
}
