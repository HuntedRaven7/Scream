---
inclusion: conditional
globs: ["ui/**"]
---
Use refs + a single `requestAnimationFrame` loop for waveform rendering; never re-render React per audio frame. Throttle IPC progress events to <= 10/s. Strict CSP, no remote assets, WCAG 2.2 AA, reduced motion support.
