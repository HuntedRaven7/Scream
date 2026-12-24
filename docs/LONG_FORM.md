# Long-form (five-hour) dictation

16 kHz mono f32 audio is 64 KB/s, so five hours is ~1.15 GB. Squawk therefore never keeps a full session in memory.

## Design
- VAD cuts at natural pauses (target 5–25 s, hard maximum 30 s for Whisper windows) with padding and de-duplication at joins.
- Each segment is transcribed and committed independently; its audio is released unless `keep_audio` is enabled.
- An append-only journal (`journal.bin`) frames every event as `[magic:SQJ1][len:u32][crc32:u32][json]`. Crashes leave a valid prefix; recovery returns committed text plus uncommitted segment audio paths.
- Bounded ring buffers; backpressure spools to disk rather than growing the heap. Streaming partials are dropped first, never committed audio.
- A throughput guard tracks real-time factor (RTF) and suggests a smaller model if RTF > 0.8 is sustained.

## Soak harness
`squawk-cli soak --seconds 18000 --accel 10` feeds synthetic speech with pauses through the ring, resampler, VAD and ASR, sampling RSS, dropped frames, ring high-water mark and segment count into CSV/JSON. Nightly runs 1 h accelerated; weekly and pre-release run 5 h.
