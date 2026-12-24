import "@testing-library/jest-dom/vitest";

// jsdom lacks matchMedia and requestAnimationFrame stubs needed by the overlay.
Object.defineProperty(window, "matchMedia", {
  writable: true,
  value: (query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addListener: () => {},
    removeListener: () => {},
    addEventListener: () => {},
    removeEventListener: () => {},
    dispatchEvent: () => false,
  }),
});

window.requestAnimationFrame = (cb: FrameRequestCallback) =>
  setTimeout(() => cb(performance.now()), 16) as unknown as number;
window.cancelAnimationFrame = (id: number) => clearTimeout(id);
