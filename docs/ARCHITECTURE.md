# Architecture

## Data flow

```mermaid
flowchart LR
  mic[Microphone] --> cb[cpal callback: no alloc/lock]
  cb --> ring[Lock-free SPSC ring rtrb]
  ring --> resample[rubato: 16 kHz mono]
  resample --> preroll[300 ms pre-roll]
  preroll --> vad[VAD: Silero v5 / Energy fallback]
  vad --> seg[Segmenter: hysteresis]
  seg --> stream[Streaming ASR -> partial overlay]
  seg --> final[Offline ASR -> final text]
  final --> text[Text pipeline: code mode, ITN, dictionary]
  text --> insert[Inserter: paste / type]
  text --> history[(Encrypted SQLite history)]
  seg --> journal[(Append-only session journal)]
```

## Crate layout

| Crate | Responsibility | Network |
|---|---|---|
| `squawk-core` | Audio, VAD, ASR trait, session state machine, journal, text pipeline, config, history | **None** |
| `squawk-models` | Hash-pinned catalog, resumable downloader, content-addressed store | Only explicit model downloads |
| `squawk-platform` | Hotkeys, text insertion, permissions, devices (traits + Linux impls) | **None** |
| `squawk-app` | Tauri 2 shell and typed IPC commands | **None** |
| `squawk-cli` | `squawk` binary: IPC control, eval, soak, benchmarks | **None** |
| `squawk-testkit` | Shared fakes, fixtures, deterministic clock | **None** |

## Threading model

One dedicated thread per stage, connected by bounded channels. The audio callback only writes to the lock-free SPSC ring; all resampling, VAD and inference happen off the callback and off the UI thread. Backpressure drops streaming partials first and spools committed audio to disk, never growing the heap unbounded.

## Session state machine

`Idle -> Arming -> Listening -> Finalizing -> Inserting -> Idle`, plus `Cancelled` and `Error` with explicit `Reset`. Transitions are a pure function in `squawk_core::session::SessionMachine`, property-tested against arbitrary event sequences. `Cancel` is always honored.

Platform hotkeys have a separate pure state machine (`squawk_platform::hotkeys::HotkeyStateMachine`) with stuck-key timeout protection.

## Error taxonomy

`Error::{Audio, Wav, Model, Asr, Cancelled, Journal, Config, Storage, Offline, Io}` in `squawk-core::error`. Errors never embed transcript text or audio.

## Tracing

`tracing` with local-only, size-capped logs. Transcript text and audio are never logged by default; debug logs use reason codes only.
