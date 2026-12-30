# Moustache roadmap

Date: 2026-12-30.

## Ready on the branch `tinyasr`, not released

- Cohere Transcribe 2.0 Nano as the standard speech model. TinyASR, Parakeet and Gemma are choices. See [BENCHMARK.md](BENCHMARK.md).
- A change of language in one recording.
- The choice of languages in setup, and an offer to add a language.
- A safe change from the model of version 1.0.
- The tour after setup.
- The page "Test my voice".
- `moustache-cli bench` reads M4A files.

## Known limit

- The engine does not tell when Cohere heard each word. Moustache makes an estimate. In a meeting, words near a change of speaker can get the wrong speaker.

## Ideas, not decided

- Nemotron 3.5. First make sure that it supports Dutch.
