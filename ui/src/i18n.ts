//! Externalized UI strings (see #37 / #50). Community translations may add
//! locale files here; no cloud machine translation is used.

export type Locale = "en";

export const messages: Record<Locale, Record<string, string>> = {
  en: {
    "app.tagline": "Local-first voice dictation. Private by construction.",
    "nav.models": "Models",
    "nav.settings": "Settings",
    "nav.history": "History",
    "nav.vocabulary": "Vocabulary",
    "nav.overlay": "Overlay",
    "nav.wizard": "First-run setup",
    "privacy.note":
      "Downloads happen only when you click. Nothing else leaves your computer.",
    "privacy.offline": "Offline mode is on — downloads are blocked.",
    "models.heading": "Models",
    "models.installed": "Installed",
    "models.notInstalled": "Not installed",
    "models.download": "Download",
    "models.delete": "Delete",
    "models.setDefault": "Set default",
    "models.importHeading": "Import a model from file (advanced)",
    "models.importWarning":
      "Model files are untrusted input. Only GGUF, GGML, ONNX and safetensors are accepted, and SHA-256 is verified.",
    "settings.heading": "Settings",
    "settings.saved": "Settings saved locally.",
    "history.heading": "History",
    "history.privacy":
      "Transcripts are kept locally for 30 days and encrypted at rest by default.",
    "history.search": "Search transcripts",
    "history.deleteAll": "Delete everything",
    "vocab.heading": "Vocabulary and snippets",
    "wizard.heading": "Welcome to Squawk",
    "wizard.privacy":
      "Nothing leaves this computer. No account, no cloud, no telemetry.",
  },
};

let currentLocale: Locale = "en";

export function setLocale(locale: Locale): void {
  currentLocale = locale;
}

/** Translate `key` in the active locale, falling back to English then the key. */
export function t(key: string): string {
  return messages[currentLocale][key] ?? messages.en[key] ?? key;
}
