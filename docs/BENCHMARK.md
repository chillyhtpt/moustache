# Speech model benchmark

Date: 2026-12-30.

## Result

Cohere Transcribe 2.0 Nano is the standard model of the next version. It makes the fewest errors of the small models in Dutch and in English.
Moustache finds each change of language at a pause. Thus a recording with Dutch and English has almost as few errors as a recording with one language.

TinyASR is smaller and faster, but it makes more errors than Parakeet in Dutch: 1.86 percentage points. The limit was 1.0. TinyASR stays a choice in Settings.

## Method

- The recordings are the public test set of FLEURS. Each model gets the same recordings.
- The computer is a standard Linux processor of GitHub Actions, without a graphics card.
- The word error rate (WER) is the number of wrong, missing and extra words, divided by the number of correct words. Case and punctuation do not count.
- TinyASR and Parakeet v3 find the language themselves. In the first two tables, blood-stt gets the language for the other models.
- The time is the time for all recordings. Two runs can be on different computers, so a small difference in time has no meaning.

The workflow `.github/workflows/benchmark.yml` does this test.

## Large test

The Dutch test set has 364 recordings. For English, the test uses 600 recordings.

| Model | Dutch WER | Dutch time | English WER | English time | Memory |
| --- | --: | --: | --: | --: | --: |
| TinyASR | 11.66% | 145 s | 7.97% | 229 s | 230 MB |
| Parakeet v3 | 9.80% | 1,075 s | 6.96% | 1,806 s | 1,264 MB |
| Cohere Transcribe 2.0 Nano | 5.45% | 293 s | 4.68% | 315 s | 776 MB |

The difference between TinyASR and Parakeet in Dutch is 1.86 percentage points. The 95% range is 1.00 to 2.70.
In English the difference is 1.01 percentage points. The 95% range is 0.37 to 1.60.

## All models

This test uses 240 recordings for each language.

| Model | Dutch WER | English WER | Dutch time | English time | Memory |
| --- | --: | --: | --: | --: | --: |
| Cohere Transcribe 2.0 | 3.67% | 3.74% | 836 s | 865 s | 3,183 MB |
| Cohere Transcribe 2.0 Nano | 5.36% | 4.82% | 191 s | 126 s | 753 MB |
| Whisper large-v3 | 5.97% | 4.99% | 1,315 s | 2,030 s | 2,438 MB |
| Whisper turbo | 6.93% | 5.45% | 2,465 s | 1,480 s | 1,432 MB |
| Parakeet Ultra | 7.02% | 5.26% | 256 s | 281 s | 992 MB |
| Parakeet v3 | 9.34% | 7.28% | 395 s | 409 s | 1,288 MB |
| TinyASR | 11.66% | 8.51% | 119 s | 79 s | 202 MB |

Parakeet v3 uses the program of Moustache. The other models use blood-stt.
The first version of Cohere Transcribe is not in the table, because blood-stt cannot run it. Nemotron 3.5 was not measured.

## Two languages

In this test each model finds the language itself. "Dutch and English" is one recording with a Dutch and an English sentence, and half a second between them.
The settings of Moustache were chosen with the first 120 recordings. The 115 other recordings have other sentences, and were used only to check the result.

| Model | Dutch | English | Dutch and English | Other sentences | Memory |
| --- | --: | --: | --: | --: | --: |
| Cohere Transcribe 2.0 Nano in Moustache | 5.38% | 4.82% | 5.56% | 6.41% | 736 MB |
| Cohere Transcribe 2.0 Nano in blood-stt | 5.21% | 4.82% | 17.05% | 19.21% | 753 MB |
| Cohere Transcribe 2.0 in blood-stt | 3.64% | 3.74% | 15.97% | - | 3,241 MB |
| Parakeet Ultra in blood-stt | 7.02% | 5.26% | 10.71% | 11.42% | 991 MB |
| TinyASR in Moustache | 11.95% | 8.51% | 10.69% | 12.08% | 192 MB |
| Parakeet v3 in Moustache | 9.34% | 7.28% | 38.38% | - | 1,296 MB |

Each one-language test has 240 recordings. In 6 of the 235 mixed recordings, Cohere in Moustache has more than 35% errors.

## Limits of this test

- The mixed recordings have a pause between the languages. A change of language without a pause, or an English word in a Dutch sentence, was not measured.

- FLEURS has sentences that people read aloud. A dictation or a meeting has another kind of speech.
- The test has no names and terms of a user, and no dictionary.
- Use the page "Test my voice" to compare the models with your own voice.
