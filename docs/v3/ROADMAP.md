# Moustache roadmap

## Next

1. Release version 3 (Blood, Gemma 4, new user interface) for Windows.

## Later

- Version 2: use a fixed address for the Parakeet model download.
  - Problem: version 2.4.9 downloads from `resolve/main`. The publisher replaced `encoder.int8.onnx`. The size and the SHA-256 do not agree with `crates/core-voice/src/manifest.rs`. New downloads will fail. Installed models are not affected.
  - Correction: use commit `ed5d745623472f97cfc2e6c2916ee248798fc5a8`. This commit has the expected files (checked on 2026-12-23).
