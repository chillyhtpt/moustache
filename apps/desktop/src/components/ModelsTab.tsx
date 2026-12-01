import { type DownloadProgressEvent, type ModelId, type ModelStatus, type ResidencyTier } from "../bindings";
import { formatBytes } from "./format";

interface ModelsTabProps {
  models: ModelStatus[];
  activeDownloads: Partial<Record<ModelId, DownloadProgressEvent>>;
  onDownload: (id: ModelId) => void;
  onCancel: (id: ModelId) => void;
  onDelete: (id: ModelId) => void;
}

const PHASE3_MEETINGS_ENABLED = false;

const TIER_LABELS: Record<ResidencyTier, string> = {
  sessionHot: "Tier A — Session-Hot (Dictation Core)",
  onDemandTtl: "Tier B — On-Demand Fallback (TTL Evicted)",
  meetingOnlyTtl: "Tier C — Meeting / Diarization",
};

export function ModelsTab({
  models,
  activeDownloads,
  onDownload,
  onCancel,
  onDelete,
}: ModelsTabProps) {
  const tiers: ResidencyTier[] = PHASE3_MEETINGS_ENABLED
    ? ["sessionHot", "onDemandTtl", "meetingOnlyTtl"]
    : ["sessionHot", "onDemandTtl"];

  return (
    <div className="space-y-6">
      <header>
        <h1 className="text-xl font-semibold">Verified ONNX Model Manifest</h1>
        <p className="text-sm text-zinc-400">
          Every model is downloaded directly with HTTP Range resume and verified against pinned SHA-256 checksums.
        </p>
      </header>

      {tiers.map((tier) => {
        const items = models.filter((m) => m.tier === tier);
        if (items.length === 0) return null;

        return (
          <section key={tier} className="space-y-3">
            <h2 className="text-xs font-semibold uppercase tracking-wider text-zinc-400">
              {TIER_LABELS[tier]}
            </h2>
            <div className="space-y-2">
              {items.map((model) => {
                const prog = activeDownloads[model.id];
                const isDownloading = Boolean(prog);
                const doneBytes = prog?.downloadedBytes ?? model.downloadedBytes ?? 0;
                const totalBytes = prog?.totalBytes ?? model.totalBytes ?? 0;
                const pct =
                  totalBytes > 0 ? Math.min(100, Math.round((doneBytes / totalBytes) * 100)) : 0;

                return (
                  <div
                    key={model.id}
                    className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-2"
                  >
                    <div className="flex flex-wrap items-center justify-between gap-3">
                      <div>
                        <div className="flex items-center gap-2">
                          <span className="text-sm font-medium text-zinc-100">
                            {model.displayName}
                          </span>
                          {model.installed && (
                            <span className="px-2 py-0.5 rounded text-[11px] bg-emerald-950 text-emerald-300 border border-emerald-800">
                              Installed
                            </span>
                          )}
                          {model.loaded && (
                            <span className="px-2 py-0.5 rounded text-[11px] bg-sky-950 text-sky-300 border border-sky-800">
                              Loaded in RAM
                            </span>
                          )}
                        </div>
                        <div className="text-xs text-zinc-400">
                          {formatBytes(doneBytes)} / {formatBytes(totalBytes)} ({pct}%)
                          {prog?.artifact ? ` • ${prog.artifact}` : ""}
                        </div>
                      </div>

                      <div className="flex items-center gap-2">
                        {isDownloading ? (
                          <button
                            type="button"
                            onClick={() => onCancel(model.id)}
                            className="px-3 py-1.5 rounded-md bg-red-950 border border-red-800 text-xs text-red-200 hover:bg-red-900"
                          >
                            Cancel
                          </button>
                        ) : !model.installed ? (
                          <button
                            type="button"
                            onClick={() => onDownload(model.id)}
                            className="px-3 py-1.5 rounded-md bg-zinc-100 text-zinc-950 text-xs font-medium hover:bg-white"
                          >
                            {doneBytes > 0 ? "Resume Download" : "Download"}
                          </button>
                        ) : (
                          <button
                            type="button"
                            onClick={() => onDelete(model.id)}
                            className="px-3 py-1.5 rounded-md border border-zinc-700 text-xs text-zinc-300 hover:border-red-700 hover:text-red-300"
                          >
                            Remove
                          </button>
                        )}
                      </div>
                    </div>

                    {(isDownloading || (doneBytes > 0 && !model.installed)) && (
                      <div className="h-1.5 w-full rounded-full bg-zinc-800 overflow-hidden">
                        <div
                          className="h-full bg-zinc-200 transition-all duration-150"
                          style={{ width: `${pct}%` }}
                        />
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          </section>
        );
      })}
    </div>
  );
}
