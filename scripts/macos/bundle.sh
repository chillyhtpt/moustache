#!/bin/bash
# bundle.sh PROGRAMS EARS OUT : makes OUT/Moustache.app with an ad-hoc signature. It runs on a Mac.
#
# PROGRAMS has Moustache and moustache-cli, and EARS has moustache-ears and its licences. The speech libraries come from
# pkg/speech/native/macos (see .github/scripts/native.py). VERSION can give another version number for a test.
#
# The signature has no certificate. macOS then needs the user to allow the first start, and the permissions belong to one
# version only. See "macOS" in docs/DESIGN.md.
set -euo pipefail
programs=$1
ears=$2
out=$3
root=$(cd "$(dirname "$0")/../.." && pwd)
version=${VERSION:-$(sed -n 's/.*VERSION: str = "\(.*\)".*/\1/p' "$root/pkg/core/version.blood")}
app=$out/Moustache.app
rm -rf "$app"
mkdir -p "$app/Contents/"{MacOS,Resources,Frameworks,Library/LaunchAgents}

cp "$programs/Moustache" "$programs/moustache-cli" "$ears/moustache-ears" "$app/Contents/MacOS/"
chmod 755 "$app/Contents/MacOS/"*
cp "$root/pkg/app/look/"* "$app/Contents/Resources/"
cp "$root/LICENSE" "$app/Contents/Resources/LICENSE.txt"
cp "$ears/moustache-ears-licenses.txt" "$app/Contents/Resources/"
libraries=$root/pkg/speech/native/macos
cp "$libraries/liblitert-lm.so" "$libraries/libsherpa-onnx-c-api.dylib" "$libraries/libonnxruntime.dylib" "$app/Contents/Frameworks/"
sed "s/@VERSION@/$version/" "$root/scripts/macos/Info.plist" > "$app/Contents/Info.plist"
cp "$root/scripts/macos/com.moustache.desktop.start.plist" "$app/Contents/Library/LaunchAgents/"
plutil -lint -s "$app/Contents/Info.plist" "$app/Contents/Library/LaunchAgents/"*.plist

icons=$(mktemp -d)/Moustache.iconset
mkdir -p "$icons"
for size in 16 32 128 256; do
    sips -z $size $size "$root/pkg/app/look/window.png" --out "$icons/icon_${size}x${size}.png" > /dev/null
    if [ $size != 256 ]; then sips -z $((size * 2)) $((size * 2)) "$root/pkg/app/look/window.png" --out "$icons/icon_${size}x${size}@2x.png" > /dev/null; fi
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/Moustache.icns"

# From the inside to the outside, because the signature of the application covers the other ones.
for file in "$app/Contents/Frameworks/"* "$app/Contents/MacOS/moustache-ears" "$app/Contents/MacOS/moustache-cli"; do
    codesign --force --sign - --timestamp=none "$file"
done
codesign --force --sign - --timestamp=none --identifier com.moustache.desktop "$app"
codesign --verify --deep --strict "$app"
echo "$app, version $version"
