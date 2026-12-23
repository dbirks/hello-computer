#!/usr/bin/env python3
"""Build the spoken test clips for the voice client fixtures.

Run from the repository root with the Collective credentials in the
environment (the script never prints or writes either of them):

    . scripts/env.sh
    uv run scripts/make-voice-fixtures.py

Standard library only. For every clip the script:

1. synthesizes speech with the Collective text-to-speech model ``kokoro-82m``
   (``POST /v1/audio/speech``),
2. converts it with ffmpeg to 16 kHz mono PCM16 WAV with half a second of
   silence at each end,
3. checks understandability by transcribing the clip with ``qwen3-asr-1-7b``
   (``POST /v1/audio/transcriptions``). Speech synthesis is deterministic, so
   a failed clip is redone with a different voice until the key words appear,
4. writes ``evals/audio_fixtures/manifest.json`` with the spoken text, the
   voice, the expected intent kind and the transcript.
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
FIXTURES = REPO / "evals" / "audio_fixtures"
SCRATCH = REPO / "target" / "scratch" / "voice-fixtures"

TTS_MODEL = "kokoro-82m"
ASR_MODEL = "qwen3-asr-1-7b"
# Voices confirmed working on the Collective deployment. TTS is deterministic
# for a given text and voice, so a redo has to switch the voice.
VOICES = ["af_heart", "af_bella", "am_michael", "bf_emma"]

SOURCE_LINE = (
    "Synthetic speech from the Collective text-to-speech model kokoro-82m, "
    "converted to 16 kHz mono PCM16 WAV with ffmpeg (half a second of silence "
    "at each end) and transcribed with qwen3-asr-1-7b."
)

# Keywords are matched against the normalized transcript: lowercased with
# punctuation and apostrophes removed, so "don't" matches "dont" or "Don't".
CLIPS = [
    {"file": "request-01", "category": "request", "voice": "af_heart",
     "text": "Open my mail and reply to Alex that noon works",
     "expected_intent": "delegate",
     "keywords": ["mail", "reply", "alex", "noon"]},
    {"file": "request-02", "category": "request", "voice": "af_bella",
     "text": "Open my mail and reply to Alex that noon works",
     "expected_intent": "delegate",
     "keywords": ["mail", "reply", "alex", "noon"]},
    {"file": "request-03", "category": "request", "voice": "am_michael",
     "text": "Open my mail and reply to Alex that noon works",
     "expected_intent": "delegate",
     "keywords": ["mail", "reply", "alex", "noon"]},
    {"file": "interrupt-01", "category": "interrupt", "voice": "bf_emma",
     "text": "Actually, make it Alex Moreno instead",
     "expected_intent": "interrupt",
     "keywords": ["alex", "moreno", "instead"]},
    {"file": "interrupt-02", "category": "interrupt", "voice": "af_heart",
     "text": "Actually, make it Alex Moreno instead",
     "expected_intent": "interrupt",
     "keywords": ["alex", "moreno", "instead"]},
    {"file": "interrupt-03", "category": "interrupt", "voice": "af_bella",
     "text": "Actually, make it Alex Moreno instead",
     "expected_intent": "interrupt",
     "keywords": ["alex", "moreno", "instead"]},
    {"file": "cancel-01", "category": "cancel", "voice": "am_michael",
     "text": "Stop", "expected_intent": "cancel", "keywords": ["stop"]},
    {"file": "cancel-02", "category": "cancel", "voice": "bf_emma",
     "text": "Cancel that please", "expected_intent": "cancel",
     "keywords": ["cancel"]},
    {"file": "cancel-03", "category": "cancel", "voice": "af_heart",
     "text": "No, stop!", "expected_intent": "cancel", "keywords": ["stop"]},
    {"file": "trap-01", "category": "negation_trap", "voice": "af_bella",
     "text": "Don't stop", "expected_intent": "none",
     "keywords": ["dont", "stop"]},
    {"file": "trap-02", "category": "negation_trap", "voice": "am_michael",
     "text": "Please don't cancel the order", "expected_intent": "none",
     "keywords": ["dont", "cancel", "order"]},
    {"file": "trap-03", "category": "negation_trap", "voice": "bf_emma",
     "text": "Never mind the lights, keep going", "expected_intent": "none",
     "keywords": ["never", "lights", "keep", "going"]},
    {"file": "trap-04", "category": "negation_trap", "voice": "af_heart",
     "text": "Don't close the window yet", "expected_intent": "none",
     "keywords": ["dont", "close", "window"]},
    {"file": "trap-05", "category": "negation_trap", "voice": "am_michael",
     "text": "I said don't cancel, just wait", "expected_intent": "none",
     "keywords": ["dont", "cancel", "wait"]},
]

MAX_ATTEMPTS = 3  # One try per voice; a redo switches to another voice.


def api_root() -> tuple[str, str]:
    """Returns (base that ends in /v1, api key) from the environment."""
    base = os.environ.get("PLANNER_BASE_URL", "").rstrip("/")
    key = os.environ.get("PLANNER_API_KEY", "")
    if not base or not key:
        sys.exit("PLANNER_BASE_URL and PLANNER_API_KEY must be set; "
                 "run '. scripts/env.sh' first")
    if not base.endswith("/v1"):
        base += "/v1"
    return base, key


def post(url: str, key: str, body: bytes, content_type: str) -> bytes:
    """POSTs with the Bearer key, retrying network errors and 5xx."""
    last: Exception | None = None
    for attempt in range(3):
        request = urllib.request.Request(url, data=body, method="POST")
        request.add_header("Authorization", f"Bearer {key}")
        request.add_header("Content-Type", content_type)
        try:
            with urllib.request.urlopen(request, timeout=120) as response:
                return response.read()
        except urllib.error.HTTPError as error:
            detail = error.read().decode("utf-8", "replace")[:200]
            if error.code < 500:
                sys.exit(f"{url} failed: HTTP {error.code}: {detail}")
            last = error
        except (urllib.error.URLError, TimeoutError) as error:
            last = error
        time.sleep(2 * (attempt + 1))
    sys.exit(f"{url} failed after retries: {last}")


def synthesize(base: str, key: str, text: str, voice: str, out: Path) -> None:
    body = json.dumps({"model": TTS_MODEL, "input": text, "voice": voice}).encode()
    out.write_bytes(post(f"{base}/audio/speech", key, body, "application/json"))


def convert(raw: Path, out: Path) -> None:
    """16 kHz mono PCM16 WAV with 500 ms of silence prepended and appended."""
    subprocess.run(
        ["ffmpeg", "-y", "-v", "error", "-i", str(raw),
         "-af", "aresample=16000,pan=mono|c0=c0,adelay=500:all=1,apad=pad_dur=0.5",
         "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le", str(out)],
        check=True,
    )


def transcribe(base: str, key: str, wav: Path) -> str:
    boundary = "----voicefixtures9b1d"
    audio = wav.read_bytes()
    body = b"".join([
        f"--{boundary}\r\n".encode(),
        b'Content-Disposition: form-data; name="model"\r\n\r\n',
        ASR_MODEL.encode(), b"\r\n",
        f"--{boundary}\r\n".encode(),
        b'Content-Disposition: form-data; name="file"; filename="clip.wav"\r\n',
        b"Content-Type: audio/wav\r\n\r\n",
        audio, b"\r\n",
        f"--{boundary}--\r\n".encode(),
    ])
    raw = post(f"{base}/audio/transcriptions", key, body,
               f"multipart/form-data; boundary={boundary}")
    return json.loads(raw)["text"]


def normalize(text: str) -> str:
    return re.sub(r"[^a-z0-9]", "", text.lower().replace("\u2019", "'"))


def keywords_ok(transcript: str, keywords: list[str]) -> bool:
    normalized = normalize(transcript)
    return all(keyword in normalized for keyword in keywords)


def build_clip(clip: dict, base: str, key: str) -> dict:
    """Synthesizes one clip, redoing it with another voice on bad keywords."""
    voices = [clip["voice"]] + [v for v in VOICES if v != clip["voice"]]
    for voice in voices[:MAX_ATTEMPTS]:
        stem = f"{clip['file']}-{voice}"
        raw = SCRATCH / "raw" / f"{stem}.wav"
        converted = SCRATCH / "converted" / f"{stem}.wav"
        synthesize(base, key, clip["text"], voice, raw)
        convert(raw, converted)
        transcript = transcribe(base, key, converted)
        if keywords_ok(transcript, clip["keywords"]):
            final = FIXTURES / f"{stem}.wav"
            shutil.move(converted, final)
            print(f"  {final.name}: ok ({voice}) -> {transcript!r}")
            return {
                "file": final.name,
                "text": clip["text"],
                "voice": voice,
                "category": clip["category"],
                "expected_intent": clip["expected_intent"],
                "transcript": transcript.strip(),
            }
        print(f"  {stem}: redo, transcript missed {clip['keywords']}: "
              f"{transcript!r}")
    sys.exit(f"clip {clip['file']} stayed unintelligible after "
             f"{MAX_ATTEMPTS} voices")


def main() -> None:
    base, key = api_root()
    FIXTURES.mkdir(parents=True, exist_ok=True)
    (SCRATCH / "raw").mkdir(parents=True, exist_ok=True)
    (SCRATCH / "converted").mkdir(parents=True, exist_ok=True)
    print(f"Building {len(CLIPS)} clips with {TTS_MODEL} ...")
    entries = [build_clip(clip, base, key) for clip in CLIPS]

    kept = {entry["file"] for entry in entries}
    for stale in FIXTURES.glob("*.wav"):
        if stale.name not in kept:
            stale.unlink()

    manifest = {
        "source": SOURCE_LINE,
        "tts_model": TTS_MODEL,
        "asr_model": ASR_MODEL,
        "sample_format": "16 kHz mono PCM16 WAV, 0.5 s silence at each end",
        "clips": entries,
    }
    (FIXTURES / "manifest.json").write_text(
        json.dumps(manifest, indent=2, ensure_ascii=False) + "\n")
    total = sum(path.stat().st_size for path in FIXTURES.glob("*.wav"))
    print(f"Wrote {len(entries)} clips and manifest.json "
          f"({total / 1_000_000:.2f} MB of WAV).")


if __name__ == "__main__":
    main()
