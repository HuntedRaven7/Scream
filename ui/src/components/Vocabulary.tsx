import { useCallback, useEffect, useState } from "react";
import type { DictionaryEntry, Snippet, SquawkApi } from "../api";
import { t } from "../i18n";

interface Props {
  api: SquawkApi;
}

export function Vocabulary({ api }: Props) {
  const [dictionary, setDictionary] = useState<DictionaryEntry[]>([]);
  const [snippets, setSnippets] = useState<Snippet[]>([]);
  const [from, setFrom] = useState("");
  const [to, setTo] = useState("");
  const [trigger, setTrigger] = useState("");
  const [expansion, setExpansion] = useState("");
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async () => {
    try {
      const [dict, snips] = await Promise.all([
        api.dictionaryList(),
        api.snippetsList(),
      ]);
      setDictionary(dict);
      setSnippets(snips);
      setError(null);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    }
  }, [api]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  async function addDictionary(e: React.FormEvent) {
    e.preventDefault();
    if (!from.trim() || !to.trim()) return;
    try {
      await api.dictionarySet(from.trim(), to.trim());
      setFrom("");
      setTo("");
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  async function addSnippet(e: React.FormEvent) {
    e.preventDefault();
    if (!trigger.trim() || !expansion.trim()) return;
    try {
      await api.snippetsSet(trigger.trim(), expansion.trim());
      setTrigger("");
      setExpansion("");
      await refresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
  }

  return (
    <section aria-labelledby="vocab-heading">
      <h2 id="vocab-heading">{t("vocab.heading")}</h2>
      <p>
        Replacements work across all local ASR engines and are the mechanism for
        technical vocabulary (Parakeet does not support prompt biasing).
      </p>
      {error && <output className="error">{error}</output>}

      <h3>Custom replacements</h3>
      <ul>
        {dictionary.map((entry) => (
          <li key={entry.from}>
            {entry.from} → {entry.to}{" "}
            <button
              type="button"
              aria-label={`Delete replacement ${entry.from}`}
              onClick={() =>
                void api.dictionaryDelete(entry.from).then(refresh)
              }
            >
              Delete
            </button>
          </li>
        ))}
      </ul>
      <form onSubmit={(e) => void addDictionary(e)}>
        <label htmlFor="dict-from">Spoken phrase</label>
        <input
          id="dict-from"
          value={from}
          onChange={(e) => setFrom(e.target.value)}
        />
        <label htmlFor="dict-to">Replacement</label>
        <input
          id="dict-to"
          value={to}
          onChange={(e) => setTo(e.target.value)}
        />
        <button type="submit">Add replacement</button>
      </form>

      <h3>Spoken snippets</h3>
      <ul>
        {snippets.map((snip) => (
          <li key={snip.trigger}>
            {snip.trigger} → {snip.expansion}{" "}
            <button
              type="button"
              aria-label={`Delete snippet ${snip.trigger}`}
              onClick={() =>
                void api.snippetsDelete(snip.trigger).then(refresh)
              }
            >
              Delete
            </button>
          </li>
        ))}
      </ul>
      <form onSubmit={(e) => void addSnippet(e)}>
        <label htmlFor="snip-trigger">Spoken trigger</label>
        <input
          id="snip-trigger"
          value={trigger}
          onChange={(e) => setTrigger(e.target.value)}
        />
        <label htmlFor="snip-expansion">Expanded text</label>
        <input
          id="snip-expansion"
          value={expansion}
          onChange={(e) => setExpansion(e.target.value)}
        />
        <button type="submit">Add snippet</button>
      </form>
    </section>
  );
}
