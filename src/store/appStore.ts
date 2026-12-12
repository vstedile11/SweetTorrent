import { create } from 'zustand';
import { engineApi, isDesktop } from '../lib/engine';
import { defaultLocale, getMessages, setCurrentLocale, t, type Locale } from '../i18n';
import { applyTheme, defaultTheme, normalizeTheme, type Theme } from '../lib/theme';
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
  version: 5,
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
  seedRatioLimit: 0,
  seedTimeLimitMinutes: 0,
  notifyOnComplete: true,
  onCompleteAction: 'none',
  linkEnabled: false,
  linkPort: 8765,
  linkBindLan: false,
  linkToken: '',
  linkHttps: false,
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
  theme: Theme; // 'system' segue o OS; 'dark'/'light' fixam o tema
}

export const defaultUi: UiSettings = {
  confirmRemove: true,
  zebraRows: true,
  clouds: true,
  cloudOpacity: 1,
  leds: true,
  ledBrightness: 1,
  language: defaultLocale,
  theme: defaultTheme,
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
      merged.theme = normalizeTheme((raw as { theme?: unknown }).theme);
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
  /**
   * Torrents marcados na lista — a única fonte da seleção.
   *
   * Invariantes, garantidas por `normalizeSelection`:
   * - só entram hashes que existem agora (torrent removido sai sozinho);
   * - o foco é sempre um dos marcados, ou null quando nada está marcado —
   *   não existe "torrent em foco" sem seleção;
   * - nada é escolhido sem alguém clicar: um snapshot novo jamais marca um
   *   torrent por conta própria.
   */
  selection: Selection;
  speedHistory: Record<string, SpeedPoint[]>;
  globalHistory: SpeedPoint[];
}

/**
 * Seleção da lista, como um valor só.
 *
 * `ids` são os torrents marcados (na ordem em que foram escolhidos);
 * `focus` é o último deles por onde o usuário passou — tira o painel de
 * detalhes de um item ambíguo quando há vários; `anchor` é o ponto de onde
 * o Shift+clique mede o intervalo na ordem visível.
 */
export interface Selection {
  ids: string[];
  focus: string | null;
  anchor: string | null;
}

export const EMPTY_SELECTION: Selection = { ids: [], focus: null, anchor: null };

/**
 * Única porta de saída de uma seleção: tira hashes mortos e repete o
 * invariante em quem chama, inclusive ao chegar um snapshot novo.
 */
function normalizeSelection(selection: Selection, alive: Set<string>): Selection {
  const ids = selection.ids.filter((id, index) => alive.has(id) && selection.ids.indexOf(id) === index);
  const focus = selection.focus && ids.includes(selection.focus) ? selection.focus : (ids[ids.length - 1] ?? null);
  const anchor = selection.anchor && ids.includes(selection.anchor) ? selection.anchor : focus;
  const same =
    ids.length === selection.ids.length &&
    ids.every((id, index) => id === selection.ids[index]) &&
    focus === selection.focus &&
    anchor === selection.anchor;
  return same ? selection : { ids, focus, anchor };
}

/**
 * Resolve um clique: `single` deixa só ele, `toggle` (Ctrl) soma/remove e
 * `range` (Shift) pega da âncora até ele na ordem visível.
 */
function pickSelection(
  selection: Selection,
  id: string,
  mode: 'single' | 'toggle' | 'range',
  list: readonly string[],
): Selection {
  if (mode === 'toggle') {
    const ids = selection.ids.includes(id)
      ? selection.ids.filter((item) => item !== id)
      : [...selection.ids, id];
    // Somar move o foco para o novo item; remover só perde o foco se era ele
    // (aí o foco cai no último marcado, nunca num que o usuário acabou de soltar).
    const focus = ids.includes(id) ? id : ids.includes(selection.focus ?? '') ? selection.focus : null;
    return { ids, focus, anchor: id };
  }
  if (mode === 'range') {
    const anchor = selection.anchor && list.includes(selection.anchor) ? selection.anchor : selection.focus;
    const from = anchor ? list.indexOf(anchor) : -1;
    const to = list.indexOf(id);
    if (from >= 0 && to >= 0) {
      const [start, end] = from <= to ? [from, to] : [to, from];
      // A âncora não muda no Shift: clicar duas vezes alarga a partir do mesmo ponto.
      return { ids: list.slice(start, end + 1), focus: id, anchor };
    }
  }
  return { ids: [id], focus: id, anchor: id };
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
    selection: normalizeSelection(current.selection, alive),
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
  /** Caminhos .torrent sobre a janela agora; acende o véu de soltar. */
  dropPaths: string[] | null;
  settingsOpen: boolean;
  busy: boolean;
  error: string | null;

  initialize: () => Promise<() => void>;
  refresh: () => Promise<void>;
  /** Deixa um torrent marcado (usado ao adicionar, para abrir os detalhes dele). */
  selectTorrent: (id: string) => void;
  /**
   * Seleção da lista. `mode` segue os modificadores do clique: `toggle` (Ctrl)
   * soma/remove um item, `range` (Shift) pega da âncora até ele. `list` é a
   * ordem visível, o que a seleção em intervalo precisa.
   */
  selectTorrentAt: (id: string, mode: 'single' | 'toggle' | 'range', list: readonly string[]) => void;
  /** Marca todos os visíveis; já estão todos marcados = desmarca todos. */
  selectAllVisible: (list: readonly string[]) => void;
  /** Desmarca tudo, inclusive o torrent em foco. */
  clearSelection: () => void;
  // Ações em lote recebem a lista de alvos pronta: é a lista quem sabe o que
  // está visível e selecionado, e o store fica sem segunda fonte da seleção.
  pauseSelected: (ids: string[]) => Promise<void>;
  resumeSelected: (ids: string[]) => Promise<void>;
  forceStartSelected: (ids: string[]) => Promise<void>;
  recheckSelected: (ids: string[]) => Promise<void>;
  removeSelected: (ids: string[], deleteFiles: boolean) => Promise<void>;
  addTagToSelected: (tag: string, ids: string[]) => Promise<void>;
  setSeedingRules: (id: string, ratio: number, minutes: number) => Promise<void>;
  /** Escolhe a pasta e move os dados do torrent (o motor reabre no destino). */
  moveTorrent: (id: string) => Promise<void>;
  /** Escolhe onde salvar e grava o .torrent original. */
  exportTorrent: (id: string) => Promise<void>;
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
  /** Força o início ignorando a fila de downloads ativos. */
  forceStartTorrent: (id: string) => Promise<void>;
  /** Recheca os arquivos no disco e mostra o que foi encontrado. */
  recheckTorrent: (id: string) => Promise<void>;
  removeTorrent: (id: string, deleteFiles?: boolean) => Promise<void>;
  confirmRemoveTorrent: (id: string) => Promise<void>;
  /** infoHash do torrent com o diálogo de remoção aberto; null = fechado. */
  removeDialog: string | null;
  /** Mesmo diálogo, para a seleção: quantos torrents saem e se os arquivos vão junto. */
  removeManyOpen: boolean;
  closeRemoveDialog: () => void;
  requestRemoveMany: () => void;
  ui: UiSettings;
  saveUi: (ui: UiSettings) => void;
  revealTorrent: (id: string) => Promise<void>;
  setFilesWanted: (id: string, indices: number[]) => Promise<void>;
  setTags: (id: string, tags: string[]) => Promise<void>;
  saveSettings: (settings: Settings, restart?: boolean) => Promise<boolean>;
  restartEngine: () => Promise<void>;
  /** Aplica imediatamente as configurações que não exigem reiniciar o motor. */
  applyLiveSettings: (settings: Settings) => Promise<void>;
  /** Limites globais da pílula de velocidade: aplica e reflete no instantâneo. */
  setSpeedLimits: (download: number, upload: number) => Promise<void>;
  setError: (message: string) => void;
  dismissError: () => void;
  getSelectedTorrent: () => Torrent | undefined;
}

const initialUi = loadUi();
setCurrentLocale(initialUi.language);
if (typeof document !== 'undefined') {
  document.documentElement.lang = initialUi.language === 'pt-BR' ? 'pt-BR' : 'en';
  // o tema vale antes do primeiro frame: index.html já adiantou o dele, e aqui
  // ele passa a ter autoridade (o HTML só adianta quando há localStorage)
  applyTheme(initialUi.theme);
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
  selection: EMPTY_SELECTION,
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
  dropPaths: null,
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
      const stopDrop = await engineApi.onFileDrag(
        (paths) => {
          if (disposed) return;
          // O véu só acende para o que o motor aceita: arrastar outra coisa não
          // promete um efeito que não ia acontecer.
          const torrents = paths?.filter((p) => p.toLowerCase().endsWith('.torrent'));
          set({ dropPaths: torrents && torrents.length > 0 ? torrents : null });
        },
        async (paths) => {
          if (disposed) return;
          try {
            if ((await engineApi.pushSources(paths)).length > 0) await get().consumePendingSources();
          } catch (err) {
            set({ error: errorText(err) });
          }
        },
      );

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

  selectTorrent: (id) => set({ selection: { ids: [id], focus: id, anchor: id } }),

  selectTorrentAt: (id, mode, list) =>
    set((state) => {
      const next = pickSelection(state.selection, id, mode, list);
      return next === state.selection ? {} : { selection: next };
    }),

  selectAllVisible: (list) =>
    set((state) => {
      const all = list.length > 0 && list.every((id) => state.selection.ids.includes(id));
      if (all) return { selection: EMPTY_SELECTION };
      const first = list[0] ?? null;
      return { selection: { ids: [...list], focus: first, anchor: first } };
    }),

  clearSelection: () => set({ selection: EMPTY_SELECTION }),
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
      set({
        busy: false,
        addModalOpen: false,
        view: 'torrents',
        selection: { ids: [torrent.infoHash], focus: torrent.infoHash, anchor: torrent.infoHash },
      });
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
      set({
        busy: false,
        addModalOpen: false,
        view: 'torrents',
        selection: { ids: [torrent.infoHash], focus: torrent.infoHash, anchor: torrent.infoHash },
      });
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
      set({
        busy: false,
        addModalOpen: false,
        view: 'torrents',
        selection: { ids: [torrent.infoHash], focus: torrent.infoHash, anchor: torrent.infoHash },
      });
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

  forceStartTorrent: async (id) => {
    try {
      await engineApi.forceStart(id);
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
      const torrents = get().torrents.filter((torrent) => torrent.infoHash !== id);
      set((state) => ({
        selection: normalizeSelection(state.selection, new Set(torrents.map((torrent) => torrent.infoHash))),
      }));
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  // ---------------------------------------------------------------------
  // Ações em lote: o mesmo que uma ação por torrent, aplicado a vários.
  // ---------------------------------------------------------------------

  pauseSelected: async (ids) => {
    for (const id of ids) {
      try {
        await engineApi.pause(id);
      } catch (err) {
        set({ error: errorText(err) });
        break;
      }
    }
  },

  resumeSelected: async (ids) => {
    for (const id of ids) {
      try {
        await engineApi.resume(id);
      } catch (err) {
        set({ error: errorText(err) });
        break;
      }
    }
  },

  forceStartSelected: async (ids) => {
    for (const id of ids) {
      try {
        await engineApi.forceStart(id);
      } catch (err) {
        set({ error: errorText(err) });
        break;
      }
    }
  },

  recheckSelected: async (ids) => {
    for (const id of ids) {
      try {
        await engineApi.recheck(id);
      } catch (err) {
        set({ error: errorText(err) });
        break;
      }
    }
    void get().refresh();
  },

  removeSelected: async (ids, deleteFiles) => {
    for (const id of ids) {
      try {
        await engineApi.remove(id, deleteFiles);
      } catch (err) {
        set({ error: errorText(err) });
        break;
      }
    }
    const alive = new Set(get().torrents.map((torrent) => torrent.infoHash));
    set((state) => ({
      selection: normalizeSelection(
        { ...state.selection, ids: state.selection.ids.filter((id) => !ids.includes(id)) },
        alive,
      ),
      removeManyOpen: false,
    }));
  },

  addTagToSelected: async (tag, ids) => {
    const clean = tag.trim();
    if (!clean) return;
    for (const id of ids) {
      const torrent = get().torrents.find((item) => item.infoHash === id);
      if (!torrent || torrent.tags.includes(clean)) continue;
      try {
        await engineApi.setTags(id, [...torrent.tags, clean]);
      } catch (err) {
        set({ error: errorText(err) });
        break;
      }
    }
  },

  setSeedingRules: async (id, ratio, minutes) => {
    try {
      await engineApi.setSeedingRules(id, ratio, minutes);
    } catch (err) {
      set({ error: errorText(err) });
    }
  },

  moveTorrent: async (id) => {
    if (!isDesktop()) return;
    let destination: string | null = null;
    try {
      const picked = await engineApi.pickDirectory();
      destination = typeof picked === 'string' ? picked : null;
    } catch (err) {
      set({ error: errorText(err) });
      return;
    }
    if (!destination) return;
    set({ busy: true });
    try {
      const snapshot = await engineApi.moveTorrent(id, destination);
      set((state) => ({ ...fromSnapshot(snapshot, state), busy: false }));
    } catch (err) {
      set({ busy: false, error: errorText(err) });
      return;
    }
    // Os dados podem estar em outro disco, então a verificação demora: a
    // lista é atualizada já, e a próxima leitura traz o resultado dela.
    void get().refresh();
  },

  exportTorrent: async (id) => {
    if (!isDesktop()) return;
    const torrent = get().torrents.find((item) => item.infoHash === id);
    if (!torrent) return;
    try {
      const path = await engineApi.saveTorrentFile({
        name: `${safeFileName(torrent.name)}.torrent`,
      });
      if (!path) return;
      await engineApi.exportTorrent(id, path);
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
  removeManyOpen: false,
  closeRemoveDialog: () => set({ removeDialog: null, removeManyOpen: false }),
  requestRemoveMany: () => set({ removeManyOpen: true }),

  saveUi: (ui) => {
    const next = {
      ...defaultUi,
      ...ui,
      language: normalizeLocale(ui.language),
      theme: normalizeTheme(ui.theme),
    };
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

  setSpeedLimits: async (download, upload) => {
    if (!isDesktop()) {
      set({ error: t().settingsDesktopOnly });
      return;
    }
    try {
      const snapshot = await engineApi.setSpeedLimits(download, upload);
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
    const focus = state.selection.focus;
    return focus ? state.torrents.find((torrent) => torrent.infoHash === focus) : undefined;
  },
}));



/** Nome de arquivo seguro para o .torrent exportado. */
function safeFileName(name: string): string {
  const clean = name.replace(/[\\/:*?"<>|]+/g, '_').replace(/\s+/g, ' ').trim();
  return clean || 'torrent';
}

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
