# Moustache roadmap

Date: 2026-12-27.

## Next update

1. **Tour after setup.** The code is ready. Run the tests on Linux and Windows, and look at the pictures of the five parts.
2. **Benchmark of new speech models.** Run it on GitHub with public Dutch recordings (FLEURS). Parakeet is the model to beat.
   Word error rate on 2026-12-23, with 120 recordings: Parakeet 11.7%, Gemma 14.4%.
   - Cohere Transcribe (14 languages)
   - Cohere Transcribe 2.0 nano
   - Whisper large-v3 and Whisper turbo
   - Nemotron 3.5. First make sure that it supports Dutch.
3. **A new model in Moustache,** only if it is clearly better than Parakeet. Then the user repeats the test with their own voice.

## Ideas, not decided

- A page "Test my voice": it shows sentences, records the user, and compares the models with one button.
- `moustache-cli bench` reads M4A files.
