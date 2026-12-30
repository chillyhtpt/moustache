#!/bin/bash
# verify-update.sh OLD.app RELEASE PICTURES : updates an old test build with the button in the window.
#
# RELEASE has moustache-mac.txt and Moustache.app.tar.gz, signed with a test key. The old test build has that key and the
# address https://localhost:8443. For this test only, the runner trusts a new certificate for that address.
# It runs only on a runner of GitHub, because it changes the certificates and the permissions of the computer.
set -euo pipefail
[ "${GITHUB_ACTIONS:-}" = true ] || { echo "Only on a runner" >&2; exit 2; }
place=$HOME/Applications
APP=$place/Moustache.app PICTURES=$3
here=$(cd "$(dirname "$0")" && pwd)
source "$here/desk.sh"
mkdir -p "$PICTURES" "$place"; touch "$PICTURES/began"
rm -rf "$APP"
ditto "$1" "$APP"

work=$(mktemp -d)
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -keyout "$work/tls.key" -out "$work/tls.pem" -subj /CN=localhost \
    -addext subjectAltName=DNS:localhost -addext extendedKeyUsage=serverAuth 2> /dev/null
sudo security add-trusted-cert -d -r trustRoot -k /Library/Keychains/System.keychain "$work/tls.pem"
python3 - "$2" "$work" << 'PYTHON' &
import functools, http.server, ssl, sys
serve = functools.partial(http.server.SimpleHTTPRequestHandler, directory=sys.argv[1])
server = http.server.ThreadingHTTPServer(("localhost", 8443), serve)
tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
tls.load_cert_chain(sys.argv[2] + "/tls.pem", sys.argv[2] + "/tls.key")
server.socket = tls.wrap_socket(server.socket, server_side=True)
server.serve_forever()
PYTHON
server=$!
trap 'kill $server' EXIT
wait_until 20 "the test server answers" curl -fsS -o "$work/list" https://localhost:8443/moustache-mac.txt

# What macOS says to the program itself about its permissions.
permissions() {
    rm -f "$work/probe.txt"
    open -n -W "$APP" --stderr "$work/probe.txt" --args --probe || true
    grep "^permissions" "$work/probe.txt" || echo "no answer"
}
# The switch in the settings of macOS, for exactly this build. Only the open test computer lets a script do this.
allow() {
    codesign -d -r- "$APP" 2> /dev/null | sed -n 's/^.*designated => //p' > "$work/requirement"
    echo "The requirement of this build: $(cat "$work/requirement")"
    csreq -r "$work/requirement" -b "$work/requirement.bin"
    local hex; hex=$(xxd -p "$work/requirement.bin" | tr -d '\n')
    local row="'com.moustache.desktop',0,2,4,1,X'$hex',NULL,0,'UNUSED',NULL,0,$(date +%s)"
    local names="service,client,client_type,auth_value,auth_reason,auth_version,csreq,policy_id,indirect_object_identifier_type,indirect_object_identifier,indirect_object_code_identity,flags,last_modified"
    sqlite3 "$HOME/Library/Application Support/com.apple.TCC/TCC.db" "INSERT OR REPLACE INTO access($names) VALUES('kTCCServiceMicrophone',$row)" || return 1
    sudo sqlite3 "/Library/Application Support/com.apple.TCC/TCC.db" "INSERT OR REPLACE INTO access($names) VALUES('kTCCServiceAccessibility',$row)" || return 1
}
echo "Before a permission: $(permissions)"
if allow; then echo "With the permissions, before the update: $(permissions)"; else echo "This runner does not let the test give permissions"; fi

version() { "$APP/Contents/MacOS/moustache-cli" --version; }
before=$(version)
start_app
wait_until 30 "the window opens" has_window
skip_setup
wait_until 180 "Moustache shows the new version" shows "Update to"
save_screen update-ready
old=$(copies)
press "Update to" || fail "The button does not work"
is_replaced() { local now; now=$(copies); [ -n "$now" ] && [ "$now" != "$old" ] && ! grep -qw "$old" <<< "$now"; }
wait_until 60 "the new copy runs and the old copy ended" is_replaced
wait_until 40 "the new copy shows its window" has_window
sleep 5
save_screen update-done
after=$(version)
echo "Before: $before, after: $after"
[ "$before" != "$after" ] || fail "The version did not change"
codesign --verify --deep --strict "$APP" || fail "The signature of the new application is not correct"
[ ! -e "$data/updates/old.app" ] || fail "The old application stays"
if shows "without its last steps"; then fail "The update looks like a crash"; fi
echo "After the update: $(permissions)"
start_app --quit
wait_until 40 "the new copy ends" has_ended
no_crash
