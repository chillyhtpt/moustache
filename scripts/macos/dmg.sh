#!/bin/bash
# dmg.sh APP OUT.dmg : a disk image with Moustache and a link to Applications.
set -euo pipefail
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
ditto "$1" "$work/Moustache.app"
ln -s /Applications "$work/Applications"
hdiutil create -volname Moustache -srcfolder "$work" -format UDZO -ov "$2"
hdiutil verify "$2"
