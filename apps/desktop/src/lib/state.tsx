import {
  type ReactNode,
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  type AppInfo,
  type AppSettings_Serialize,
  type AudioDeviceInfo,
  type HistoryItem_Serialize,
  type HudState,
  type ModelId,
  type ModelStatus,
  type UpdateInfo_Serialize,
  commands,
  events,
} from "../bindings";
import type { PackProgress } from "../components/ui";
import { formatError } from "./format";
import { CORE_VOICE_PACK, packStatus } from "./packs";

type Downloads = Partial<Record<ModelId, { downloaded: number; total: number }>>;

type Ctx = {
  settings: AppSettings_Serialize;
  saveSettings: (patch: Partial<AppSettings_Serialize>) => Promise<void>;
  models: ModelStatus[];
  refreshModels: () => Promise<void>;
  downloads: Downloads;
  downloadPack: (ids: ModelId[]) => Promise<boolean>;
  cancelPack: (ids: ModelId[]) => Promise<void>;
  packProgress: (ids: ModelId[]) => PackProgress | null;
  devices: AudioDeviceInfo[];
  refreshDevices: () => Promise<void>;
  hud: HudState;
  lastTranscript: HistoryItem_Serialize | null;
  historyVersion: number;
  bumpHistory: () => void;
  update: UpdateInfo_Serialize | null;
  setUpdate: (u: UpdateInfo_Serialize | null) => void;
  info: AppInfo | null;
  refreshInfo: () => Promise<void>;
  toast: (message: string) => void;
  coreReady: boolean;
};

const AppContext = createContext<Ctx | null>(null);

export function useApp(): Ctx {
  const ctx = useContext(AppContext);
  if (!ctx) throw new Error("useApp outside AppProvider");
  return ctx;
}

export function AppProvider({
  initial,
  children,
}: {
  initial: AppSettings_Serialize;
  children: ReactNode;
}) {
  const [settings, setSettings] = useState(initial);
  const [models, setModels] = useState<ModelStatus[]>([]);
  const [downloads, setDownloads] = useState<Downloads>({});
  const [devices, setDevices] = useState<AudioDeviceInfo[]>([]);
  const [hud, setHud] = useState<HudState>({ kind: "idle" });
  const [lastTranscript, setLastTranscript] = useState<HistoryItem_Serialize | null>(null);
  const [historyVersion, setHistoryVersion] = useState(0);
  const [update, setUpdate] = useState<UpdateInfo_Serialize | null>(null);
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [toastMsg, setToastMsg] = useState<string | null>(null);
  const settingsRef = useRef(settings);
  settingsRef.current = settings;
  const speed = useRef<Record<string, { t: number; bytes: number; bps: number }>>({});

  const toast = useCallback((message: string) => {
    setToastMsg(message);
    window.setTimeout(() => setToastMsg((m) => (m === message ? null : m)), 4500);
  }, []);

  const refreshModels = useCallback(async () => {
    try {
      setModels(await commands.listModels());
    } catch (e) {
      toast(formatError(e));
    }
  }, [toast]);

  const refreshDevices = useCallback(async () => {
    try {
      setDevices(await commands.listAudioDevices());
    } catch {
      setDevices([]);
    }
  }, []);

  const refreshInfo = useCallback(async () => {
    try {
      setInfo(await commands.getAppInfo());
    } catch {
      setInfo(null);
    }
  }, []);

  const saveSettings = useCallback(
    async (patch: Partial<AppSettings_Serialize>) => {
      const next = { ...settingsRef.current, ...patch };
      settingsRef.current = next;
      setSettings(next);
      try {
        const saved = await commands.updateSettings(next);
        settingsRef.current = saved;
        setSettings(saved);
      } catch (e) {
        toast(`Could not save: ${formatError(e)}`);
      }
    },
    [toast],
  );

  useEffect(() => {
    void refreshModels();
    void refreshDevices();
    void refreshInfo();
    void commands.getHudState().then(setHud);
    const subs = [
      events.hudStateChangedEvent.listen((ev) => setHud(ev.payload)),
      events.settingsUpdatedEvent.listen((ev) => setSettings(ev.payload)),
      events.transcriptCompletedEvent.listen((ev) => {
        setLastTranscript(ev.payload);
        setHistoryVersion((v) => v + 1);
      }),
      events.downloadProgressEvent.listen((ev) => {
        const p = ev.payload;
        setDownloads((d) => ({
          ...d,
          [p.modelId]: { downloaded: p.downloadedBytes ?? 0, total: p.totalBytes ?? 0 },
        }));
      }),
      events.runtimeDiagnosticEvent.listen((ev) => {
        if (ev.payload.level === "warning") toast(ev.payload.message);
      }),
      events.updateAvailableEvent.listen((ev) => setUpdate(ev.payload)),
    ];
    return () => {
      for (const s of subs) void s.then((u) => u());
    };
  }, [refreshModels, refreshDevices, refreshInfo, toast]);

  const downloadPack = useCallback(
    async (ids: ModelId[]) => {
      try {
        for (const id of ids) {
          await commands.downloadModel(id);
        }
        return true;
      } catch (e) {
        const msg = formatError(e);
        if (!msg.toLowerCase().includes("cancel")) toast(`Download stopped: ${msg}`);
        return false;
      } finally {
        setDownloads((d) => {
          const next = { ...d };
          for (const id of ids) delete next[id];
          return next;
        });
        await refreshModels();
      }
    },
    [refreshModels, toast],
  );

  const cancelPack = useCallback(async (ids: ModelId[]) => {
    for (const id of ids) {
      try {
        await commands.cancelDownload(id);
      } catch {
        /* nothing to cancel */
      }
    }
  }, []);

  const packProgress = useCallback(
    (ids: ModelId[]): PackProgress | null => {
      if (!ids.some((id) => downloads[id])) return null;
      let downloaded = 0;
      let total = 0;
      for (const id of ids) {
        const m = models.find((x) => x.id === id);
        const live = downloads[id];
        const t = live?.total || m?.totalBytes || 0;
        const done = live ? live.downloaded : m?.installed ? t : (m?.downloadedBytes ?? 0);
        downloaded += done;
        total += t;
      }
      const key = ids.join(",");
      const now = performance.now();
      const prev = speed.current[key];
      let bps = prev?.bps ?? 0;
      if (prev && now - prev.t > 700) {
        const inst = ((downloaded - prev.bytes) * 1000) / (now - prev.t);
        bps = prev.bps ? prev.bps * 0.7 + Math.max(0, inst) * 0.3 : Math.max(0, inst);
        speed.current[key] = { t: now, bytes: downloaded, bps };
      } else if (!prev) {
        speed.current[key] = { t: now, bytes: downloaded, bps: 0 };
      }
      return { downloaded, total, bytesPerSecond: bps };
    },
    [downloads, models],
  );

  const coreReady = packStatus(models, CORE_VOICE_PACK).installed;

  const value = useMemo<Ctx>(
    () => ({
      settings,
      saveSettings,
      models,
      refreshModels,
      downloads,
      downloadPack,
      cancelPack,
      packProgress,
      devices,
      refreshDevices,
      hud,
      lastTranscript,
      historyVersion,
      bumpHistory: () => setHistoryVersion((v) => v + 1),
      update,
      setUpdate,
      info,
      refreshInfo,
      toast,
      coreReady,
    }),
    [
      settings,
      saveSettings,
      models,
      refreshModels,
      downloads,
      downloadPack,
      cancelPack,
      packProgress,
      devices,
      refreshDevices,
      hud,
      lastTranscript,
      historyVersion,
      update,
      info,
      refreshInfo,
      toast,
      coreReady,
    ],
  );

  return (
    <AppContext.Provider value={value}>
      {children}
      {toastMsg && (
        <div className="toast" role="status">
          {toastMsg}
        </div>
      )}
    </AppContext.Provider>
  );
}
