import { create } from 'zustand';
import { engineApi, isDesktop } from '../lib/engine';
import { defaultLocale, getMessages, setCurrentLocale, t, type Locale } from '../i18n';
import type {
  EngineStatus,
  FilterId,
  GlobalStats,
  PendingSource,
  Settings,
  Snapshot,
  SpeedPoint,
  Torrent,
  TorrentPreview,
} from '../lib/types';

export const defaultSettings: Settings = {
  downloadDir: '',
  maxDownloadSpeed: 0,
  maxUploadSpeed: 0,
  listenPort: 51413,
  dht: true,
  lsd: true,
  upnp: true,
  ipv6: false,
  utp: false,
  maxPeersPerTorrent: 0,
  proxyUrl: '',
  blocklistPath: '',
  maxActiveDownloads: 0,
  closeToTray: true,
};

/** Configurações de comportamento — só do frontend, salvas em localStorage. */
export interface UiSettings {
  confirmRemove: boolean;
  zebraRows: boolean;
  clouds: boolean;
  cloudOpacity: number; // multiplicador 0..2 aplicado sobre as opacidades base
  leds: boolean; // matriz de LEDs na pilula de velocidade
  ledBrightness: number; // multiplicador 0..2 do brilho dos LEDs
  language: Locale; // idioma da interface ('en' | 'pt-BR')
}

export const defaultUi: UiSettings = {
  confirmRemove: true,
  zebraRows: true,
  clouds: true,
  cloudOpacity: 1,
  leds: true,
  ledBrightness: 1,
  language: defaultLocale,
};
const UI_KEY = 'st.ui';

function normalizeLocale(value: unknown): Locale {
  return value === 'pt-BR' ? 'pt-BR' : 'en';
}

function loadUi(): UiSettings {
  try {
    const raw = JSON.parse(localStorage.getItem(UI_KEY) ?? 'null');
    if (raw && typeof raw === 'object') {
      const merged = { ...defaultUi, ...raw } as UiSettings;
      // Default is English. Only keep pt-BR when explicitly saved as pt-BR.
      merged.language = normalizeLocale((raw as { language?: unknown }).language);
      return merged;
    }
  } catch {
    /* ignore */
  }
  return defaultUi;
}

const HISTORY_LIMIT = 240;

function emptyStats(): GlobalStats {
  return {
    downloadRate: 0,
    uploadRate: 0,
    downloaded: 0,
    uploaded: 0,
    torrents: { all: 0, downloading: 0, seeding: 0, paused: 0, checking: 0, error: 0 },
    dhtNodes: null,
    port: null,
  };
}

function appendHistory(history: SpeedPoint[], point: SpeedPoint): SpeedPoint[] {
  const start = Math.max(0, history.length - HISTORY_LIMIT + 1);
  const next = history.slice(start);
  next.push(point);
  return next;
}

function errorText(err: unknown): string {
  if (typeof err === 'string') return err;
  if (err instanceof Error) return err.message;
  try {
    return JSON.stringify(err);
  } catch {
    return String(err);
  }
}

interface SnapshotState {
  engine: EngineStatus;
  torrents: Torrent[];
  stats: GlobalStats;
  settings: Settings;
  pendingRestart: string[];
  selectedId: string | null;
  speedHistory: Record<string, SpeedPoint[]>;
  globalHistory: SpeedPoint[];
}

function fromSnapshot(snapshot: Snapshot, current: SnapshotState): SnapshotState {
  const now = Date.now();
  const alive = new Set(snapshot.torrents.map((torrent) => torrent.infoHash));

  const speedHistory: Record<string, SpeedPoint[]> = {};
  for (const torrent of snapshot.torrents) {
    speedHistory[torrent.infoHash] = appendHistory(current.speedHistory[torrent.infoHash] ?? [], {
      t: now,
      down: torrent.downloadRate,
      up: torrent.uploadRate,
    });
  }

  return {
    engine: snapshot.engine,
    torrents: snapshot.torrents,
    stats: snapshot.stats,
    settings: snapshot.settings,
    pendingRestart: snapshot.pendingRestart ?? [],
    selectedId:
      current.selectedId && alive.has(current.selectedId)
        ? current.selectedId
        : (snapshot.torrents[0]?.infoHash ?? null),
    speedHistory,
    globalHistory: appendHistory(current.globalHistory, {
      t: now,
      down: snapshot.stats.downloadRate,
      up: snapshot.stats.uploadRate,
    }),
  };
}

export type ViewId = 'torrents' | 'plugins';
const VIEW_KEY = 'st.view';

export interface AppState extends SnapshotState {
  filter: FilterId;
  view: ViewId;
  search: string;
  addModalOpen: boolean;
  /** Fonte (magnet ou .torrent) que o SO entregou e deve abrir já preenchida. */
  pendingSource: PendingSource | null;
  settingsOpen: boolean;
  busy: boolean;
  error: string | null;

  initialize: () => Promise<() => void>;
  refresh: () => Promise<void>;
  selectTorrent: (id: string) => void;
  setFilter: (filter: FilterId) => void;
  setView: (view: ViewId) => void;
  setSearch: (query: string) => void;
  openAddModal: () => void;
  /** Trata o que o sistema entregou (arrastar-e-soltar, abrir com, CLI). */
  consumePendingSources: () => Promise<void>;
  closeAddModal: () => void;
  openSettings: () => void;
  closeSettings: () => void;
  addMagnet: (magnet: string) => Promise<{ ok: boolean; error?: string }>;
  addTorrentFile: (path: string) => Promise<{ ok: boolean; error?: string }>;
  previewTorrent: (
    kind: 'magnet' | 'file',
    source: string,
  ) => Promise<{ ok: boolean; preview?: TorrentPreview; error?: string }>;
  addTorrentSelected: (
    kind: 'magnet' | 'file',
    source: string,
    folder: string,
    onlyFiles: number[] | null,
    start: boolean,
  ) => Promise<{ ok: boolean; error?: string }>;
  chooseTorrentFile: () => Promise<string | null>;
  pickTorrentFile: () => Promise<void>;
  pickDownloadDir: () => Promise<string | null>;
  pauseTorrent: (id: string) => Promise<void>;
  resumeTorrent: (id: string) => Promise<void>;
  /** Recheca os arquivos no disco e mostra o que foi encontrado. */
  recheckTorrent: (id: string) => Promise<void>;
  removeTorrent: (id: string, deleteFiles?: boolean) => Promise<void>;
  confirmRemoveTorrent: (id: string) => Promise<void>;
  /** infoHash do torrent com o diálogo de remoção aberto; null = fechado. */
  removeDialog: string | null;
  closeRemoveDialog: () => void;
  ui: UiSettings;
  saveUi: (ui: UiSettings) => void;
  revealTorrent: (id: string) => Promise<void>;
  setFilesWanted: (id: string, indices: number[]) => Promise<void>;
  setTags: (id: string, tags: string[]) => Promise<void>;
  saveSettings: (settings: Settings, restart?: boolean) => Promise<boolean>;
  restartEngine: () => Promise<void>;
  /** Aplica imediatamente as configurações que não exigem reiniciar o motor. */
  applyLiveSettings: (settings: Settings) => Promise<void>;
  setError: (message: string) => void;
  dismissError: () => void;
  getSelectedTorrent: () => Torrent | undefined;
}

const initialUi = loadUi();
setCurrentLocale(initialUi.language);
if (typeof document !== 'undefined') {
  document.documentElement.lang = initialUi.language === 'pt-BR' ? 'pt-BR' : 'en';
}

const initialEngine: EngineStatus = isDesktop()
  ? { state: 'starting', message: null, version: '' }
  : {
      state: 'unavailable',
      message: getMessages(initialUi.language).desktopOnly,
      version: '',
    };

export const useAppStore = create<AppState>((set, get) => ({
  engine: initialEngine,
  torrents: [],
  stats: emptyStats(),
  settings: defaultSettings,
  pendingRestart: [],
  ui: initialUi,
  selectedId: null,
  speedHistory: {},
  globalHistory: [],
  filter: 'all',
  view: (() => {
    try {
      return localStorage.getItem(VIEW_KEY) === 'plugins' ? 'plugins' : 'torrents';
    } catch {
      return 'torrents';
    }
  })(),
  search: '',
  addModalOpen: false,
  pendingSource: null,
  settingsOpen: false,
  busy: false,
  error: null,

  initialize: async () => {
    if (!isDesktop()) return () => {};

    let unlisten: (() => void) | undefined;
    let disposed = false;

    try {
      const snapshot = await engineApi.snapshot();
      if (disposed) return () => {};
      set((state) => fromSnapshot(snapshot, state));

      const stop = await engineApi.subscribe((next) => {
        if (!disposed) set((state) => fromSnapshot(next, state));
      });

      // Novas fontes do SO: arrastar-e-soltar e "abrir com" com o app aberto.
      const stopSources = await engineApi.subscribePendingSources(() => {
        if (!disposed) void get().consumePendingSources();
      });
      const stopDrop = await engineApi.onFilesDropped(async (paths) => {
        if (disposed) return;
        try {
          if ((await engineApi.pushSources(paths)).length > 0) await get().consumePendingSources();
        } catch (err) {
          set({ error: errorText(err) });
        }
      });

      const stopAll = () => {
        stop();
        stopSources();
        stopDrop();
      };
      if (disposed) stopAll();
      else unlisten = stopAll;

      // Fontes entregues pelo SO enquanto o app abria (arrastar-e-soltar,
      // "abrir com", linha de comando).
      if (!disposed) await get().consumePendingSources();
    } catch (err) {
      if (!disposed) set({ error: errorText(err) });
    }

    return () => {
      disposed = true;
      unlisten?.();
    };
  },

  refresh: async () => {
    if (!isDesktop()) return;
    try {
      const snapshot = await engineApi.snapshot();
      set((state) => fromSnapshot(snapshot, state));
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  selectTorrent: (id) => set({ selectedId: id }),
  setFilter: (filter) => set({ filter }),
  setView: (view) => {
    try {
      localStorage.setItem(VIEW_KEY, view);
    } catch {
      /* ignore */
    }
    set({ view });
  },
  setSearch: (search) => set({ search }),
  openAddModal: () => set({ addModalOpen: true }),

  consumePendingSources: async () => {
    if (!isDesktop()) return;
    try {
      const sources = await engineApi.pendingSources();
      await engineApi.clearPendingSources();
      if (sources.length === 0) return;
      // A fonte mais recente abre o diálogo já preenchida; a interface
      // confirma pasta e arquivos antes de qualquer coisa ser adicionada.
      set({ pendingSource: sources[sources.length - 1], addModalOpen: true });
    } catch (err) {
      set({ error: errorText(err) });
    }
  },
  closeAddModal: () => set({ addModalOpen: false, pendingSource: null }),
  openSettings: () => set({ settingsOpen: true }),
  closeSettings: () => set({ settingsOpen: false }),

  addMagnet: async (magnet) => {
    if (!isDesktop()) {
      return { ok: false, error: t().desktopOnly };
    }
    const trimmed = magnet.trim();
    if (!trimmed) return { ok: false, error: t().pasteMagnet };
    if (!trimmed.toLowerCase().startsWith('magnet:?')) {
      return { ok: false, error: t().invalidMagnet };
    }

    set({ busy: true });
    try {
      const torrent = await engineApi.addMagnet(trimmed);
      set({ busy: false, addModalOpen: false, selectedId: torrent.infoHash, view: 'torrents' });
      return { ok: true };
    } catch (err) {
      set({ busy: false });
      return { ok: false, error: errorText(err) };
    }
  },

  addTorrentFile: async (path) => {
    if (!isDesktop()) {
      return { ok: false, error: t().desktopOnly };
    }
    set({ busy: true });
    try {
      const torrent = await engineApi.addTorrentFile(path);
      set({ busy: false, addModalOpen: false, selectedId: torrent.infoHash, view: 'torrents' });
      return { ok: true };
    } catch (err) {
      set({ busy: false });
      return { ok: false, error: errorText(err) };
    }
  },

  previewTorrent: async (kind, source) => {
    if (!isDesktop()) {
      return { ok: false, error: t().desktopOnly };
    }
    try {
      const preview = await engineApi.previewTorrent(kind, source);
      return { ok: true, preview };
    } catch (err) {
      return { ok: false, error: errorText(err) };
    }
  },

  addTorrentSelected: async (kind, source, folder, onlyFiles, start) => {
    if (!isDesktop()) {
      return { ok: false, error: t().desktopOnly };
    }
    set({ busy: true });
    try {
      const torrent = await engineApi.addTorrentSelected(kind, source, folder, onlyFiles, start);
      set({ busy: false, addModalOpen: false, selectedId: torrent.infoHash, view: 'torrents' });
      return { ok: true };
    } catch (err) {
      set({ busy: false });
      return { ok: false, error: errorText(err) };
    }
  },

  chooseTorrentFile: async () => {
    if (!isDesktop()) {
      set({ error: t().torrentDesktopOnly });
      return null;
    }
    try {
      const path = await engineApi.pickTorrentFile();
      return typeof path === 'string' ? path : null;
    } catch (err) {
      set({ error: errorText(err) });
      return null;
    }
  },

  pickTorrentFile: async () => {
    if (!isDesktop()) {
      set({ error: t().torrentDesktopOnly });
      return;
    }
    try {
      const path = await engineApi.pickTorrentFile();
      if (typeof path === 'string' && path) await get().addTorrentFile(path);
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  pickDownloadDir: async () => {
    if (!isDesktop()) return null;
    try {
      const dir = await engineApi.pickDirectory();
      return typeof dir === 'string' ? dir : null;
    } catch (err) {
      set({ error: errorText(err) });
      return null;
    }
  },

  pauseTorrent: async (id) => {
    try {
      await engineApi.pause(id);
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  resumeTorrent: async (id) => {
    try {
      await engineApi.resume(id);
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  recheckTorrent: async (id) => {
    try {
      // Sem diálogo: a verificação aparece na própria lista (status
      // "Verificando") e o resultado é o progresso do torrent. Erro de verdade
      // continua aparecendo no aviso de erro do app.
      await engineApi.recheck(id);
    } catch (err) {
      set({ error: errorText(err) });
      return;
    }
    // As linhas da lista são reordenadas/filtradas pelo estado, então força
    // uma leitura nova logo depois de disparar a verificação.
    void get().refresh();
  },

  removeTorrent: async (id, deleteFiles = false) => {
    try {
      await engineApi.remove(id, deleteFiles);
      set((state) => ({
        selectedId: state.selectedId === id ? null : state.selectedId,
      }));
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  confirmRemoveTorrent: async (id) => {
    const torrent = get().torrents.find((item) => item.infoHash === id);
    if (!torrent) return;
    if (!get().ui.confirmRemove) {
      await get().removeTorrent(id);
      return;
    }
    set({ removeDialog: id });
  },

  removeDialog: null,
  closeRemoveDialog: () => set({ removeDialog: null }),

  saveUi: (ui) => {
    const next = { ...defaultUi, ...ui, language: normalizeLocale(ui.language) };
    try {
      localStorage.setItem(UI_KEY, JSON.stringify(next));
    } catch {
      /* ignore */
    }
    setCurrentLocale(next.language);
    if (typeof document !== 'undefined') {
      document.documentElement.lang = next.language === 'pt-BR' ? 'pt-BR' : 'en';
    }
    set({ ui: next });
  },

  revealTorrent: async (id) => {
    const torrent = get().torrents.find((item) => item.infoHash === id);
    if (!torrent?.savePath) return;
    try {
      await engineApi.reveal(torrent.savePath);
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  setFilesWanted: async (id, indices) => {
    try {
      await engineApi.setFileSelection(id, indices);
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  setTags: async (id, tags) => {
    try {
      await engineApi.setTags(id, tags);
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  saveSettings: async (settings, restart = false) => {
    if (!isDesktop()) {
      set({ error: t().settingsDesktopOnly });
      return false;
    }
    set({ busy: true });
    try {
      const snapshot = await engineApi.saveSettings(settings, restart);
      set((state) => ({
        ...fromSnapshot(snapshot, state),
        ...(restart ? { settingsOpen: false } : {}),
        busy: false,
      }));
      return true;
    } catch (err) {
      set({ busy: false, error: errorText(err) });
      return false;
    }
  },

  applyLiveSettings: async (settings) => {
    if (!isDesktop()) return;
    try {
      const snapshot = await engineApi.applyLiveSettings(settings.maxActiveDownloads);
      set((state) => fromSnapshot(snapshot, state));
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  restartEngine: async () => {
    if (!isDesktop()) return;
    set({ busy: true });
    try {
      const snapshot = await engineApi.restartEngine();
      set((state) => ({ ...fromSnapshot(snapshot, state), busy: false }));
    } catch (err) {
      set({ busy: false, error: errorText(err) });
    }
  },

  setError: (message) => set({ error: message }),
  dismissError: () => set({ error: null }),

  getSelectedTorrent: () => {
    const state = get();
    return state.torrents.find((torrent) => torrent.infoHash === state.selectedId);
  },
}));

/* O aviso de erro é efêmero: some sozinho depois de alguns segundos. O botão
   de fechar continua no aviso para quem quiser adiantar. Fica aqui, num único
   listener, para valer também nas ações que gravam `error` direto no set(). */
const ERROR_TTL_MS = 9000;
let errorTimer: ReturnType<typeof setTimeout> | null = null;
useAppStore.subscribe((state, previous) => {
  if (state.error === previous.error) return;
  if (errorTimer !== null) {
    clearTimeout(errorTimer);
    errorTimer = null;
  }
  if (!state.error) return;
  errorTimer = setTimeout(() => {
    errorTimer = null;
    useAppStore.getState().dismissError();
  }, ERROR_TTL_MS);
});

export function getFilteredTorrents(torrents: Torrent[], filter: FilterId, search: string): Torrent[] {
  const query = search.trim().toLowerCase();
  return torrents.filter((torrent) => {
    const matchesFilter =
      filter === 'all'
        ? true
        : filter === 'downloading'
          ? torrent.status === 'downloading' || torrent.status === 'checking'
          : filter === 'seeding'
            ? torrent.status === 'seeding'
            : filter === 'paused'
              ? torrent.status === 'paused'
              : filter === 'error'
                ? torrent.status === 'error'
                : true;
    if (!matchesFilter) return false;
    if (!query) return true;
    return (
      torrent.name.toLowerCase().includes(query) ||
      torrent.infoHash.toLowerCase().includes(query) ||
      torrent.tags.some((tag) => tag.toLowerCase().includes(query))
    );
  });
}
