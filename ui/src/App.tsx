import { useEffect, useState } from "react";
import {
  type Config,
  DEFAULT_CONFIG,
  api as defaultApi,
  type RecoveredSession,
  type SquawkApi,
} from "./api";
import { FirstRunWizard } from "./components/FirstRunWizard";
import { History } from "./components/History";
import { ModelManager } from "./components/ModelManager";
import { Overlay, setOverlayLevel } from "./components/Overlay";
import { Settings } from "./components/Settings";
import { Vocabulary } from "./components/Vocabulary";
import { t } from "./i18n";

type Tab =
  | "models"
  | "settings"
  | "history"
  | "vocabulary"
  | "overlay"
  | "wizard";

interface Props {
  api?: SquawkApi;
}

export function App({ api = defaultApi }: Props) {
  const [tab, setTab] = useState<Tab>("models");
  const [config, setConfig] = useState<Config>(DEFAULT_CONFIG);
  const [daemonStatus, setDaemonStatus] = useState<string>("unknown");
  const [recovered, setRecovered] = useState<RecoveredSession | null>(null);
  const [partial, setPartial] = useState("");
  const [finalText, setFinalText] = useState("");

  useEffect(() => {
    // Render immediately with defaults; never block initial paint on IPC.
    void api
      .getConfig()
      .then(setConfig)
      .catch(() => {
        // Keep defaults if the backend is not ready yet.
      });
  }, [api]);

  useEffect(() => {
    void api
      .daemonStatus()
      .then(setDaemonStatus)
      .catch(() => setDaemonStatus("daemon offline"));
    const offLevel = api.onAudioLevel((level) => setOverlayLevel(level.rms));
    const offPartial = api.onPartialText(setPartial);
    const offFinal = api.onFinalText((text) => {
      setFinalText((prev) => prev + text);
      setPartial("");
    });
    return () => {
      offLevel();
      offPartial();
      offFinal();
    };
  }, [api]);

  const tabs: Array<[Tab, string]> = [
    ["models", t("nav.models")],
    ["settings", t("nav.settings")],
    ["history", t("nav.history")],
    ["vocabulary", t("nav.vocabulary")],
    ["overlay", t("nav.overlay")],
    ["wizard", t("nav.wizard")],
  ];

  return (
    <div className="app">
      <header>
        <h1>Squawk</h1>
        <p className="tagline">{t("app.tagline")}</p>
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
        {!recovered ? (
          <button
            type="button"
            onClick={() =>
              void api.recoverSession().then((r) => {
                if (!r.clean_end || r.uncommitted.length > 0 || r.text)
                  setRecovered(r);
              })
            }
          >
            Check for an unfinished dictation session
          </button>
        ) : (
          <output className="offline-banner">
            Recovered {recovered.text.length} characters and{" "}
            {recovered.uncommitted.length} uncommitted segment(s).{" "}
            <button type="button" onClick={() => setRecovered(null)}>
              Dismiss
            </button>
          </output>
        )}
        {tab === "models" && (
          <ModelManager api={api} offlineMode={config.offline_mode} />
        )}
        {tab === "settings" && (
          <Settings api={api} onConfigChange={setConfig} />
        )}
        {tab === "history" && <History api={api} />}
        {tab === "vocabulary" && <Vocabulary api={api} />}
        {tab === "overlay" && (
          <Overlay
            recording={false}
            partial={partial || "Live preview appears here while you speak"}
            finalText={finalText}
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
