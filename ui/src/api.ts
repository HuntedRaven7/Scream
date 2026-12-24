//! Typed IPC contract with the Tauri Rust shell.
//!
//! Generated contracts are deliberately minimal and mirrored by a mock
//! implementation for Vitest and Playwright browser-only E2E runs.

export interface ModelFile {
  filename: string;
  url: string;
  revision: string;
  sha256: string;
  size_bytes: number;
}

export interface ModelEntry {
  id: string;
  display_name: string;
  engine: string;
  family: string;
  languages: string[];
  quantization: string;
  license: string;
  license_url: string;
  min_ram_mib: number;
  hardware_tier: string;
  tags: string[];
  files: ModelFile[];
}

export interface Catalog {
  version: number;
  models: ModelEntry[];
}

export interface DownloadProgress {
  id: string;
  bytes_done: number;
  total_bytes: number;
  done?: boolean;
}

export interface InstalledModel {
  id: string;
  filename: string;
  sha256: string;
  size_bytes: number;
}

export interface ModelDefaults {
  final_model: string | null;
  streaming_model: string | null;
  vad_model: string | null;
}

export interface Config {
  version: number;
  recording_mode: "hold" | "toggle" | "hands_free" | "continuous";
  insert_method: "clipboard" | "typing";
  hotkey: string;
  cancel_hotkey: string;
  offline_mode: boolean;
  encrypt_history: boolean;
  keep_audio: boolean;
  retention_days: number;
  model_unload_idle_minutes: number;
  check_for_updates: boolean;
}

export interface TranscriptEntry {
  id: number;
  session_id: number;
  created_ms: number;
  text: string;
  app: string | null;
  flagged: boolean;
}

export interface SquawkApi {
  getCatalog(): Promise<Catalog>;
  getConfig(): Promise<Config>;
  saveConfig(config: Config): Promise<void>;
  listInstalledModels(): Promise<InstalledModel[]>;
  importModel(path: string, sha256?: string): Promise<InstalledModel>;
  downloadModel(id: string): Promise<void>;
  deleteModel(id: string): Promise<void>;
  onDownloadProgress(cb: (progress: DownloadProgress) => void): () => void;
  verifyModels(): Promise<Array<[string, boolean]>>;
  setDefaultModel(
    role: "final" | "streaming" | "vad",
    id: string | null,
  ): Promise<void>;
  getDefaultModels(): Promise<ModelDefaults>;
  processText(text: string, codeMode: boolean): Promise<string>;
  historySearch(query: string): Promise<TranscriptEntry[]>;
  historyDeleteAll(): Promise<void>;
  daemonStatus(): Promise<string>;
}

type Invoke = (
  command: string,
  args?: Record<string, unknown>,
) => Promise<unknown>;

async function defaultInvoke(
  command: string,
  args?: Record<string, unknown>,
): Promise<unknown> {
  const tauri = (
    globalThis as unknown as { __TAURI_INTERNALS__?: { invoke?: Invoke } }
  ).__TAURI_INTERNALS__;
  if (!tauri?.invoke) {
    throw new Error("Squawk Rust backend is unavailable");
  }
  return tauri.invoke(command, args);
}

export function createApi(invoke: Invoke = defaultInvoke): SquawkApi {
  return {
    getCatalog: () => invoke("get_catalog") as Promise<Catalog>,
    getConfig: () => invoke("get_config") as Promise<Config>,
    saveConfig: (config) => invoke("save_config", { config }) as Promise<void>,
    listInstalledModels: () =>
      invoke("list_installed_models") as Promise<InstalledModel[]>,
    importModel: (path, sha256) =>
      invoke("import_model", {
        path,
        sha256: sha256 ?? null,
      }) as Promise<InstalledModel>,
    downloadModel: (id) => invoke("download_model", { id }) as Promise<void>,
    deleteModel: (id) => invoke("delete_model", { id }) as Promise<void>,
    onDownloadProgress: (cb) => {
      const tauri = (
        globalThis as unknown as {
          __TAURI_INTERNALS__?: {
            listen?: (
              event: string,
              handler: (e: { payload: DownloadProgress }) => void,
            ) => Promise<() => void>;
          };
        }
      ).__TAURI_INTERNALS__;
      if (!tauri?.listen) return () => {};
      let unlisten: (() => void) | undefined;
      void tauri
        .listen("model-download-progress", (event) => cb(event.payload))
        .then((fn) => {
          unlisten = fn;
        });
      return () => unlisten?.();
    },
    verifyModels: () =>
      invoke("verify_models") as Promise<Array<[string, boolean]>>,
    setDefaultModel: (role, id) =>
      invoke("set_default_model", { role, id }) as Promise<void>,
    getDefaultModels: () =>
      invoke("get_default_models") as Promise<ModelDefaults>,
    processText: (text, codeMode) =>
      invoke("process_text", { text, code_mode: codeMode }) as Promise<string>,
    historySearch: (query) =>
      invoke("history_search", { query }) as Promise<TranscriptEntry[]>,
    historyDeleteAll: () => invoke("history_delete_all") as Promise<void>,
    daemonStatus: () => invoke("daemon_status") as Promise<string>,
  };
}

export const api = createApi();

export const DEFAULT_CONFIG: Config = {
  version: 2,
  recording_mode: "hold",
  insert_method: "clipboard",
  hotkey: "Ctrl+Space",
  cancel_hotkey: "Escape",
  offline_mode: false,
  encrypt_history: true,
  keep_audio: false,
  retention_days: 30,
  model_unload_idle_minutes: 10,
  check_for_updates: false,
};

/** Deterministic in-memory API used by component and browser E2E tests. */
export function createMockApi(): SquawkApi {
  const catalog: Catalog = {
    version: 1,
    models: [
      {
        id: "whisper-tiny",
        display_name: "Whisper Tiny (multilingual)",
        engine: "whisper",
        family: "ggml-tiny",
        languages: ["en", "de", "es"],
        quantization: "q8",
        license: "MIT",
        license_url: "https://example.invalid/license",
        min_ram_mib: 256,
        hardware_tier: "cpu",
        tags: ["fast", "recommended"],
        files: [
          {
            filename: "ggml-tiny.bin",
            url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
            revision: "5359861",
            sha256: "a".repeat(64),
            size_bytes: 77_691_713,
          },
        ],
      },
      {
        id: "silero-vad-v5",
        display_name: "Silero VAD v5",
        engine: "vad",
        family: "silero-v5",
        languages: [],
        quantization: "fp32",
        license: "MIT",
        license_url: "https://example.invalid/license",
        min_ram_mib: 32,
        hardware_tier: "any",
        tags: ["vad"],
        files: [],
      },
    ],
  };
  let config: Config = { ...DEFAULT_CONFIG };
  let installed: InstalledModel[] = [];
  let defaults: ModelDefaults = {
    final_model: null,
    streaming_model: null,
    vad_model: null,
  };
  let history: TranscriptEntry[] = [
    {
      id: 1,
      session_id: 1,
      created_ms: 1_700_000_000_000,
      text: "Hello local dictation",
      app: "code",
      flagged: false,
    },
  ];
  return {
    getCatalog: async () => catalog,
    getConfig: async () => ({ ...config }),
    saveConfig: async (next) => {
      config = { ...next };
    },
    listInstalledModels: async () => [...installed],
    importModel: async (path, sha256) => {
      const entry: InstalledModel = {
        id: `custom:${sha256 ?? "local"}`,
        filename: path.split("/").pop() ?? "model.gguf",
        sha256: sha256 ?? "b".repeat(64),
        size_bytes: 1024,
      };
      installed = [...installed, entry];
      return entry;
    },
    downloadModel: async (id) => {
      const model = catalog.models.find((m) => m.id === id);
      if (!model) throw new Error(`unknown model: ${id}`);
      installed = [
        ...installed,
        {
          id,
          filename: model.files[0]?.filename ?? "model.bin",
          sha256: model.files[0]?.sha256 ?? "",
          size_bytes: model.files.reduce((sum, f) => sum + f.size_bytes, 0),
        },
      ];
    },
    deleteModel: async (id) => {
      installed = installed.filter((m) => m.id !== id);
    },
    onDownloadProgress: () => () => {},
    verifyModels: async () =>
      catalog.models.map((m) => [m.id, installed.some((i) => i.id === m.id)]),
    setDefaultModel: async (role, id) => {
      defaults = { ...defaults, [`${role}_model`]: id };
    },
    getDefaultModels: async () => ({ ...defaults }),
    processText: async (text) => text.trim(),
    historySearch: async (query) =>
      history.filter((h) => h.text.toLowerCase().includes(query.toLowerCase())),
    historyDeleteAll: async () => {
      history = [];
    },
    daemonStatus: async () => "state=Idle recording=false",
  };
}
