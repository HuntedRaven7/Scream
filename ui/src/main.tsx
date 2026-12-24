import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { createMockApi } from "./api";
import "./styles.css";

const root = document.getElementById("root");
if (!root) throw new Error("missing #root element");

const hasTauri = Boolean(
  (globalThis as unknown as { __TAURI_INTERNALS__?: unknown })
    .__TAURI_INTERNALS__,
);
const useBrowserMock = import.meta.env.VITE_BROWSER_MOCK === "1" && !hasTauri;

createRoot(root).render(
  <StrictMode>
    <App api={useBrowserMock ? createMockApi() : undefined} />
  </StrictMode>,
);
