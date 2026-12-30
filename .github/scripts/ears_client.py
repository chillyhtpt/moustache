"""Talks with moustache-ears as Moustache does. See engine/ears.blood for the form of the requests."""
import json
import struct
import subprocess
import sys

PACKS = {"nl": "nl-sv-no-da-is-af.tzf.gz", "en": "en-ru-uk.tzf.gz"}


class Ears:
    def __init__(self, program, folder, large=None):
        """`large` is a file with all languages, such as Cohere Transcribe. Without it, each language has its TinyASR file."""
        self.packs = dict.fromkeys((*PACKS, "de"), large) if large else PACKS
        # As pkg/platform/win/pipes.blood: Windows starts it in the folder, because its argument has the old code page.
        where, argument = (folder, ".") if sys.platform == "win32" else (None, str(folder))
        self.process = subprocess.Popen([str(program), argument], cwd=where, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        self.count = 0

    def hear(self, sound, languages=("nl", "en")):
        """`sound` is 16 kHz, one channel, 16 bits."""
        self.count += 1
        choices = ",".join(f"{code}={self.packs[code]}" for code in languages).encode()
        body = struct.pack("<IH", self.count, len(choices)) + choices + sound
        self.process.stdin.write(b"r" + struct.pack("<I", len(body)) + body)
        self.process.stdin.flush()
        line = self.process.stdout.readline()
        if not line:
            raise SystemExit(f"moustache-ears stopped with code {self.process.wait()}")
        answer = json.loads(line)
        if answer["id"] != self.count or "wrong" in answer:
            raise SystemExit(f"moustache-ears: {answer}")
        answer["text"] = "".join(("" if w["join"] or i == 0 else " ") + w["w"] for i, w in enumerate(answer["words"]))
        return answer

    def close(self):
        self.process.stdin.close()
        return self.process.wait(timeout=20)
