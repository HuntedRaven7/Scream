import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { App } from "../App";
import { createMockApi } from "../api";

describe("App", () => {
  it("shows the privacy promise and model library", async () => {
    render(<App api={createMockApi()} />);
    expect(
      screen.getByText(/Nothing else leaves your computer/i),
    ).toBeInTheDocument();
    expect(
      await screen.findByText("Whisper Tiny (multilingual)"),
    ).toBeInTheDocument();
  });

  it("blocks downloads in hard offline mode", async () => {
    const user = userEvent.setup();
    const api = createMockApi();
    render(<App api={api} />);
    await user.click(screen.getByRole("button", { name: "Settings" }));
    await user.click(
      screen.getByRole("checkbox", { name: /Hard offline mode/i }),
    );
    await user.click(screen.getByRole("button", { name: "Save settings" }));
    await user.click(screen.getByRole("button", { name: "Models" }));
    expect(await screen.findByText(/Offline mode is on/i)).toBeInTheDocument();
    for (const btn of screen.getAllByRole("button", { name: "Download" })) {
      expect(btn).toBeDisabled();
    }
  });

  it("manages dictionary replacements and snippets locally", async () => {
    const user = userEvent.setup();
    render(<App api={createMockApi()} />);
    await user.click(screen.getByRole("button", { name: "Vocabulary" }));
    expect(await screen.findByText(/squawk → Squawk/)).toBeInTheDocument();
    await user.type(screen.getByLabelText("Spoken phrase"), "kubernetes");
    await user.type(screen.getByLabelText("Replacement"), "Kubernetes");
    await user.click(screen.getByRole("button", { name: "Add replacement" }));
    expect(
      await screen.findByText(/kubernetes → Kubernetes/),
    ).toBeInTheDocument();
    await user.click(
      screen.getByRole("button", { name: "Delete replacement kubernetes" }),
    );
    expect(
      screen.queryByText(/kubernetes → Kubernetes/),
    ).not.toBeInTheDocument();
  });

  it("navigates first-run wizard and runs local self-test", async () => {
    const user = userEvent.setup();
    render(<App api={createMockApi()} />);
    await user.click(screen.getByRole("button", { name: "First-run setup" }));
    expect(screen.getByText("Microphone access")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Next" }));
    await user.click(screen.getByRole("button", { name: "Next" }));
    await user.click(screen.getByRole("button", { name: "Run self-test" }));
    expect(
      await screen.findByText(/Self-test transcript/i),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Finish setup" }));
    expect(screen.getByRole("heading", { name: "Models" })).toBeInTheDocument();
  });
});
