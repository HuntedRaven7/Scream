import { useEffect, useState } from "react";
import {
  type Config,
  DEFAULT_CONFIG,
  type ReleaseInfo,
  type SquawkApi,
} from "../api";
import { t } from "../i18n";

interface Props {
  api: SquawkApi;
  onConfigChange: (config: Config) => void;
}

export function Settings({ api, onConfigChange }: Props) {
  const [config, setConfig] = useState<Config>(DEFAULT_CONFIG);
  const [status, setStatus] = useState<string | null>(null);
  const [channel, setChannel] = useState<"stable" | "nightly">("stable");
  const [release, setRelease] = useState<ReleaseInfo | null>(null);
  const [updateStatus, setUpdateStatus] = useState<string | null>(null);

  useEffect(() => {
    void api
      .getConfig()
      .then(setConfig)
      .catch(() => {});
  }, [api]);

  async function checkUpdates() {
    setUpdateStatus("Checking GitHub Releases…");
    try {
      const info = await api.checkForUpdates(channel);
      setRelease(info);
      setUpdateStatus(info ? `Available: ${info.tag}` : "You are up to date.");
    } catch (e) {
      setUpdateStatus(e instanceof Error ? e.message : String(e));
    }
  }

  function update<K extends keyof Config>(key: K, value: Config[K]) {
    const next = { ...config, [key]: value };
    setConfig(next);
    setStatus(null);
  }

  async function save() {
    try {
      await api.saveConfig(config);
      onConfigChange(config);
      setStatus(t("settings.saved"));
    } catch (e) {
      setStatus(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <section aria-labelledby="settings-heading">
      <h2 id="settings-heading">{t("settings.heading")}</h2>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <label htmlFor="recording-mode">Recording mode</label>
        <select
          id="recording-mode"
          value={config.recording_mode}
          onChange={(e) =>
            update("recording_mode", e.target.value as Config["recording_mode"])
          }
        >
          <option value="hold">Hold to talk</option>
          <option value="toggle">Toggle</option>
          <option value="hands_free">Hands-free (VAD)</option>
          <option value="continuous">Continuous long-form</option>
        </select>

        <label htmlFor="insert-method">Text insertion</label>
        <select
          id="insert-method"
          value={config.insert_method}
          onChange={(e) =>
            update("insert_method", e.target.value as Config["insert_method"])
          }
        >
          <option value="clipboard">
            Clipboard paste (concealed, restored)
          </option>
          <option value="typing">Direct typing</option>
        </select>

        <label htmlFor="hotkey">Dictation hotkey</label>
        <input
          id="hotkey"
          value={config.hotkey}
          onChange={(e) => update("hotkey", e.target.value)}
        />

        <label htmlFor="cancel-hotkey">Cancel hotkey</label>
        <input
          id="cancel-hotkey"
          value={config.cancel_hotkey}
          onChange={(e) => update("cancel_hotkey", e.target.value)}
        />

        <fieldset>
          <legend>Privacy</legend>
          <label>
            <input
              type="checkbox"
              checked={config.offline_mode}
              onChange={(e) => update("offline_mode", e.target.checked)}
            />
            Hard offline mode (block even model downloads)
          </label>
          <label>
            <input
              type="checkbox"
              checked={config.encrypt_history}
              onChange={(e) => update("encrypt_history", e.target.checked)}
            />
            Encrypt history at rest (on by default)
          </label>
          <label>
            <input
              type="checkbox"
              checked={config.keep_audio}
              onChange={(e) => update("keep_audio", e.target.checked)}
            />
            Keep segment audio after commit (off by default)
          </label>
          <label>
            <input
              type="checkbox"
              checked={config.check_for_updates}
              onChange={(e) => update("check_for_updates", e.target.checked)}
            />
            Opt-in manual update check (off by default)
          </label>
        </fieldset>

        <label htmlFor="retention">Transcript retention (days)</label>
        <input
          id="retention"
          type="number"
          min={1}
          max={3650}
          value={config.retention_days}
          onChange={(e) => update("retention_days", Number(e.target.value))}
        />

        <label htmlFor="unload">
          Unload model after idle (minutes, 0 = never)
        </label>
        <input
          id="unload"
          type="number"
          min={0}
          value={config.model_unload_idle_minutes}
          onChange={(e) =>
            update("model_unload_idle_minutes", Number(e.target.value))
          }
        />

        <button type="submit">Save settings</button>
        {status && <output>{status}</output>}
      </form>

      <h3>Updates (manual check only)</h3>
      <p>
        No background update checks or telemetry. Checking contacts GitHub
        Releases only when you click.
      </p>
      <label htmlFor="update-channel">Channel</label>
      <select
        id="update-channel"
        value={channel}
        onChange={(e) => setChannel(e.target.value as "stable" | "nightly")}
      >
        <option value="stable">Stable</option>
        <option value="nightly">Nightly (pre-release)</option>
      </select>
      <button type="button" onClick={() => void checkUpdates()}>
        Check for updates
      </button>
      {updateStatus && <output>{updateStatus}</output>}
      {release && (
        <ul>
          {release.assets.map((asset) => (
            <li key={asset.name}>
              <a href={asset.url} target="_blank" rel="noreferrer">
                {asset.name}
              </a>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
