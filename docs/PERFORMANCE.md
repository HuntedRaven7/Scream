# Performance

## Budgets (Questions 2/6, #6)
| Metric | Target |
|---|---|
| p50 latency, hotkey release → inserted text (10 s utterance, reference hardware) | < 400 ms |
| p95 latency | < 1 s |
| Time to first streaming partial | < 300 ms |
| Idle RAM (excluding loaded model) | < 150 MB |
| Idle CPU | effectively zero |
| Overlay frame time | no dropped frames over 16.6 ms |
| Default CPU model RTF | < 0.5 on 4-core / 8 GB |
| Installer without models | < 60 MB |

## Method
`just bench` runs Criterion micro-benchmarks (resampler, ring buffer, text pipeline, journal append). `squawk-cli eval` reports RTF and peak RSS per model. `squawk-cli soak` samples RSS, queue depth and dropped frames over a synthetic 5-hour session. Performance regression gates compare relatively within a single nightly job and fail on >10% regression.
