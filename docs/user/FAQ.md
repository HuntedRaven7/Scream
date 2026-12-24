# FAQ

**Does Squawk send audio to OpenAI or any cloud?**
No. Inference is local; no HTTP client exists in the core crates.

**Can it run completely offline?**
Yes. Turn on hard offline mode and import a model file locally.

**How does it handle five-hour sessions?**
Audio is cut at VAD pauses, transcribed segment-by-segment, journaled to disk, and released after commit. Memory stays bounded.

**Why is Parakeet recommended on CPU?**
Parakeet TDT v3 int8 is fast on CPU with punctuation; Whisper on GPU gives broader language coverage. See [../adr/0002-asr.md](../adr/0002-asr.md).
