import * as fc from "fast-check";
import { describe, expect, it } from "vitest";

/** Mirrors the Rust grapheme-safe chunker used for text insertion. */
function chunk(text: string, maxChars: number): string[] {
  const limit = Math.max(1, maxChars);
  const graphemes = Array.from(
    new Intl.Segmenter("en", { granularity: "grapheme" }).segment(text),
    (s) => s.segment,
  );
  const chunks: string[] = [];
  let current = "";
  for (const g of graphemes) {
    if (
      Array.from(current).length + Array.from(g).length > limit &&
      current.length > 0
    ) {
      chunks.push(current);
      current = "";
    }
    current += g;
  }
  if (current.length > 0) chunks.push(current);
  return chunks;
}

describe("text insertion chunker properties", () => {
  it("join(chunks) === input for arbitrary Unicode", () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 80 }),
        fc.integer({ min: 1, max: 40 }),
        (text, max) => {
          expect(chunk(text, max).join("")).toBe(text);
        },
      ),
      { numRuns: 256 },
    );
  });

  it("never exceeds max for base BMP characters", () => {
    fc.assert(
      fc.property(
        fc.string({ maxLength: 60, unit: "grapheme-ascii" }),
        fc.integer({ min: 2, max: 20 }),
        (text, max) => {
          expect(
            chunk(text, max).every((c) => Array.from(c).length <= max),
          ).toBe(true);
        },
      ),
      { numRuns: 256 },
    );
  });
});
