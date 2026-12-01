import { useState } from "react";
import {
  type DictionaryEntry_Serialize,
  type LearnedCandidate,
  type SnippetEntry,
  commands,
} from "../bindings";

interface DictionarySnippetsTabProps {
  dictionary: DictionaryEntry_Serialize[];
  candidates: LearnedCandidate[];
  snippets: SnippetEntry[];
  onDictionaryChanged: (next: DictionaryEntry_Serialize[]) => void;
  onCandidatesChanged: (next: LearnedCandidate[]) => void;
  onSnippetsChanged: (next: SnippetEntry[]) => void;
  onRefreshDictionary: () => Promise<void>;
}

export function DictionarySnippetsTab({
  dictionary,
  candidates,
  snippets,
  onDictionaryChanged,
  onCandidatesChanged,
  onSnippetsChanged,
  onRefreshDictionary,
}: DictionarySnippetsTabProps) {
  const [term, setTerm] = useState("");
  const [misspelling, setMisspelling] = useState("");
  const [pinned, setPinned] = useState(true);
  const [trigger, setTrigger] = useState("");
  const [expansion, setExpansion] = useState("");

  const addTerm = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!term.trim()) return;
    const next = await commands.addDictionaryTerm(
      term.trim(),
      misspelling.trim() || null,
      pinned,
    );
    onDictionaryChanged(next);
    setTerm("");
    setMisspelling("");
  };

  const addSnippet = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!trigger.trim() || !expansion.trim()) return;
    const next = await commands.upsertSnippet(trigger.trim(), expansion.trim());
    onSnippetsChanged(next);
    setTrigger("");
    setExpansion("");
  };

  return (
    <div className="space-y-6">
      <header>
        <h1 className="text-xl font-semibold">Dictionary, Auto-Learn &amp; Snippets</h1>
        <p className="text-sm text-zinc-400">
          Stage-1 Parakeet hotwords (up to 1,000 ranked terms), Stage-2 Double Metaphone + Jaro-Winkler pass, and dynamic snippet triggers.
        </p>
      </header>

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-4">
        <h2 className="text-sm font-semibold">Custom Vocabulary</h2>
        <form onSubmit={(e) => void addTerm(e)} className="flex flex-wrap gap-2 text-sm">
          <input
            type="text"
            required
            placeholder="Canonical term (e.g. Supabase)"
            value={term}
            onChange={(e) => setTerm(e.target.value)}
            className="flex-1 min-w-44 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
          />
          <input
            type="text"
            placeholder="Known misrecognition (e.g. super base)"
            value={misspelling}
            onChange={(e) => setMisspelling(e.target.value)}
            className="flex-1 min-w-44 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
          />
          <label className="flex items-center gap-1.5 text-xs text-zinc-300 px-2">
            <input
              type="checkbox"
              checked={pinned}
              onChange={(e) => setPinned(e.target.checked)}
            />
            Pin Hotword
          </label>
          <button
            type="submit"
            className="px-3 py-1.5 rounded-md bg-zinc-100 text-zinc-950 text-xs font-medium hover:bg-white"
          >
            Add Term
          </button>
        </form>

        <div className="space-y-1.5 max-h-56 overflow-y-auto">
          {dictionary.map((entry) => (
            <div
              key={`${entry.id}-${entry.term}`}
              className="flex items-center justify-between rounded border border-zinc-800/80 bg-zinc-950/60 px-3 py-2 text-xs"
            >
              <div>
                <span className="font-medium text-zinc-100">{entry.term}</span>
                {entry.misspelling && (
                  <span className="text-zinc-400"> ← "{entry.misspelling}"</span>
                )}
                {entry.pinned && (
                  <span className="ml-2 text-sky-300">[pinned]</span>
                )}
              </div>
              <button
                type="button"
                onClick={() =>
                  void commands
                    .deleteDictionaryTerm(entry.id, false)
                    .then(onDictionaryChanged)
                }
                className="text-zinc-400 hover:text-red-300"
              >
                Delete
              </button>
            </div>
          ))}
        </div>
      </section>

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-3">
        <h2 className="text-sm font-semibold">Auto-Learned Post-Paste Corrections</h2>
        {candidates.length === 0 ? (
          <p className="text-xs text-zinc-500">
            No pending candidates yet. Manual edits within 15s after paste appear here and auto-promote after 2 occurrences.
          </p>
        ) : (
          <div className="space-y-2">
            {candidates.map((cand) => (
              <div
                key={`${cand.id}-${cand.oldText}-${cand.newText}`}
                className="flex flex-wrap items-center justify-between gap-2 rounded border border-zinc-800 bg-zinc-950/70 px-3 py-2 text-xs"
              >
                <div>
                  <span className="text-zinc-400">{cand.oldText}</span>
                  <span className="mx-2 text-zinc-500">→</span>
                  <span className="font-medium text-emerald-300">{cand.newText}</span>
                  <span className="ml-2 text-zinc-500">
                    ({cand.contextApp} • {cand.occurrences}x)
                  </span>
                </div>
                <div className="flex gap-2">
                  <button
                    type="button"
                    onClick={() =>
                      void commands
                        .promoteLearnedCandidate(cand.id, cand.newText)
                        .then(async (next) => {
                          onCandidatesChanged(next);
                          await onRefreshDictionary();
                        })
                    }
                    className="px-2 py-1 rounded bg-emerald-950 border border-emerald-800 text-emerald-200"
                  >
                    Promote
                  </button>
                  <button
                    type="button"
                    onClick={() =>
                      void commands
                        .rejectLearnedCandidate(cand.id)
                        .then(onCandidatesChanged)
                    }
                    className="px-2 py-1 rounded border border-zinc-700 text-zinc-400 hover:text-red-300"
                  >
                    Reject
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}
      </section>

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-3">
        <h2 className="text-sm font-semibold">Voice Snippets</h2>
        <p className="text-xs text-zinc-400">
          Supports dynamic variables: <code>{"{{date}}"}</code>, <code>{"{{time}}"}</code>, <code>{"{{clipboard}}"}</code>.
        </p>
        <form onSubmit={(e) => void addSnippet(e)} className="flex flex-wrap gap-2 text-sm">
          <input
            type="text"
            required
            placeholder="Trigger phrase (e.g. my email)"
            value={trigger}
            onChange={(e) => setTrigger(e.target.value)}
            className="w-56 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
          />
          <input
            type="text"
            required
            placeholder="Expansion text (supports {{date}}, {{time}}, {{clipboard}})"
            value={expansion}
            onChange={(e) => setExpansion(e.target.value)}
            className="flex-1 min-w-60 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
          />
          <button
            type="submit"
            className="px-3 py-1.5 rounded-md bg-zinc-100 text-zinc-950 text-xs font-medium hover:bg-white"
          >
            Save Snippet
          </button>
        </form>
        <div className="space-y-1.5">
          {snippets.map((s) => (
            <div
              key={`${s.id}-${s.trigger}`}
              className="flex items-center justify-between rounded border border-zinc-800 bg-zinc-950/60 px-3 py-2 text-xs"
            >
              <div>
                <span className="font-medium text-zinc-100">{s.trigger}</span>
                <span className="mx-2 text-zinc-500">→</span>
                <span className="text-zinc-300">{s.expansion}</span>
              </div>
              <button
                type="button"
                onClick={() => void commands.deleteSnippet(s.id).then(onSnippetsChanged)}
                className="text-zinc-400 hover:text-red-300"
              >
                Delete
              </button>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
