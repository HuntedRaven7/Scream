import { useEffect, useState } from "react";
import {
  type Config,
  DEFAULT_CONFIG,
  api as defaultApi,
  type SquawkApi,
} from "./api";
import { FirstRunWizard } from "./components/FirstRunWizard";
import { History } from "./components/History";
import { ModelManager } from "./components/ModelManager";
import { Overlay, setOverlayLevel } from "./components/Overlay";
import { Settings } from "./components/Settings";

type Tab = "models" | "settings" | "history" | "overlay" | "wizard";

interface Props {
  api?: SquawkApi;
}

export function App({ api = defaultApi }: Props) {
  const [tab, setTab] = useState<Tab>("models");
  const [config, setConfig] = useState<Config>(DEFAULT_CONFIG);
  const [daemonStatus, setDaemonStatus] = useState<string>("unknown");

  useEffect(() => {
    void api.getConfig().then(setConfig);
  }, [api]);

  useEffect(() => {
    void api
      .daemonStatus()
      .then(setDaemonStatus)
      .catch(() => setDaemonStatus("daemon offline"));
    // Simulate a 60 Hz meter from a local source; the real app receives
    // throttled audio levels over IPC.
    let raf = 0;
    const tick = () => {
      setOverlayLevel(0);
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [api]);

  const tabs: Array<[Tab, string]> = [
    ["models", "Models"],
    ["settings", "Settings"],
    ["history", "History"],
    ["overlay", "Overlay"],
    ["wizard", "First-run setup"],
  ];

  return (
    <div className="app">
      <header>
        <h1>Squawk</h1>
        <p className="tagline">
          Local-first voice dictation. Private by construction.
        </p>
        <output className="daemon-status">{daemonStatus}</output>
      </header>
      <nav aria-label="Main navigation">
        {tabs.map(([id, label]) => (
          <button
            key={id}
            type="button"
            aria-current={tab === id ? "page" : undefined}
            onClick={() => setTab(id)}
          >
            {label}
          </button>
        ))}
      </nav>
      <main>
        {tab === "models" && (
          <ModelManager api={api} offlineMode={config.offline_mode} />
        )}
        {tab === "settings" && (
          <Settings api={api} onConfigChange={setConfig} />
        )}
        {tab === "history" && <History api={api} />}
        {tab === "overlay" && (
          <Overlay
            recording={false}
            partial=""
            finalText="Preview of the live dictation overlay"
          />
        )}
        {tab === "wizard" && (
          <FirstRunWizard api={api} onDone={() => setTab("models")} />
        )}
      </main>
      <footer>
        Licensed under Apache-2.0 · Inspired by Handy (clean-room
        implementation)
      </footer>
    </div>
  );
}
