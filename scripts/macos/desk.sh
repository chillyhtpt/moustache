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
# A test before this one can leave its copy when it fails.
end_old_copy() { pkill -f "/Moustache.app/Contents/MacOS/Moustache" && sleep 2 || true; killall UserNotificationCenter 2> /dev/null || true; }
has_ended() { [ -z "$(copies)" ]; }

# Each start goes through `open`, as the Finder does it. Only then macOS sees Moustache as the program that asks.
start_app() { open -n "$APP" --stderr "$PICTURES/errors.txt" --args "$@"; }

# `look` reads and presses the controls through the accessibility functions of macOS, as a screen reader does.
tools=${RUNNER_TEMP:-/tmp}/moustache-look
[ -x "$tools" ] || clang -fobjc-arc -framework AppKit -framework ApplicationServices -framework CoreAudio -o "$tools" "$(dirname "${BASH_SOURCE[0]}")/look.m"
look() { "$tools" "$@" 2>> "$PICTURES/look.txt"; }
has_window() { [ "$(look windows)" -ge 1 ] 2> /dev/null; }
no_window() { ! has_window; }

shows() { look show | grep -q "$1"; }
press() { look press "$1"; }

# The first start shows the setup. The other pages come after it.
skip_setup() {
    local i
    for i in 1 2 3 4 5 6 7 8 9 10; do
        if shows "Settings"; then echo "Yes: the setup is complete"; return; fi
        press "Skip the test" || press "Finish" || press "Continue" || true
        sleep 1
    done
    look show
    fail "The setup does not end"
}

no_crash() {
    local reports
    reports=$(find "$HOME/Library/Logs/DiagnosticReports" -name 'Moustache*' -newer "$PICTURES/began" 2> /dev/null || true)
    if [ -n "$reports" ]; then head -c 6000 $reports; fail "macOS recorded a crash of Moustache"; fi
    echo "Yes: macOS recorded no crash"
}

# The switches in the settings of macOS, for exactly this build. Only an open test computer lets a script do this.
allow() {
    [ "${GITHUB_ACTIONS:-}" = true ] || { echo "Only on a runner" >&2; return 1; }
    local work; work=$(mktemp -d)
    codesign -d -r- "$APP" 2> /dev/null | sed -n 's/^.*designated => //p' > "$work/requirement"
    echo "The requirement of this build: $(cat "$work/requirement")"
    csreq -r "$work/requirement" -b "$work/requirement.bin"
    local hex; hex=$(xxd -p "$work/requirement.bin" | tr -d '\n')
    local row="'com.moustache.desktop',0,2,4,1,X'$hex',NULL,0,'UNUSED',NULL,0,$(date +%s)"
    local names="service,client,client_type,auth_value,auth_reason,auth_version,csreq,policy_id,indirect_object_identifier_type,indirect_object_identifier,indirect_object_code_identity,flags,last_modified"
    local service
    for service in kTCCServiceMicrophone kTCCServiceAudioCapture; do
        sqlite3 "$HOME/Library/Application Support/com.apple.TCC/TCC.db" "INSERT OR REPLACE INTO access($names) VALUES('$service',$row)" || return 1
    done
    sudo sqlite3 "/Library/Application Support/com.apple.TCC/TCC.db" "INSERT OR REPLACE INTO access($names) VALUES('kTCCServiceAccessibility',$row)" || return 1
}

# probe [sound] : what macOS says to the program itself.
probe() {
    rm -f "$PICTURES/probe.txt"
    open -n -W "$APP" --stderr "$PICTURES/probe.txt" --args --probe "$@" || true
    cat "$PICTURES/probe.txt"
}
permissions() { probe | grep "^permissions" || echo "no answer"; }
