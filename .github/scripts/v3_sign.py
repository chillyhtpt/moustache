"""Writes the update file of Moustache 3: v3_sign.py KEY.pem VERSION URL SETUP.exe OUT

The first line is the ECDSA P-256 signature (r and s, hexadecimal) of all bytes after it.
pkg/platform/updates.blood reads this file, and has the public key.
"""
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


if __name__ == "__main__":
    key, version, url, setup, out = sys.argv[1:]
    data = pathlib.Path(setup).read_bytes()
    body = f"version={version}\nurl={url}\nsize={len(data)}\nsha256={hashlib.sha256(data).hexdigest()}\n".encode()
    pathlib.Path(out).write_bytes(sign(key, body).encode() + b"\n" + body)
