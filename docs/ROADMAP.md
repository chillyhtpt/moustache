# Moustache roadmap

Date: 2026-12-30.

## Ready on the branch `tinyasr`, not released

- TinyASR as a speech model, with a file for each group of languages.
- The choice of languages in setup, and an offer to add a language.
- A safe change from the model of version 1.0.
- The tour after setup.
- The page "Test my voice".
- `moustache-cli bench` reads M4A files.

## Decision for the owner

TinyASR did not reach the limit for Dutch. See [BENCHMARK.md](BENCHMARK.md). There are three options:

1. **Cohere Transcribe 2.0 Nano as the standard.** It makes about half of the errors of TinyASR in Dutch. It knows 14 languages, and its file has 335 MB.
2. **Parakeet stays the standard.** TinyASR is a choice in Settings for a computer with little memory.
3. **TinyASR as the standard,** with more errors in Dutch than version 1.0.

## Ideas, not decided

- Nemotron 3.5. First make sure that it supports Dutch.
