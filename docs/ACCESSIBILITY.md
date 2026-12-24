# Accessibility

Squawk is itself an accessibility tool. Target: **WCAG 2.2 AA** for all windows.

- Full keyboard navigation with visible focus indicators.
- Semantic HTML (`<output>` live regions for status, `<table>` with captions, labelled form controls).
- Screen-reader names and roles; live-region announcements for recording state and errors.
- Respects OS reduced-motion, high-contrast, text scaling, dark/light.
- Large hit targets (36 px minimum), no required mouse, hands-free mode and voice commands for editing.
- i18n-ready externalized strings; community translation workflow with no cloud MT.

Tests: `axe-core` in Vitest and Playwright on every PR; manual NVDA/VoiceOver/Orca pass each release.
