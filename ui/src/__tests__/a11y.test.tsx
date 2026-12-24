import { render, screen } from "@testing-library/react";
import axe from "axe-core";
import { describe, expect, it } from "vitest";
import { App } from "../App";
import { createMockApi } from "../api";

describe("accessibility", () => {
  it("has no critical WCAG 2.2 AA violations", async () => {
    const { container } = render(<App api={createMockApi()} />);
    await screen.findByText("Whisper Tiny (multilingual)");
    const results = await axe.run(container, {
      rules: { "color-contrast": { enabled: false } }, // jsdom has no computed colors
    });
    expect(
      results.violations.filter(
        (v) => v.impact === "critical" || v.impact === "serious",
      ),
    ).toEqual([]);
  });
});
