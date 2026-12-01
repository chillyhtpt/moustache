import { type HistoryItem_Serialize } from "../bindings";

interface HistoryTabProps {
  query: string;
  items: HistoryItem_Serialize[];
  onQueryChange: (q: string) => void;
}

export function HistoryTab({ query, items, onQueryChange }: HistoryTabProps) {
  return (
    <div className="space-y-4">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold">Dictation History (SQLite FTS5)</h1>
          <p className="text-sm text-zinc-400">
            Instant full-text search across every cleaned dictation and raw ASR transcript.
          </p>
        </div>
        <input
          type="search"
          placeholder="Search transcripts..."
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
          className="w-64 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
        />
      </header>

      <div className="space-y-2">
        {items.length === 0 ? (
          <p className="text-xs text-zinc-500 py-6">No matching dictation entries yet.</p>
        ) : (
          items.map((item) => (
            <article
              key={item.id ?? `${item.createdAt}-${item.finalText.slice(0, 16)}`}
              className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-2"
            >
              <div className="flex flex-wrap items-center justify-between gap-2 text-xs text-zinc-400">
                <div className="flex items-center gap-2">
                  <span className="font-medium text-zinc-200">{item.appName}</span>
                  <span>• {item.mode}</span>
                  <span>• {item.sttProvider}</span>
                  {item.language && <span>• {item.language}</span>}
                  {item.llmProvider && <span>• {item.llmProvider}</span>}
                </div>
                <button
                  type="button"
                  onClick={() => void navigator.clipboard.writeText(item.finalText)}
                  className="px-2 py-0.5 rounded border border-zinc-700 hover:border-zinc-500 text-zinc-300"
                >
                  Copy
                </button>
              </div>
              <p className="text-sm text-zinc-100 whitespace-pre-wrap">{item.finalText}</p>
              {item.rawText && item.rawText !== item.finalText && (
                <p className="text-xs text-zinc-500">Raw ASR: {item.rawText}</p>
              )}
            </article>
          ))
        )}
      </div>
    </div>
  );
}
