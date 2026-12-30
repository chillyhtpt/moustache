"""Tests the finished moustache-ears on this system with real models and two public recordings: test_ears.py PROGRAMS WORK"""
import pathlib
import struct
import subprocess
import sys
import time
import urllib.request
import wave
import io

sys.path.insert(0, str(pathlib.Path(__file__).parent))
from ears_client import Ears

TINY = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models"
COHERE = "https://huggingface.co/handy-computer/cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11"
COHERE_FILE = "cohere-transcribe-2.0-nano-Q4_K_M.gguf"
SHERPA = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/resolve/ed5d745623472f97cfc2e6c2916ee248798fc5a8/test_wavs"


def get(url, path):
    if not path.exists():
        for attempt in range(3):
            try:
                path.write_bytes(urllib.request.urlopen(url, timeout=600).read())
                break
            except OSError:
                if attempt == 2:
                    raise
    return path


def sound(path):
    """16 kHz, one channel, 16 bits."""
    with wave.open(io.BytesIO(path.read_bytes())) as file:
        rate, data = file.getframerate(), file.readframes(file.getnframes())
        assert (file.getnchannels(), file.getsampwidth()) == (1, 2)
    if rate == 16000:
        return data
    samples = struct.unpack(f"<{len(data) // 2}h", data)
    count = len(samples) * 16000 // rate
    return struct.pack(f"<{count}h", *(samples[i * rate // 16000] for i in range(count)))


programs, work = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
program = next(p for p in programs.iterdir() if p.name in ("moustache-ears", "moustache-ears.exe")).resolve()
folder = work / "with a space é"
folder.mkdir(exist_ok=True)
for name in ("nl-sv-no-da-is-af.tzf.gz", "en-ru-uk.tzf.gz", "silero_vad.onnx.gz", "tinylid.bin.gz"):
    get(f"{TINY}/{name}", folder / name)
english = sound(get(f"{SHERPA}/en.wav", work / "ears-en.wav"))
german = sound(get(f"{SHERPA}/de.wav", work / "ears-de.wav"))

ears = Ears(program, folder)
began = time.monotonic()
first = ears.hear(english)
loaded = time.monotonic()
second = ears.hear(english)
print(f"first {loaded - began:.2f} s, second {time.monotonic() - loaded:.2f} s for {len(english) / 32000:.1f} s of sound")
print(first["language"], first["sure"], first["text"])
assert first["language"] == "en" and len(first["text"]) > 10, first
assert first["text"] == second["text"], "The same sound gives other words"
times = [(w["from"], w["to"]) for w in first["words"]]
assert all(a < b for a, b in times) and times == sorted(times) and times[-1][1] <= len(english) / 32 + 500, times
other = ears.hear(german)
print("German:", other["other"], other["text"][:60])
assert other["other"] == "de", "It does not see a language that the user did not choose"
assert ears.hear(bytes(64000))["text"] == "", "Silence has words"
assert ears.hear(b"")["text"] == "", "No sound has words"
assert ears.hear(english, ("nl",))["language"] == "nl"
assert ears.hear(english * 20)["words"][-1]["to"] > 70_000, "A long recording is not complete"  # 76 seconds
assert ears.close() == 0

# Cohere, and two languages in one recording. Each half must have the words that it has alone.
get(f"{COHERE}/{COHERE_FILE}", folder / COHERE_FILE)
ears, both = Ears(program, folder, COHERE_FILE), ("en", "de")
alone = [ears.hear(one, (code,))["text"] for one, code in ((english, "en"), (german, "de"))]
began = time.monotonic()
mixed = ears.hear(english + bytes(16000) + german, both)
print(f"Cohere: {time.monotonic() - began:.2f} s for {(len(english) + len(german)) / 32000:.1f} s of sound: {ascii(mixed['text'])}")
assert mixed["text"].lower().split()[:4] == alone[0].lower().split()[:4], alone
assert mixed["text"].lower().split()[-4:] == alone[1].lower().split()[-4:], alone
assert ears.hear(german + bytes(16000) + english, both)["text"].lower().split()[-4:] == alone[0].lower().split()[-4:]
times = [(w["from"], w["to"]) for w in mixed["words"]]
assert all(a < b for a, b in times) and times == sorted(times) and times[-1][1] <= (len(english) + len(german) + 16000) / 32 + 500, times
assert ears.hear(bytes(64000), both)["text"] == "", "Silence has words"
assert ears.close() == 0
# A file that is not there is an answer and not a crash.
body = struct.pack("<IH", 9, 9) + b"nl=x.tzf." [:9] + bytes(3200)
where, argument = (folder, ".") if sys.platform == "win32" else (None, folder)
done = subprocess.run([program, argument], cwd=where, input=b"r" + struct.pack("<I", len(body)) + body, capture_output=True, timeout=60)
print(ascii(done.stdout.decode(errors="replace").strip()))
assert done.returncode == 0 and b'"wrong"' in done.stdout
print("ok")
