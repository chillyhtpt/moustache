"""Shows that the list of Windows keeps its form, and that the list of the Mac has another name. It uses its own new key."""
import gzip
import hashlib
import pathlib
import subprocess
import sys
import tempfile

here = pathlib.Path(__file__).parent
work = pathlib.Path(tempfile.mkdtemp())
key = work / "test.pem"
subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", str(key)], check=True)


def is_signed(path):
    first, body = path.read_bytes().split(b"\n", 1)
    numbers = bytes.fromhex(first.decode())
    assert len(numbers) == 64
    der = b""
    for part in (numbers[:32], numbers[32:]):
        part = part.lstrip(b"\0")
        part = (b"\0" if part[0] & 0x80 else b"") + part
        der += bytes([2, len(part)]) + part
    (work / "signature").write_bytes(bytes([0x30, len(der)]) + der)
    (work / "body").write_bytes(body)
    subprocess.run(["openssl", "dgst", "-sha256", "-prverify", str(key), "-signature", str(work / "signature"), str(work / "body")], check=True)
    return body.decode()


def line(name, data, out):
    packed = (out / f"{name}.gz").read_bytes()
    assert gzip.decompress(packed) == data
    return f"file={name}|{len(data)}|{hashlib.sha256(data).hexdigest()}|{len(packed)}|{hashlib.sha256(packed).hexdigest()}|https://example.test/v1/{name}.gz\n"


# Windows: the version, each file by name, and the program as the last one.
files = {"a.ttf": b"letters", "moustache-cli.exe": b"command line", "Moustache.exe": b"program"}
(work / "files").mkdir()
for name, data in files.items():
    (work / "files" / name).write_bytes(data)
windows = work / "windows"
subprocess.run([sys.executable, str(here / "sign_release.py"), str(key), "1.2.3", "https://example.test/v1", str(work / "files"), str(windows)], check=True)
body = is_signed(windows / "moustache.txt")
assert body == "version=1.2.3\n" + "".join(line(name, data, windows) for name, data in files.items()), body
assert {f.name for f in windows.iterdir()} == {"moustache.txt"} | {f"{name}.gz" for name in files}
before = (windows / "moustache.txt").read_bytes()

# The Mac, in the same folder as the release of Windows.
app = work / "Moustache.app" / "Contents" / "MacOS"
app.mkdir(parents=True)
(app / "Moustache").write_bytes(b"program of the Mac")
subprocess.run([sys.executable, str(here / "sign_mac.py"), str(key), "1.2.3", "https://example.test/v1", str(work / "Moustache.app"), str(windows)], check=True)
body = is_signed(windows / "moustache-mac.txt")
assert body == "version=1.2.3\n" + line("Moustache.app.tar", gzip.decompress((windows / "Moustache.app.tar.gz").read_bytes()), windows), body
assert (windows / "moustache.txt").read_bytes() == before
print("Both lists have the correct form.")
