import { useCallback, useEffect, useState } from "react";
import type { SquawkApi, TranscriptEntry } from "../api";

interface Props {
  api: SquawkApi;
}

export function History({ api }: Props) {
  const [query, setQuery] = useState("");
  const [entries, setEntries] = useState<TranscriptEntry[]>([]);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(
    async (q: string) => {
      try {
        setEntries(await api.historySearch(q));
        setError(null);
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      }
    },
    [api],
  );

  useEffect(() => {
    void refresh("");
  }, [refresh]);

  return (
    <section aria-labelledby="history-heading">
      <h2 id="history-heading">History</h2>
      <p>
        Transcripts are kept locally for 30 days and encrypted at rest by
        default.
      </p>
      {error && <output className="error">{error}</output>}
      <label htmlFor="history-search">Search transcripts</label>
      <input
        id="history-search"
        value={query}
        onChange={(e) => {
          setQuery(e.target.value);
          void refresh(e.target.value);
        }}
        placeholder="Search…"
      />
      <ul>
        {entries.map((entry) => (
          <li key={entry.id}>
            <span>{entry.text}</span>
            {entry.flagged && <span className="badge">filtered segment</span>}
          </li>
        ))}
      </ul>
      <button
        type="button"
        onClick={() => {
          if (
            window.confirm(
              "Delete all local transcripts? This cannot be undone.",
            )
          ) {
            void api.historyDeleteAll().then(() => refresh(query));
          }
        }}
      >
        Delete everything
      </button>
    </section>
  );
}
