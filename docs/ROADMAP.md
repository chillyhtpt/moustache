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

- The engine does not tell when Cohere heard each word. Moustache makes an estimate. Moustache separates the speakers before the model hears them, so this has an effect only when persons speak at the same time.
  A test with one recording of eight turns had each sentence with the correct speaker turn. A real meeting was not tested.

## Ideas, not decided

- Nemotron 3.5. First make sure that it supports Dutch.
