"""Measures one recognizer on public recordings (FLEURS, CC BY 4.0): measure.py ENGINE nl|en|mix|mix2 COUNT WORK

ENGINE is one of these:
  ears         moustache-ears with Dutch and English allowed, so its language detection is in the result
  ears:NAME    the same with a model from the list below
  cli:NAME     moustache-cli with the model NAME, as a user starts it
  stt:NAME     another model in the program of blood-stt, from the list below. It gets the language
  stt:NAME:auto  the same, but the model finds the language itself
  stt:NAME:split  as auto, and each piece between two pauses is a request of its own
  stt:NAME:detect  moustache-ears finds the language of each piece. Neighbours with one language are one request.
               detect-S-P: a piece has S seconds or more, and a change of language costs P (more is fewer changes)

"mix" has a Dutch and an English sentence in each recording, in turn with Dutch first and with English first.
"mix2" is the same with other sentences: use it to check a setting that was chosen with "mix".

Each recording is a request of its own. The result is WORK/result.json, and one line for the summary.
"""
import csv
import hashlib
import json
import math
import pathlib
import re
import subprocess
import sys
import time
import unicodedata
import wave

from ears_client import Ears

FLEURS = "https://huggingface.co/datasets/google/fleurs/resolve/70bb2e84b976b7e960aa89f1c648e09c59f894dd/data"
SOUND = {
    "nl": ("nl_nl", "304a4b2f1db429bf8c586e94d0097ff3bc641f78150ae0de0b3a6f615919805a"),
    "en": ("en_us", "d9c2e37b41aacd41bc283554a0a82b5476b36887049774ecb2819dcaaa55a356"),
}
TINY = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models"
TINY_FILES = {
    "nl-sv-no-da-is-af.tzf.gz": "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234",
    "en-ru-uk.tzf.gz": "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53",
    "silero_vad.onnx.gz": "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
    "tinylid.bin.gz": "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876",
}
GGUF = {
    "cohere-2-nano": ("cohere-transcribe-2.0-nano-gguf/resolve/e964315c3683c5c767418452ccce0819f455ac11/cohere-transcribe-2.0-nano-Q4_K_M.gguf", "96685bb54510d43e6cd7c729d02931a232466721cc4de3cec5d5d4f3438bcf81"),
    "cohere-2": ("cohere-transcribe-2.0-gguf/resolve/c5ee570b152bafdede71a08da15a10526d889209/cohere-transcribe-2.0-Q4_K_M.gguf", "27ce7f9d9a69bf00353e8d69a17a4a79f070fad993a3e836ab76514589da8890"),
    "cohere-1": ("cohere-transcribe-03-2026-gguf/resolve/7353b6040bdc1be9e5a3823d99d5fe12afe88264/cohere-transcribe-03-2026-Q4_K_M.gguf", "0ea56826d8bd5d74b7143a4a04e022dc1bb75452cfae49d98b6acb0c1d16a1fb"),
    "whisper-turbo": ("whisper-large-v3-turbo-gguf/resolve/18ada752005f5fddef499256f9a458d0b37a203a/whisper-large-v3-turbo-Q4_K_M.gguf", "c6e172d0074f0fa9440b88247854b50643cd4bb58b8515c797bbed16d858c7df"),
    "whisper-large-v3": ("whisper-large-v3-gguf/resolve/274ad1d1cf680b7ee53cc70f78461394cd3a344b/whisper-large-v3-Q4_K_M.gguf", "6fe933811cec4cd3159debc46520ecd3aac6c7e322ece2ac61fcfdab184e1fe0"),
    "parakeet-ultra": ("parakeet-ultra-gguf/resolve/a1539be1b849ea7463b88343e5277b373d0c4ea9/parakeet-ultra-Q4_K_M.gguf", "c69b7a5f9071a7afd8a1818ef7ae542c386c4b01ed0cac380c19a99947646bf9"),
}


def get(url, sha256, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["curl", "-fsSL", "--retry", "3", "-o", str(path), url], check=True)
    with path.open("rb") as file:
        if sha256 and hashlib.file_digest(file, "sha256").hexdigest() != sha256:
            raise SystemExit(f"Wrong SHA-256: {url}")
    return path


def words(text):
    """Small letters and no marks. The same for each engine."""
    return re.sub(r"[^\w' ]+", " ", unicodedata.normalize("NFKC", text).lower().replace("\u2019", "'")).split()


def errors(right, found):
    row = list(range(len(found) + 1))
    for i, a in enumerate(right, 1):
        new = [i]
        for j, b in enumerate(found, 1):
            new.append(min(row[j] + 1, new[-1] + 1, row[j - 1] + (a != b)))
        row = new
    return row[-1]


def timed(command):
    """The output of a program, its seconds, and the most memory it used in megabytes."""
    done = subprocess.run(["/usr/bin/time", "-f", "%e %M", *map(str, command)], capture_output=True, text=True)
    if done.returncode:
        raise SystemExit(f"{command[0]} failed: {done.stderr[-2000:]}")
    seconds, kilobytes = done.stderr.strip().splitlines()[-1].split()
    return done.stdout, float(seconds), int(kilobytes) // 1024


def pieces(sound, least=4.0, pause=0.4):
    """Cuts at each pause. A piece that is too short stays with the next one, because its language is not sure."""
    said = subprocess.run(["ffmpeg", "-i", str(sound), "-af", f"silencedetect=noise=-35dB:d={pause}", "-f", "null", "-"], capture_output=True, text=True).stderr
    starts, ends = ([float(x) for x in re.findall(rf"silence_{side}: ([\d.]+)", said)] for side in ("start", "end"))
    total, cuts = seconds_of(sound), [0.0]
    for start, end in zip(starts, ends):
        middle = (start + end) / 2
        if middle - cuts[-1] >= least and total - middle >= least:
            cuts.append(middle)
    cuts.append(total)
    out = []
    with wave.open(str(sound)) as file:
        data = file.readframes(file.getnframes())
    for i in range(len(cuts) - 1):
        path = sound.with_name(f"{sound.stem}-{i}.wav")
        with wave.open(str(path), "wb") as file:
            file.setparams((1, 2, 16000, 0, "NONE", ""))
            file.writeframes(data[int(cuts[i] * 16000) * 2:int(cuts[i + 1] * 16000) * 2])
        out.append(path)
    return out


def by_language(sound, ears, least, cost):
    """The parts of a recording with one language each, as arguments for blood-stt. The second value is the number of parts."""
    sounds, best = [], {"nl": (0.0, []), "en": (0.0, [])}
    for path in pieces(sound, least, 0.3):
        with wave.open(str(path)) as file:
            data = file.readframes(file.getnframes())
        sounds.append(data)
        answer = ears.hear(data)
        # The most probable row of languages for the whole recording, when each change has a cost.
        chance = {code: answer["sure"] if code == answer["language"] else 1 - answer["sure"] for code in best} if answer["sure"] else {"nl": 0.5, "en": 0.5}
        best = {code: min((best[old][0] + cost * (old != code) - math.log(max(0.002, chance[code])), best[old][1] + [code]) for old in best) for code in best}
    parts = []
    for language, data in zip(min(best.values())[1], sounds):
        if parts and parts[-1][0] == language:
            parts[-1][1] += data
        else:
            parts.append([language, bytearray(data)])
    out = []
    for i, (language, data) in enumerate(parts):
        path = sound.with_name(f"{sound.stem}-part{i}.wav")
        with wave.open(str(path), "wb") as file:
            file.setparams((1, 2, 16000, 0, "NONE", ""))
            file.writeframes(bytes(data))
        out += [f"language={language}", path]
    return out, len(parts)


def recordings(code, count, work):
    return mixed(count, work, code == "mix2") if code.startswith("mix") else single(code, count, work / code)


def seconds_of(sound):
    with wave.open(str(sound)) as file:
        return file.getnframes() / file.getframerate()


def mixed(count, work, others):
    """Two sentences with half a second between them. At most 28 seconds, so each model hears them in one piece."""
    dutch, english = (single(code, count * 2, work / code, others) for code in ("nl", "en"))
    chosen = []
    for pair in zip(dutch, english):
        if len(chosen) == count:
            break
        if sum(seconds_of(sound) for sound, _ in pair) > 27.5:
            continue
        first, second = pair if len(chosen) % 2 == 0 else pair[::-1]
        sound = work / f"mix{len(chosen):04}.wav"
        with wave.open(str(sound), "wb") as out:
            out.setparams((1, 2, 16000, 0, "NONE", ""))
            for i, (part, _) in enumerate((first, second)):
                if i:
                    out.writeframes(bytes(16000))
                with wave.open(str(part)) as file:
                    out.writeframes(file.readframes(file.getnframes()))
        chosen.append((sound, f"{first[1]} {second[1]}"))
    return chosen


def single(code, count, work, others=False):
    """`others` gives the recordings that the same call without it does not give."""
    name, sha256 = SOUND[code]
    archive = get(f"{FLEURS}/{name}/audio/test.tar.gz", sha256, work / "sound" / "test.tar.gz")
    subprocess.run(["tar", "-xzf", archive, "-C", work / "sound"], check=True)
    table = get(f"{FLEURS}/{name}/test.tsv", None, work / "sound" / "test.tsv")
    with table.open(encoding="utf-8") as file:
        rows = list(csv.reader(file, delimiter="\t", quoting=csv.QUOTE_NONE))
    count = max(1, min(count, len(rows)))
    chosen = []
    places = [i * len(rows) // count for i in range(count)]
    if others:
        places = sorted(set(range(len(rows))) - set(places))[:count]
    for i, place in enumerate(places):
        row = rows[place]
        sound = work / "sound" / f"{i:04}.wav"
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", next((work / "sound" / "test").rglob(row[1])), "-ac", "1", "-ar", "16000",
                        "-c:a", "pcm_s16le", "-bitexact", sound], check=True)
        chosen.append((sound, row[3]))
    return chosen


def main():
    engine, code, count, work = sys.argv[1], sys.argv[2], int(sys.argv[3]), pathlib.Path(sys.argv[4])
    kind, _, name = engine.partition(":")
    name, _, how = name.partition(":")
    if kind == "stt" and code.startswith("mix") and not how:
        raise SystemExit("A mixed recording has no single language: use :auto")
    clips = recordings(code, count, work)
    programs, models = work / "programs", work / "models"
    result = {"engine": engine, "language": code, "clips": len(clips)}
    if kind in ("ears", "stt"):
        for file, sha256 in TINY_FILES.items():
            if kind == "ears" or ":detect" in engine or file.startswith("silero"):
                get(f"{TINY}/{file}", sha256, models / file)
    if kind == "ears":
        large = None
        if name:
            path, sha256 = GGUF[name]
            large = get(f"https://huggingface.co/handy-computer/{path}", sha256, models / path.rsplit("/", 1)[1]).name
        ears, found, wrong_language, seconds = Ears(programs / "moustache-ears", models, large), [], 0, 0.0
        ears.hear(bytes(32000), ("nl",)), ears.hear(bytes(32000), ("en",))
        for sound, _ in clips:
            with wave.open(str(sound)) as file:
                data = file.readframes(file.getnframes())
            began = time.monotonic()
            answer = ears.hear(data)
            seconds += time.monotonic() - began
            wrong_language += not code.startswith("mix") and answer["language"] != code
            found.append(answer["text"])
        status = pathlib.Path(f"/proc/{ears.process.pid}/status").read_text()
        result |= {"seconds": round(seconds, 1), "memory_mb": int(re.search(r"VmHWM:\s+(\d+)", status)[1]) // 1024, "wrong_language": wrong_language}
        ears.close()
    elif kind == "stt":
        path, sha256 = GGUF[name]
        model = get(f"https://huggingface.co/handy-computer/{path}", sha256, models / path.rsplit("/", 1)[1])
        start = [programs / "blood-stt", "file", model, models / "silero_vad.onnx.gz", *([] if how else [f"language={code}"])]
        _, load, _ = timed([*start, clips[0][0]])
        if how.startswith("detect"):
            least, cost = map(float, how.split("-")[1:])
            ears = Ears(programs / "moustache-ears", models)
            ears.hear(bytes(32000), ("nl",)), ears.hear(bytes(32000), ("en",))
            parts = [by_language(sound, ears, least, cost) for sound, _ in clips]
            ears.close()
        else:
            parts = [(part, len(part)) for part in (pieces(sound) if how == "split" else [sound] for sound, _ in clips)]
        text, seconds, memory = timed([*start, *(one for part, _ in parts for one in part)])
        lines = iter(text.split("\n"))
        found = [" ".join(next(lines) for _ in range(number)) for _, number in parts]
        result["requests"] = sum(number for _, number in parts)
        result |= {"seconds": round(max(0.0, seconds - load), 1), "memory_mb": memory}
    else:
        found, total, most = [], 0.0, 0
        for sound, _ in clips:
            text, seconds, memory = timed([programs / "moustache-cli", "--data-dir", work, "transcribe", sound, "--mode", "memo", "--model", name, "--format", "txt", "--no-save"])
            # The program writes "[00:00:00] Speaker: " before each line. Those are not words of the recording.
            found.append(re.sub(r"(?m)^\[\d+:\d\d:\d\d\] Speaker: ", "", text))
            total, most = total + seconds, max(most, memory)
        # Each recording starts the program and loads the model, so this is not the speed of the engine.
        result |= {"seconds_with_start": round(total, 1), "memory_mb": most}
    pairs = [(words(right), words(text)) for (_, right), text in zip(clips, found, strict=True)]
    result["words"] = sum(len(right) for right, _ in pairs)
    result["errors"] = sum(errors(right, text) for right, text in pairs)
    result["wer"] = round(100 * result["errors"] / result["words"], 2)
    (work / "result.json").write_text(json.dumps(result | {"texts": [{"right": right, "found": text} for (_, right), text in zip(clips, found)]}, ensure_ascii=False, indent=1), encoding="utf-8")
    time_of = f"{result['seconds']} s" if "seconds" in result else f"{result['seconds_with_start']} s with start"
    print(f"| {engine} | {code} | {len(clips)} | {result['wer']}% | {time_of} | {result['memory_mb']} MB | {result.get('wrong_language', '')} |")


main()
