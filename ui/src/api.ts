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

export interface LevelSnapshot {
  rms: number;
  peak: number;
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

export interface DictionaryEntry {
  from: string;
  to: string;
}

export interface Snippet {
  trigger: string;
  expansion: string;
}

export interface ReleaseAsset {
  name: string;
  url: string;
  size: number;
}

export interface ReleaseInfo {
  tag: string;
  name: string;
  url: string;
  prerelease: boolean;
  published_at: string | null;
  assets: ReleaseAsset[];
}

export interface RecoveredSession {
  text: string;
  uncommitted: Array<[number, string]>;
  clean_end: boolean;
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
  onAudioLevel(cb: (level: LevelSnapshot) => void): () => void;
  onPartialText(cb: (text: string) => void): () => void;
  onFinalText(cb: (text: string) => void): () => void;
  verifyModels(): Promise<Array<[string, boolean]>>;
  setDefaultModel(
    role: "final" | "streaming" | "vad",
    id: string | null,
  ): Promise<void>;
  getDefaultModels(): Promise<ModelDefaults>;
  processText(text: string, codeMode: boolean): Promise<string>;
  historySearch(query: string): Promise<TranscriptEntry[]>;
  historyDeleteAll(): Promise<void>;
  dictionaryList(): Promise<DictionaryEntry[]>;
  dictionarySet(from: string, to: string): Promise<void>;
  dictionaryDelete(phrase: string): Promise<void>;
  snippetsList(): Promise<Snippet[]>;
  snippetsSet(trigger: string, expansion: string): Promise<void>;
  snippetsDelete(trigger: string): Promise<void>;
  recoverSession(): Promise<RecoveredSession>;
  checkForUpdates(channel: "stable" | "nightly"): Promise<ReleaseInfo | null>;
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

function listenEvent<T>(event: string, cb: (payload: T) => void): () => void {
  const tauri = (
    globalThis as unknown as {
      __TAURI_INTERNALS__?: {
        listen?: (
          event: string,
          handler: (e: { payload: T }) => void,
        ) => Promise<() => void>;
      };
    }
  ).__TAURI_INTERNALS__;
  if (!tauri?.listen) return () => {};
  let unlisten: (() => void) | undefined;
  void tauri
    .listen(event, (e) => cb(e.payload))
    .then((fn) => {
      unlisten = fn;
    });
  return () => unlisten?.();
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
    onDownloadProgress: (cb) => listenEvent("model-download-progress", cb),
    onAudioLevel: (cb) => listenEvent("audio-level", cb),
    onPartialText: (cb) =>
      listenEvent<{ text: string }>("partial-text", (p) => cb(p.text)),
    onFinalText: (cb) =>
      listenEvent<{ text: string }>("final-text", (p) => cb(p.text)),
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
    dictionaryList: () =>
      invoke("dictionary_list") as Promise<DictionaryEntry[]>,
    dictionarySet: (from, to) =>
      invoke("dictionary_set", { from, to }) as Promise<void>,
    dictionaryDelete: (phrase) =>
      invoke("dictionary_delete", { phrase }) as Promise<void>,
    snippetsList: () => invoke("snippets_list") as Promise<Snippet[]>,
    snippetsSet: (trigger, expansion) =>
      invoke("snippets_set", { trigger, expansion }) as Promise<void>,
    snippetsDelete: (trigger) =>
      invoke("snippets_delete", { trigger }) as Promise<void>,
    recoverSession: () =>
      invoke("recover_session") as Promise<RecoveredSession>,
    checkForUpdates: (channel) =>
      invoke("check_for_updates", { channel }) as Promise<ReleaseInfo | null>,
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
  let dictionary: DictionaryEntry[] = [{ from: "squawk", to: "Squawk" }];
  let snippets: Snippet[] = [
    { trigger: "my email", expansion: "quinn@example.invalid" },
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
    onAudioLevel: () => () => {},
    onPartialText: () => () => {},
    onFinalText: () => () => {},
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
    dictionaryList: async () => [...dictionary],
    dictionarySet: async (from, to) => {
      dictionary = [...dictionary.filter((d) => d.from !== from), { from, to }];
    },
    dictionaryDelete: async (phrase) => {
      dictionary = dictionary.filter((d) => d.from !== phrase);
    },
    snippetsList: async () => [...snippets],
    snippetsSet: async (trigger, expansion) => {
      snippets = [
        ...snippets.filter((s) => s.trigger !== trigger),
        { trigger, expansion },
      ];
    },
    snippetsDelete: async (trigger) => {
      snippets = snippets.filter((s) => s.trigger !== trigger);
    },
    recoverSession: async () => ({
      text: "",
      uncommitted: [],
      clean_end: true,
    }),
    checkForUpdates: async (channel) => ({
      tag: channel === "nightly" ? "nightly" : "v0.2.0",
      name: "Squawk update",
      url: "https://github.com/HuntedRaven7/Squawk/releases",
      prerelease: channel === "nightly",
      published_at: null,
      assets: [
        {
          name: "Squawk-x86_64.AppImage",
          url: "https://github.com/HuntedRaven7/Squawk/releases",
          size: 0,
        },
      ],
    }),
    daemonStatus: async () => "state=Idle recording=false",
  };
}
