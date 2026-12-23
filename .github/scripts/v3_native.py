"""Gets the native libraries of Moustache 3, and the model of one engine: v3_native.py [gemma|parakeet MODEL_ROOT]

On Windows it puts the DLL files in RUNNER_TEMP/native.

The addresses and the SHA-256 values come from pkg/speech/catalog.blood, so there is one list.
"""
import hashlib
import os
import pathlib
import re
import subprocess
import sys
import tarfile
import tempfile
import zipfile

text = pathlib.Path("pkg/speech/catalog.blood").read_text(encoding="utf-8")
temp = pathlib.Path(os.environ.get("RUNNER_TEMP") or tempfile.mkdtemp())


def get(url, sha256, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", str(path), url], check=True)
    with path.open("rb") as file:
        found = hashlib.file_digest(file, "sha256").hexdigest()
    if found != sha256:
        raise SystemExit(f"Wrong SHA-256: {url}")


windows = os.name == "nt"
native = temp / "native" if windows else pathlib.Path("pkg/speech/native/linux").resolve()
libraries = native if windows else native / "lib"
libraries.mkdir(parents=True, exist_ok=True)
archives = re.findall(r'platform: \.' + ("Windows" if windows else "Linux") + r'.*?url: "(.*?)".*?sha256: "(.*?)".*?files: \[(.*?)\]', text, re.S)
if len(archives) != 2:
    raise SystemExit("The catalog has another form")
for url, sha256, files in archives:
    archive = temp / url.rsplit("/", 1)[1]
    get(url, sha256, archive)
    wheel = archive.suffix == ".whl"
    opened = zipfile.ZipFile(archive) if wheel else tarfile.open(archive)
    for name in re.findall(r'"(.*?)"', files):
        data = opened.read(name) if wheel else opened.extractfile(name).read()
        (libraries / name.rsplit("/", 1)[1]).write_bytes(data)
# The link files contain an absolute path, because the tests run in another folder.
for name in () if windows else ("liblitert-lm.so", "libsherpa-onnx-c-api.so"):
    subprocess.run(["llvm-ifs", "--input-format=ELF", f"--output-elf={native / name}",
                    f"--soname={native / 'lib' / name}", str(native / "lib" / name)], check=True)

if len(sys.argv) == 3:
    engine = sys.argv[1].capitalize()
    folder = {"Gemma": "gemma-4-e2b-litert-lm", "Parakeet": "parakeet-tdt-v3-int8"}[engine]
    if f'"{folder}"' not in text:
        raise SystemExit("The catalog has another model folder")
    models = re.findall(r'model: \.%s, name: "(.*?)".*?url: "(.*?)".*?sha256: "(.*?)"' % engine, text, re.S)
    if not models:
        raise SystemExit("The catalog has no such model")
    for name, url, sha256 in models:
        get(url, sha256, pathlib.Path(sys.argv[2]) / folder / name)
