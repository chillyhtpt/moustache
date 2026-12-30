#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# build.sh linux|windows|macos OUT : makes moustache-ears, the recognizer for Cohere and TinyASR.
#
# The engine is blood-stt, at one commit. `ears.blood` is the only file that Moustache adds.
# Linux and Windows are made on Linux (clang, lld, mingw-w64). macOS is made on a Mac.
# `blood` must be version 0.0.23. BLOOD_STT can be a folder with the source of blood-stt.
set -euo pipefail
SOURCE=https://github.com/forktheseguys/blood-stt
COMMIT=5ec10d1fa468c3d8ed7a0d167f78306585afb8a1
target=$1
mkdir -p "$2"
out=$(cd "$2" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
blood --version | grep -q '^blood 0\.0\.23 ' || { echo "blood 0.0.23 is necessary" >&2; exit 1; }

git init -q "$work/src"
git -C "$work/src" fetch -q --depth 1 "${BLOOD_STT:-$SOURCE}" "$COMMIT"
git -C "$work/src" checkout -q FETCH_HEAD
[ "$(git -C "$work/src" rev-parse HEAD)" = "$COMMIT" ]
cd "$work/src"
sed 's/^namespace moustache_ears$/namespace ears.moustache_ears/' "$here/ears.blood" > ears/moustache_ears.blood

case $target in
linux)
    BLOOD_CPU=x86-64-v3 blood --db "$work/store" build ears.moustache_ears.main -o "$out/moustache-ears" ;;
windows)
    # The script of blood-stt. It makes one file that needs only the libraries of Windows.
    bash tools/windows.sh "$out/moustache-ears.exe" ears.moustache_ears.main ;;
macos)
    sed -i.old 's/SDOT: bool = .*/SDOT: bool = true/' ears/cpu.blood && rm ears/cpu.blood.old
    BLOOD_CPU=apple-m1 blood --db "$work/store" build ears.moustache_ears.main -o "$out/moustache-ears" ;;
*) echo "linux, windows or macos" >&2; exit 2 ;;
esac
{
    echo "moustache-ears contains blood-stt ($SOURCE, commit $COMMIT), changed: the file ears/moustache_ears.blood is new."
    echo "The new file is engine/ears.blood of https://github.com/chillyhtpt/moustache."
    echo; cat NOTICE; echo; cat THIRD-PARTY.md; echo; cat LICENSE
} > "$out/moustache-ears-licenses.txt"
ls -l "$out"
