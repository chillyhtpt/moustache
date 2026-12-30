"""Packs the application of the Mac and writes its signed list: sign_mac.py KEY.pem VERSION ADDRESS Moustache.app OUT

OUT gets Moustache.app.tar.gz and moustache-mac.txt. The list has the same form as moustache.txt of Windows, with one file:
the complete application. The two lists have different names, so a release for the Mac never changes the list of Windows.
"""
import gzip
import pathlib
import subprocess
import sys

from sign_release import sha256, sign

PACKAGE = "Moustache.app.tar"

if __name__ == "__main__":
    key, version, address, app, out = sys.argv[1:]
    app, out = pathlib.Path(app), pathlib.Path(out)
    out.mkdir(parents=True, exist_ok=True)
    # Without the extra files of macOS for attributes. The signature is in the files themselves.
    data = subprocess.run(["tar", "-cf", "-", "-C", str(app.parent), app.name], capture_output=True, check=True,
                          env={"COPYFILE_DISABLE": "1", "PATH": "/usr/bin:/bin"}).stdout
    packed = gzip.compress(data, 9, mtime=0)
    (out / f"{PACKAGE}.gz").write_bytes(packed)
    line = f"file={PACKAGE}|{len(data)}|{sha256(data)}|{len(packed)}|{sha256(packed)}|{address}/{PACKAGE}.gz"
    body = f"version={version}\n{line}\n".encode()
    (out / "moustache-mac.txt").write_bytes(sign(key, body).encode() + b"\n" + body)
