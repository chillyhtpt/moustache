"""Packs the files of the program and writes the signed list of a release: sign_release.py KEY.pem VERSION ADDRESS FILES OUT

FILES is the folder of the installed program. OUT gets NAME.gz for each file, and moustache.txt.
The first line of moustache.txt is the ECDSA P-256 signature (r and s, hexadecimal) of all bytes after it.
pkg/platform/updates.blood reads this file, and has the public key.
"""
import gzip
import hashlib
import pathlib
import subprocess
import sys


def sign(key, body):
    """OpenSSL gives DER. Windows wants r and s with 32 bytes each."""
    der = subprocess.run(["openssl", "dgst", "-sha256", "-sign", key], input=body, capture_output=True, check=True).stdout
    numbers, at = [], 2
    for _ in range(2):
        size = der[at + 1]
        numbers.append(int.from_bytes(der[at + 2:at + 2 + size], "big").to_bytes(32, "big"))
        at += 2 + size
    return b"".join(numbers).hex()


def sha256(data):
    return hashlib.sha256(data).hexdigest()


if __name__ == "__main__":
    key, version, address, files, out = sys.argv[1:]
    out = pathlib.Path(out)
    out.mkdir(parents=True, exist_ok=True)
    lines = [f"version={version}"]
    # The program is the last file, so it changes when all other files are in their place.
    for file in sorted(pathlib.Path(files).iterdir(), key=lambda f: (f.name == "Moustache.exe", f.name)):
        data = file.read_bytes()
        packed = gzip.compress(data, 9, mtime=0)
        (out / f"{file.name}.gz").write_bytes(packed)
        lines.append(f"file={file.name}|{len(data)}|{sha256(data)}|{len(packed)}|{sha256(packed)}|{address}/{file.name}.gz")
    body = ("\n".join(lines) + "\n").encode()
    (out / "moustache.txt").write_bytes(sign(key, body).encode() + b"\n" + body)
