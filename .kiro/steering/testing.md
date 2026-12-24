---
inclusion: always
---
Every behavior change ships tests: unit, property (`proptest` PR 256 / nightly 10k), integration with fakes, `cargo-fuzz` for parsers, Vitest + fast-check + axe-core for UI, Playwright E2E, WER eval and 5-hour soak. Flaky tests are quarantined and tracked, never silently retried.
