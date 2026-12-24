import { useCallback, useEffect, useState } from "react";
import type {
  DownloadProgress,
  InstalledModel,
  ModelDefaults,
  ModelEntry,
  SquawkApi,
} from "../api";

interface Props {
  api: SquawkApi;
  offlineMode: boolean;
}

function humanSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MiB`;
}

export function ModelManager({ api, offlineMode }: Props) {
  const [models, setModels] = useState<ModelEntry[]>([]);
  const [installed, setInstalled] = useState<InstalledModel[]>([]);
  const [defaults, setDefaults] = useState<ModelDefaults>({
    final_model: null,
    streaming_model: null,
    vad_model: null,
  });
  const [progress, setProgress] = useState<Record<string, number>>({});
  const [error, setError] = useState<string | null>(null);
  const [importPath, setImportPath] = useState("");
  const [importHash, setImportHash] = useState("");

  const refresh = useCallback(async () => {
    try {
      const [catalog, installedModels, modelDefaults] = await Promise.all([
        api.getCatalog(),
        api.listInstalledModels(),
        api.getDefaultModels(),
      ]);
      setModels(catalog.models);
      setInstalled(installedModels);
      setDefaults(modelDefaults);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [api]);

  useEffect(() => {
    void refresh();
    return api.onDownloadProgress((p: DownloadProgress) => {
      if (p.total_bytes > 0) {
        setProgress((prev) => ({
          ...prev,
          [p.id]: Math.round((p.bytes_done / p.total_bytes) * 100),
        }));
      }
    });
  }, [api, refresh]);

  const installedIds = new Set(installed.map((m) => m.id));

  async function download(id: string) {
    setError(null);
    try {
      await api.downloadModel(id);
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function remove(id: string) {
    setError(null);
    try {
      await api.deleteModel(id);
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function setDefault(id: string, role: "final" | "streaming" | "vad") {
    setError(null);
    try {
      await api.setDefaultModel(role, id);
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  async function importLocal() {
    if (!importPath.trim()) return;
    setError(null);
    try {
      await api.importModel(importPath.trim(), importHash.trim() || undefined);
      setImportPath("");
      setImportHash("");
      await refresh();
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }

  const totalDisk = installed.reduce((sum, m) => sum + m.size_bytes, 0);

  return (
    <section aria-labelledby="models-heading">
      <h2 id="models-heading">Models</h2>
      <p className="privacy-note">
        Downloads happen only when you click. Nothing else leaves your computer.
      </p>
      {offlineMode && (
        <output className="offline-banner">
          Offline mode is on — downloads are blocked.
        </output>
      )}
      {error && <output className="error">{error}</output>}
      <p>
        Installed: {installed.length} · Disk usage: {humanSize(totalDisk)}
      </p>

      <table>
        <caption>Available local models</caption>
        <thead>
          <tr>
            <th scope="col">Model</th>
            <th scope="col">Engine</th>
            <th scope="col">Size</th>
            <th scope="col">License</th>
            <th scope="col">Status</th>
            <th scope="col">Actions</th>
          </tr>
        </thead>
        <tbody>
          {models.map((model) => {
            const size = model.files.reduce((sum, f) => sum + f.size_bytes, 0);
            const isInstalled = installedIds.has(model.id);
            const role = model.engine === "vad" ? "vad" : "final";
            const isDefault = defaults[`${role}_model`] === model.id;
            return (
              <tr key={model.id}>
                <th scope="row">
                  {model.display_name}
                  {model.tags.includes("recommended") && (
                    <span className="badge">recommended for your hardware</span>
                  )}
                </th>
                <td>{model.engine}</td>
                <td>{humanSize(size)}</td>
                <td>
                  <a href={model.license_url} target="_blank" rel="noreferrer">
                    {model.license}
                  </a>
                </td>
                <td>
                  {(progress[model.id] ?? 100) < 100 ? (
                    <progress value={progress[model.id]} max={100}>
                      {progress[model.id]}%
                    </progress>
                  ) : isInstalled ? (
                    "Installed"
                  ) : (
                    "Not installed"
                  )}
                  {isDefault && <span className="badge">default</span>}
                </td>
                <td>
                  {isInstalled ? (
                    <>
                      {!isDefault && (
                        <button
                          type="button"
                          onClick={() => void setDefault(model.id, role)}
                        >
                          Set default
                        </button>
                      )}
                      <button
                        type="button"
                        onClick={() => void remove(model.id)}
                      >
                        Delete
                      </button>
                    </>
                  ) : (
                    <button
                      type="button"
                      disabled={offlineMode}
                      onClick={() => void download(model.id)}
                    >
                      Download
                    </button>
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      </table>

      <h3>Import a model from file (advanced)</h3>
      <p>
        Model files are untrusted input. Only GGUF, GGML, ONNX and safetensors
        are accepted, and SHA-256 is verified.
      </p>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void importLocal();
        }}
      >
        <label htmlFor="import-path">Local model path</label>
        <input
          id="import-path"
          value={importPath}
          onChange={(e) => setImportPath(e.target.value)}
          placeholder="/path/to/model.gguf"
        />
        <label htmlFor="import-hash">Expected SHA-256 (optional)</label>
        <input
          id="import-hash"
          value={importHash}
          onChange={(e) => setImportHash(e.target.value)}
          placeholder="64 hex characters"
        />
        <button type="submit">Import</button>
      </form>
    </section>
  );
}
